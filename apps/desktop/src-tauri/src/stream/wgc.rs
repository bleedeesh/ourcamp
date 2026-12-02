//! A window or a screen through Windows.Graphics.Capture directly, not through libwebrtc: its
//! capturer spends a frame's whole time on a call and gives a game 30 frames where the system
//! offers 200 (ADR-0060). Every new frame is handed over as it comes, with the moment the
//! system made it: the stream's pace goes by those (ADR-0097).
//!
//! ```text
//! the system ─ frame pool ─► oc-stream-capture: the newest frame, as soon as it is there
//!                            ─ copy on the video card ─ read into memory ─► the callback
//! ```

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Once};
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::core::{factory, IInspectable, Interface, Result as WinResult};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::RECT;
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_BOX,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplaySettingsExW, MonitorFromRect, DEVMODEW, DISPLAY_DEVICEW,
    DISPLAY_DEVICE_ACTIVE, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_FLAGS, HMONITOR,
    MONITOR_DEFAULTTONULL,
};
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
/// One frame held for its moment, one on the way, one being drawn by the system.
const POOL_FRAMES: i32 = 3;
/// With no frame in hand the wait ends this often, to notice being told to stop.
const IDLE: Duration = Duration::from_millis(50);

/// A picture in memory: BGRA, what libyuv calls ARGB.
pub(super) struct Picture<'a> {
    pub data: &'a [u8],
    pub stride: i32,
    pub width: i32,
    pub height: i32,
}

/// What to capture.
#[derive(Debug, Clone, Copy)]
pub(super) enum Target {
    Window(HWND),
    Screen(HMONITOR),
}

/// The capture of one window or screen. Lives and dies on the thread that opened it.
pub(super) struct WindowCapture {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    winrt: IDirect3DDevice,
    item: GraphicsCaptureItem,
    /// The least time between two frames the system offers.
    tick: Duration,
    running: Running,
    signal: mpsc::Sender<()>,
    arrived: mpsc::Receiver<()>,
    /// Where a frame is copied to be read; remade when frames change size.
    staging: Option<ID3D11Texture2D>,
}

/// A frame pool and its session, made for one size of the window.
struct Running {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: i64,
    size: SizeInt32,
}

impl Running {
    fn start(
        winrt: &IDirect3DDevice,
        item: &GraphicsCaptureItem,
        size: SizeInt32,
        tick: Duration,
        signal: mpsc::Sender<()>,
    ) -> WinResult<Self> {
        let pool =
            Direct3D11CaptureFramePool::CreateFreeThreaded(winrt, FORMAT, POOL_FRAMES, size)?;
        let session = pool.CreateCaptureSession(item)?;
        // Older systems lack these, and a stream works without them: with a yellow border
        // around the window, and with more frames offered than the pace takes.
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetMinUpdateInterval(TimeSpan {
            // In units of 100 ns. Half the stream's interval: the pace still has a frame near
            // each moment it wants one, and a game at 240 fps is not read 240 times a second.
            Duration: (tick.as_nanos() / 200) as i64,
        });
        let token = pool.FrameArrived(&TypedEventHandler::<
            Direct3D11CaptureFramePool,
            IInspectable,
        >::new(move |_, _| {
            let _ = signal.send(());
            Ok(())
        }))?;
        session.StartCapture()?;
        Ok(Self {
            pool,
            session,
            token,
            size,
        })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

impl WindowCapture {
    /// Starts capturing `target`, offering at most two frames per `tick`, the stream's
    /// interval. An error means this way will not work here: the system is too old, there is
    /// no such window or screen, the video card refused.
    pub(super) fn open(target: Target, tick: Duration) -> WinResult<Self> {
        keep_com_loaded();
        let (device, context) = device()?;
        let dxgi: IDXGIDevice = device.cast()?;
        // SAFETY: `dxgi` is a live device of ours; the call only wraps it.
        let winrt: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }?.cast()?;
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: any value is safe to pass as a handle: a wrong one comes back as an error.
        let item: GraphicsCaptureItem = unsafe {
            match target {
                Target::Window(window) => interop.CreateForWindow(window),
                Target::Screen(screen) => interop.CreateForMonitor(screen),
            }
        }?;
        let size = item.Size()?;
        let (signal, arrived) = mpsc::channel();
        let running = Running::start(&winrt, &item, size, tick, signal.clone())?;
        Ok(Self {
            device,
            context,
            winrt,
            item,
            tick,
            running,
            signal,
            arrived,
            staging: None,
        })
    }

    /// Hands over each new frame as it comes, with when the system made it and how many it
    /// made since the last one handed over; until told to stop. A window that does not change
    /// gives no frames: the pump repeats the last one. An error means the capture cannot go
    /// on, the video card was lost or reset.
    pub(super) fn run(
        &mut self,
        stop: &AtomicBool,
        mut deliver: impl FnMut(&Picture<'_>, Instant, u32),
    ) -> WinResult<()> {
        let clock = SystemClock::new();
        while !stop.load(Ordering::Relaxed) {
            if self.arrived.recv_timeout(IDLE).is_err() {
                continue;
            }
            self.arrived.try_iter().for_each(drop);
            // Only the newest: the others are already old. Closed at once: the pool has only
            // so many, and it stops when they are all held.
            let mut newest: Option<Direct3D11CaptureFrame> = None;
            let mut missed = 0;
            while let Ok(frame) = self.running.pool.TryGetNextFrame() {
                if let Some(older) = newest.replace(frame) {
                    older.Close()?;
                    missed += 1;
                }
            }
            let Some(frame) = newest else {
                continue;
            };
            let content = frame.ContentSize()?;
            if content != self.running.size && content.Width >= 2 && content.Height >= 2 {
                // A window that stays still would never fill a bigger pool: only a new session
                // promises a first frame, and at the new size.
                frame.Close()?;
                self.running = Running::start(
                    &self.winrt,
                    &self.item,
                    content,
                    self.tick,
                    self.signal.clone(),
                )?;
                continue;
            }
            let at = clock.instant(frame.SystemRelativeTime()?);
            let read = self.read(&frame, &mut |picture| deliver(picture, at, missed));
            frame.Close()?;
            read?;
        }
        Ok(())
    }

    fn read(
        &mut self,
        frame: &Direct3D11CaptureFrame,
        deliver: &mut impl FnMut(&Picture<'_>),
    ) -> WinResult<()> {
        let content = frame.ContentSize()?;
        if content.Width < 2 || content.Height < 2 {
            // A minimized window.
            return Ok(());
        }
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        // SAFETY: the surface is alive for this call and we asked for its own texture type.
        let texture: ID3D11Texture2D = unsafe { access.GetInterface() }?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: `desc` outlives the call.
        unsafe { texture.GetDesc(&raw mut desc) };
        let staging = self.staging_for(&desc)?;
        let width = (content.Width as u32).min(desc.Width);
        let height = (content.Height as u32).min(desc.Height);
        // Only the content: past it, a buffer bigger than the window holds old pixels.
        let area = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: width,
            bottom: height,
            back: 1,
        };
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both textures are alive and have this format, the area fits both, and
        // `map` outlives the mapping, which ends before this block does; the slice covers
        // only the rows read here, each `RowPitch` long, and is not kept by `deliver`.
        unsafe {
            self.context.CopySubresourceRegion(
                &staging,
                0,
                0,
                0,
                0,
                &texture,
                0,
                Some(&raw const area),
            );
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&raw mut map))?;
            deliver(&Picture {
                data: std::slice::from_raw_parts(
                    map.pData.cast::<u8>(),
                    (map.RowPitch * height) as usize,
                ),
                stride: map.RowPitch.cast_signed(),
                width: width.cast_signed(),
                height: height.cast_signed(),
            });
            self.context.Unmap(&staging, 0);
        }
        Ok(())
    }

    /// The texture to read from, the size of the frames that come now.
    fn staging_for(&mut self, frame: &D3D11_TEXTURE2D_DESC) -> WinResult<ID3D11Texture2D> {
        if let Some(staging) = &self.staging {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: `desc` outlives the call.
            unsafe { staging.GetDesc(&raw mut desc) };
            if (desc.Width, desc.Height) == (frame.Width, frame.Height) {
                return Ok(staging.clone());
            }
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..*frame
        };
        let mut made = None;
        // SAFETY: `desc` and `made` outlive the call.
        unsafe {
            self.device
                .CreateTexture2D(&raw const desc, None, Some(&raw mut made))
        }?;
        let made = made.ok_or_else(windows::core::Error::empty)?;
        self.staging = Some(made.clone());
        Ok(made)
    }
}

/// The screen the SDK lists as `id`: libwebrtc numbers screens by their place among the
/// display devices, active or not (`GetScreenList`), and finds a screen's monitor by the
/// rectangle its device has on the desktop (`GetHmonitorFromDeviceIndex`); the same here.
pub(super) fn screen_monitor(id: u64) -> Option<HMONITOR> {
    let index = u32::try_from(id).ok()?;
    let mut device = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    // SAFETY: `device` outlives the call and says its own size.
    if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), index, &raw mut device, 0) }.as_bool()
        || device.StateFlags & DISPLAY_DEVICE_ACTIVE != DISPLAY_DEVICE_ACTIVE
    {
        return None;
    }
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: the name is the device's, ending in a zero within its array; `mode` outlives the
    // call and says its own size.
    let found = unsafe {
        EnumDisplaySettingsExW(
            PCWSTR(device.DeviceName.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &raw mut mode,
            ENUM_DISPLAY_SETTINGS_FLAGS(0),
        )
    };
    if !found.as_bool() || mode.dmPelsWidth == 0 || mode.dmPelsHeight == 0 {
        return None;
    }
    // SAFETY: for a display device, the union holds its position.
    let position = unsafe { mode.Anonymous1.Anonymous2.dmPosition };
    let rect = RECT {
        left: position.x,
        top: position.y,
        right: position.x + mode.dmPelsWidth.cast_signed(),
        bottom: position.y + mode.dmPelsHeight.cast_signed(),
    };
    // SAFETY: `rect` outlives the call.
    let monitor = unsafe { MonitorFromRect(&raw const rect, MONITOR_DEFAULTTONULL) };
    (!monitor.is_invalid()).then_some(monitor)
}

/// The system's time of a frame as an `Instant`. A frame's `SystemRelativeTime` counts in
/// 100 ns from the same start as `QueryPerformanceCounter`, as `Instant` does on Windows, but
/// an `Instant` cannot be made from a number: a frame's is now, less how long ago it was made.
struct SystemClock {
    /// Counts of `QueryPerformanceCounter` a second.
    frequency: i64,
}

/// A frame older than this is a broken clock, not a slow system: it is taken as made now.
const OLDEST_FRAME: Duration = Duration::from_secs(1);

impl SystemClock {
    fn new() -> Self {
        let mut frequency = 0;
        // SAFETY: `frequency` outlives the call. It cannot fail since Windows XP.
        let _ = unsafe { QueryPerformanceFrequency(&raw mut frequency) };
        Self {
            frequency: frequency.max(1),
        }
    }

    fn instant(&self, made: TimeSpan) -> Instant {
        let mut count = 0;
        // SAFETY: `count` outlives the call. It cannot fail since Windows XP.
        let _ = unsafe { QueryPerformanceCounter(&raw mut count) };
        let now = Instant::now();
        let now_100ns = i128::from(count) * 10_000_000 / i128::from(self.frequency);
        let age_100ns = u64::try_from(now_100ns - i128::from(made.Duration)).unwrap_or(0);
        age(Duration::from_nanos(age_100ns.saturating_mul(100)), now)
    }
}

/// `now` less `age`; a frame from the future or from long ago is taken as made `now`.
fn age(age: Duration, now: Instant) -> Instant {
    if age > OLDEST_FRAME {
        return now;
    }
    now.checked_sub(age).unwrap_or(now)
}

/// A device on the video card, with what capture needs from it.
/// When the last thread leaves COM, Windows unloads `GraphicsCapture.dll` while its own worker
/// may still be finishing, and the whole process dies (ADR-0060). One usage of the
/// multithreaded apartment, never given back, keeps it loaded until the process ends.
fn keep_com_loaded() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: no arguments and no thread state; the cookie is only for giving it back.
        if let Err(e) = unsafe { CoIncrementMTAUsage() } {
            eprintln!("[oc-stream] keeping COM: {e}");
        }
    });
}

fn device() -> WinResult<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    // SAFETY: the out parameters outlive the call, and the rest are plain values.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            Some(&raw mut context),
        )
    }?;
    match (device, context) {
        (Some(device), Some(context)) => Ok((device, context)),
        _ => Err(windows::core::Error::empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};

    #[test]
    fn a_frame_is_as_old_as_the_system_says() {
        let now = Instant::now();
        let seven = Duration::from_millis(7);
        assert_eq!(age(seven, now), now.checked_sub(seven).unwrap());
    }

    #[test]
    fn a_frame_from_a_broken_clock_is_taken_as_new() {
        let now = Instant::now();
        assert_eq!(age(Duration::from_secs(5), now), now);
    }

    #[test]
    fn a_frame_just_made_is_about_now() {
        let clock = SystemClock::new();
        let mut count = 0;
        // SAFETY: `count` outlives the call.
        unsafe { QueryPerformanceCounter(&raw mut count) }.unwrap();
        let made = TimeSpan {
            Duration: i64::try_from(i128::from(count) * 10_000_000 / i128::from(clock.frequency))
                .unwrap(),
        };
        let at = clock.instant(made);
        assert!(
            at.elapsed() < Duration::from_millis(50),
            "{:?}",
            at.elapsed()
        );
    }

    /// Every screen the SDK lists is found among the monitors, each a different one. Needs a
    /// desktop, so not in CI.
    /// The size of a picture of screen `id` taken through the SDK.
    fn sdk_frame_size(id: u64) -> (i32, i32) {
        use livekit::webrtc::desktop_capturer::{
            DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions,
        };
        let mut capturer = DesktopCapturer::new(DesktopCapturerOptions::new(
            DesktopCaptureSourceType::Screen,
        ))
        .unwrap();
        let source = capturer
            .get_source_list()
            .into_iter()
            .find(|s| s.id() == id)
            .unwrap();
        let (sender, sizes) = mpsc::channel();
        capturer.start_capture(Some(source), move |result| {
            if let Ok(frame) = result {
                let _ = sender.send((frame.width(), frame.height()));
            }
        });
        for _ in 0..100 {
            capturer.capture_frame();
            if let Ok(size) = sizes.try_recv() {
                return size;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("no picture of screen {id}");
    }

    #[test]
    #[ignore = "needs a desktop"]
    fn every_listed_screen_has_its_monitor() {
        let screens: Vec<u64> = crate::stream::list_sources()
            .into_iter()
            .filter(|s| s.kind == crate::stream::SourceKind::Screen)
            .map(|s| s.id)
            .collect();
        assert_ne!(screens.len(), 0);
        let monitors: Vec<HMONITOR> = screens
            .iter()
            .map(|&id| screen_monitor(id).unwrap_or_else(|| panic!("screen {id}")))
            .collect();
        eprintln!("screens {screens:?} → monitors {monitors:?}");
        // The SDK's own picture of each screen is the size of the monitor found for it.
        for (&id, &monitor) in screens.iter().zip(&monitors) {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: `info` outlives the call and says its own size.
            assert!(unsafe { GetMonitorInfoW(monitor, &raw mut info) }.as_bool());
            let r = info.rcMonitor;
            let size = (r.right - r.left, r.bottom - r.top);
            assert_eq!(sdk_frame_size(id), size, "screen {id}");
        }
        for (i, a) in monitors.iter().enumerate() {
            assert!(monitors[i + 1..].iter().all(|b| b != a), "{monitors:?}");
        }
    }
}
