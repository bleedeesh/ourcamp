//! From a screen to the room, on the stream's own thread: frames as I420 at the chosen
//! size, NV12 for the encoder, encoded frames to the SDK. The encoder is tied to that
//! thread (COM); only the capture callback and the published source cross it.
//!
//! A second, light layer has a thread of its own and works only while a viewer asks for it
//! (ADR-0065): a slow encoder there must not cost the full layer its frames.
//!
//! The full layer goes straight to each viewer over a connection of its own; only the light
//! layer is in the room, for a viewer no connection reaches (ADR-0081, `super::direct`).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use livekit::options::{
    DegradationPreference, TrackPublishOptions, VideoCodec, VideoEncoderBackend, VideoEncoding,
};
use livekit::publication::LocalTrackPublication;
use livekit::track::{LocalTrack, LocalVideoTrack};
use livekit::webrtc::desktop_capturer::{
    CaptureError, DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions, DesktopFrame,
};
use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::video_frame::{
    EncodedFrameType, EncodedVideoCodec, EncodedVideoFrame, I420Buffer, VideoBuffer,
};
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use livekit::{Room, RoomEvent};
use tokio::sync::{oneshot, Notify};
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

use super::direct::send::{broadcast, Layers, Steering};
use super::mf::{EncoderChoice, EncoderSettings, H264Encoder};
use super::sound::{Com, StreamSound};
use super::wgc::{Picture, WindowCapture};
use super::{
    bitrate, bitrate_override, light_bitrate, light_quality, SourceKind, StreamQuality,
    StreamSource, ASK_LIGHT, FULL_TRACK, LIGHT_TRACK, STREAM_SOURCE,
};
use crate::voice::room::AbortOnDrop;

/// The first frame must come within this, or the source is not there to capture.
const FIRST_FRAME: Duration = Duration::from_secs(5);
/// `WebRTC` may ask for little on a bad link; below this the picture is mush anyway.
const MIN_BITRATE: u32 = 300_000;
/// Nobody has asked for the light layer for this long: its encoder is let go.
const LIGHT_IDLE: Duration = Duration::from_secs(10);
/// From a layer's first frame to when the connection has noticed it.
const VIDEO_SETTLES: Duration = Duration::from_millis(200);

/// The ceiling the stream keeps to: the table's, or the one set to try by eye (ADR-0080).
fn ceiling(quality: StreamQuality, height: u32) -> u32 {
    bitrate_override().unwrap_or_else(|| rate_for(quality, height))
}

/// Bits per second for a picture of `height` at this quality: a 1080p screen under the
/// choice of 1440p, or a small window, needs no more than its own size asks (ADR-0054).
const fn rate_for(quality: StreamQuality, height: u32) -> u32 {
    let row = match height {
        ..=720 => 720,
        721..=1080 => 1080,
        _ => 1440,
    };
    bitrate(StreamQuality {
        height: if row < quality.height {
            row
        } else {
            quality.height
        },
        fps: quality.fps,
    })
}

/// The source's size brought down to fit the quality: proportions kept, never enlarged,
/// even numbers (the encoder's chroma planes are half the size).
fn fit(width: u32, height: u32, quality: StreamQuality) -> (u32, u32) {
    let (box_w, box_h) = (quality.height * 16 / 9, quality.height);
    let scale = (f64::from(box_w) / f64::from(width))
        .min(f64::from(box_h) / f64::from(height))
        .min(1.0);
    let even = |v: f64| ((v as u32) & !1).max(2);
    (
        even(f64::from(width) * scale),
        even(f64::from(height) * scale),
    )
}

/// Where frames come from: the screen, or a test's generator.
trait Frames {
    /// The newest frame at the chosen size, waiting for one at most `wait`; `None` when
    /// none came.
    fn next(&mut self, wait: Duration) -> Option<I420Buffer>;
    /// The source will never give another frame: its window was closed.
    fn gone(&self) -> bool {
        false
    }
}

/// A frame from the capturer, at the chosen size.
fn to_i420(frame: &DesktopFrame, quality: StreamQuality) -> Option<I420Buffer> {
    picture_to_i420(
        &Picture {
            data: frame.data(),
            stride: frame.stride().cast_signed(),
            width: frame.width(),
            height: frame.height(),
        },
        quality,
    )
}

/// A picture in memory, at the chosen size.
fn picture_to_i420(picture: &Picture<'_>, quality: StreamQuality) -> Option<I420Buffer> {
    let (width, height) = (picture.width, picture.height);
    if width < 2 || height < 2 {
        return None;
    }
    let mut buffer = I420Buffer::new(width as u32, height as u32);
    let (stride_y, stride_u, stride_v) = buffer.strides();
    let (y, u, v) = buffer.data_mut();
    // What libyuv calls ARGB is BGRA in memory: what the capturers give.
    yuv_helper::argb_to_i420(
        picture.data,
        picture.stride.cast_unsigned(),
        y,
        stride_y,
        u,
        stride_u,
        v,
        stride_v,
        width,
        height,
    );
    let (to_w, to_h) = fit(width as u32, height as u32, quality);
    Some(if (to_w, to_h) == (width as u32, height as u32) {
        buffer
    } else {
        buffer.scale(to_w.cast_signed(), to_h.cast_signed())
    })
}

/// The screen or window, captured on a thread of its own: a capture call can take a whole
/// frame's time, more when a game keeps the video card busy, and the encoder must not wait
/// through that (ADR-0058).
struct Desktop {
    frames: mpsc::Receiver<I420Buffer>,
    gone: Arc<AtomicBool>,
    /// The captured window, when it is one: a source's id on Windows is its handle.
    window: Option<HWND>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Desktop {
    fn open(kind: SourceKind, id: u64, quality: StreamQuality) -> Result<Self, String> {
        let (sender, frames) = mpsc::channel();
        let gone = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (opened_tx, opened) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("oc-stream-capture".into())
            .spawn({
                let (gone, stop) = (Arc::clone(&gone), Arc::clone(&stop));
                move || capture_thread(kind, id, quality, sender, gone, &stop, &opened_tx)
            })
            .map_err(|e| format!("Не удалось начать стрим: {e}"))?;
        opened
            .recv()
            .unwrap_or_else(|_| Err("Захват остановился при запуске".to_owned()))?;
        Ok(Self {
            frames,
            gone,
            window: (kind == SourceKind::Window).then_some(HWND(id as *mut _)),
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Captures until told to stop: a window directly (ADR-0060), a screen, or a window where that
/// did not work, through the SDK.
fn capture_thread(
    kind: SourceKind,
    id: u64,
    quality: StreamQuality,
    sender: mpsc::Sender<I420Buffer>,
    gone: Arc<AtomicBool>,
    stop: &AtomicBool,
    opened: &mpsc::Sender<Result<(), String>>,
) {
    let tick = Duration::from_secs_f64(1.0 / f64::from(quality.fps));
    if kind == SourceKind::Window {
        match Com::init().and_then(|com| Ok((com, WindowCapture::open(HWND(id as *mut _), tick)?)))
        {
            Ok((_com, mut capture)) => {
                let _ = opened.send(Ok(()));
                let result = capture.run(stop, |picture| {
                    if let Some(buffer) = picture_to_i420(picture, quality) {
                        let _ = sender.send(buffer);
                    }
                });
                if let Err(e) = result {
                    eprintln!("[oc-stream] capture: {e}");
                    gone.store(true, Ordering::Relaxed);
                }
                return;
            }
            Err(e) => eprintln!("[oc-stream] direct capture: {e}; through the SDK"),
        }
    }
    let Some(mut capturer) = capturer(kind) else {
        let _ = opened.send(Err("Захват экрана на этом компьютере недоступен".to_owned()));
        return;
    };
    let Some(source) = capturer
        .get_source_list()
        .into_iter()
        .find(|s| s.id() == id)
    else {
        let _ = opened.send(Err("Этого экрана или окна больше нет".to_owned()));
        return;
    };
    capturer.start_capture(Some(source), move |result| match result {
        Ok(frame) => {
            if let Some(buffer) = to_i420(&frame, quality) {
                let _ = sender.send(buffer);
            }
        }
        // A failed frame is skipped: the next call asks again, and the stream stops by
        // itself when frames stay away at the start.
        Err(CaptureError::Temporary) => {}
        Err(CaptureError::Permanent) => gone.store(true, Ordering::Relaxed),
    });
    let _ = opened.send(Ok(()));
    let mut next = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        capturer.capture_frame();
        next += tick;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            next = now;
        }
    }
}

impl Frames for Desktop {
    /// Only the newest: frames that came while the encoder was busy are already old.
    fn next(&mut self, wait: Duration) -> Option<I420Buffer> {
        let first = self.frames.recv_timeout(wait).ok()?;
        Some(self.frames.try_iter().last().unwrap_or(first))
    }

    /// The capturer's word, and the window's own: on a closed window the capturer may only
    /// go on with temporary errors (ADR-0054). Not the list of sources: it also leaves out
    /// a window that is merely hidden or on another virtual desktop.
    fn gone(&self) -> bool {
        // SAFETY: `IsWindow` takes any value and only answers whether it is a window.
        self.gone.load(Ordering::Relaxed)
            || self
                .window
                .is_some_and(|w| !unsafe { IsWindow(Some(w)) }.as_bool())
    }
}

fn capturer(kind: SourceKind) -> Option<DesktopCapturer> {
    let source = match kind {
        SourceKind::Screen => DesktopCaptureSourceType::Screen,
        SourceKind::Window => DesktopCaptureSourceType::Window,
    };
    let mut options = DesktopCapturerOptions::new(source);
    options.set_include_cursor(true);
    DesktopCapturer::new(options)
}

/// The program file of a process, or `None` if the system will not say.
fn program_of(process: u32) -> Option<String> {
    // SAFETY: the handle is checked by `?`, used for this one question and closed here; the
    // buffer outlives the call, and `size` tells the system how long it is.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let mut path = [0u16; 1024];
        let mut size = path.len() as u32;
        let asked = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &raw mut size,
        );
        let _ = CloseHandle(handle);
        asked.ok()?;
        Some(String::from_utf16_lossy(&path[..size as usize]))
    }
}

/// The client's or the server window's program: the names cargo gives them (ADR-0059).
fn is_ourcamp_program(path: &str) -> bool {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
    ["ourcamp-desktop.exe", "ourcamp-server-app.exe"]
        .iter()
        .any(|name| file.eq_ignore_ascii_case(name))
}

/// A window of OurCamp, this copy's or another's: libwebrtc leaves out only this process's.
fn is_ourcamp_window(id: u64) -> bool {
    let mut process = 0;
    // SAFETY: any value is safe to pass as a handle; a source's id on Windows is its window's
    // handle, and `process` outlives the call.
    unsafe { GetWindowThreadProcessId(HWND(id as *mut _), Some(&raw mut process)) };
    process != 0 && program_of(process).is_some_and(|path| is_ourcamp_program(&path))
}

/// The screens and windows that can be streamed. OurCamp's own windows are not among them:
/// whoever wants to show one shows the whole screen (ADR-0059).
#[must_use]
pub fn list_sources() -> Vec<StreamSource> {
    [SourceKind::Screen, SourceKind::Window]
        .into_iter()
        .flat_map(|kind| {
            capturer(kind)
                .map(|c| c.get_source_list())
                .unwrap_or_default()
                .into_iter()
                .filter(move |s| kind == SourceKind::Screen || !is_ourcamp_window(s.id()))
                .map(move |s| StreamSource {
                    kind,
                    id: s.id(),
                    title: s.title(),
                })
        })
        .collect()
}

/// What the stream's thread says when it is ready to go.
struct Ready {
    source: NativeVideoSource,
    light: NativeVideoSource,
    encoder: String,
}

impl Ready {
    /// Tracks of the two sources for the direct connections; the light one goes in the room
    /// too, on a track of its own.
    fn layers(&self, quality: StreamQuality) -> Layers {
        let track = |name, source: &NativeVideoSource| {
            LocalVideoTrack::create_video_track(name, RtcVideoSource::Native(source.clone()))
                .rtc_track()
        };
        Layers {
            full: track(FULL_TRACK, &self.source),
            light: track(LIGHT_TRACK, &self.light),
            ceiling: ceiling(quality, quality.height),
            fps: quality.fps,
        }
    }
}

/// One video track of the stream, as the room should know it.
fn stream_options(max_bitrate: u32, fps: u32) -> TrackPublishOptions {
    TrackPublishOptions {
        source: STREAM_SOURCE,
        video_codec: VideoCodec::H264,
        // A pre-encoded source: `WebRTC` only packetizes what we send.
        video_encoder: VideoEncoderBackend::PreEncoded,
        simulcast: false,
        video_encoding: Some(VideoEncoding {
            max_bitrate: u64::from(max_bitrate),
            max_framerate: f64::from(fps),
        }),
        // Not a camera: a sharp picture matters more than a smooth one.
        degradation_preference: Some(DegradationPreference::MaintainResolution),
        ..TrackPublishOptions::default()
    }
}

/// Puts one video track of the stream in the room.
async fn publish_layer(
    room: &Room,
    name: &str,
    source: NativeVideoSource,
    max_bitrate: u32,
    fps: u32,
) -> Result<LocalTrackPublication, String> {
    let track = LocalVideoTrack::create_video_track(name, RtcVideoSource::Native(source));
    room.local_participant()
        .publish_track(LocalTrack::Video(track), stream_options(max_bitrate, fps))
        .await
        .map_err(|e| format!("Не удалось начать стрим: {e}"))
}

/// Who needs the light layer encoded: a viewer through the room (ADR-0065), or one with a
/// direct connection the streamer put on it (ADR-0081).
#[derive(Default)]
struct LightWanted {
    relayed: AtomicBool,
    steering: Arc<Steering>,
}

impl LightWanted {
    fn any(&self) -> bool {
        self.relayed.load(Ordering::Relaxed) || self.steering.light_direct.load(Ordering::Relaxed)
    }
}

/// Keeps `wanted` true while any viewer in the room asks for the light layer, and helps the
/// connection over the start of either layer: `WebRTC` throws its estimate of the link away when
/// a video starts sending, and with a stream that uses all it is given only a probe brings it
/// back soon. Without it the full layer spends half a minute climbing from 1 Mbit/s (ADR-0065).
async fn follow_asks(room: Arc<Room>, wanted: Arc<LightWanted>, video_began: Arc<Notify>) {
    let mut events = room.subscribe();
    let me = room.local_participant().identity();
    let look = || {
        let asked = room.remote_participants().values().any(|p| {
            p.attributes()
                .get(ASK_LIGHT)
                .is_some_and(|whose| whose == me.as_str())
        });
        wanted.relayed.store(asked, Ordering::Relaxed);
    };
    look();
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(
                    RoomEvent::ParticipantAttributesChanged { .. }
                    | RoomEvent::ParticipantConnected(_)
                    | RoomEvent::ParticipantDisconnected(_),
                ) => look(),
                Some(_) => {}
                None => return,
            },
            () = video_began.notified() => {
                // The estimate goes just after the first packets, not with the first frame.
                tokio::time::sleep(VIDEO_SETTLES).await;
                room.local_participant().probe_send_bandwidth().await;
            }
        }
    }
}

/// A running stream in the room.
pub struct ScreenStream {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    room: Arc<Room>,
    /// The light layer in the room: the stream's sign there, and the way round (ADR-0081).
    light_sid: livekit::id::TrackSid,
    /// Whether anyone asks for the light layer, kept up to date for as long as it lives.
    _asks: AbortOnDrop,
    /// The direct connections to viewers, and how to end them with a goodbye.
    direct: Option<(oneshot::Sender<()>, tauri::async_runtime::JoinHandle<()>)>,
    /// What the streamer steers the full layer by, for the tests to look at.
    #[cfg(test)]
    steering: Arc<Steering>,
    ended: Option<oneshot::Receiver<()>>,
    sound: Option<StreamSound>,
    sound_problem: Option<String>,
}

impl ScreenStream {
    /// Starts streaming a screen or window to the viewers in `room`, with its `sound` if
    /// asked. Without sound is still a stream: see [`Self::sound_problem`]. `stun` is the
    /// camp's (ADR-0081).
    ///
    /// # Errors
    /// The source is gone, no encoder works, or the room refused the track (forbidden to
    /// speak, ADR-0028); as text for the UI.
    pub async fn start(
        room: Arc<Room>,
        stun: Option<String>,
        kind: SourceKind,
        id: u64,
        quality: StreamQuality,
        sound: bool,
    ) -> Result<Self, String> {
        let mut stream = Self::run(room, stun, quality, EncoderChoice::Best, move || {
            Ok(Box::new(Desktop::open(kind, id, quality)?) as Box<dyn Frames>)
        })
        .await?;
        if sound {
            match StreamSound::start(Arc::clone(&stream.room), kind, id).await {
                Ok(sound) => stream.sound = Some(sound),
                Err(e) => {
                    eprintln!("[oc-stream] sound: {e}");
                    stream.sound_problem = Some(format!("Стрим идёт без звука: {e}"));
                }
            }
        }
        Ok(stream)
    }

    /// Why the sound that was asked for did not start.
    pub fn sound_problem(&self) -> Option<String> {
        self.sound_problem.clone()
    }

    async fn run(
        room: Arc<Room>,
        stun: Option<String>,
        quality: StreamQuality,
        choice: EncoderChoice,
        open: impl FnOnce() -> Result<Box<dyn Frames>, String> + Send + 'static,
    ) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let go = Arc::new(AtomicBool::new(false));
        let steering = Arc::new(Steering::default());
        let wanted = Arc::new(LightWanted {
            relayed: AtomicBool::new(false),
            steering: Arc::clone(&steering),
        });
        let video_began = Arc::new(Notify::new());
        let (ready_tx, ready_rx) = oneshot::channel();
        let (ended_tx, ended) = oneshot::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("oc-stream".into())
            .spawn({
                let (stop, go, wanted, video_began) = (
                    Arc::clone(&stop),
                    Arc::clone(&go),
                    Arc::clone(&wanted),
                    Arc::clone(&video_began),
                );
                move || {
                    // Dropped when the thread ends, whatever ended it.
                    let _ended = ended_tx;
                    stream_thread(
                        open,
                        quality,
                        choice,
                        &stop,
                        &go,
                        &wanted,
                        &video_began,
                        ready_tx,
                    );
                }
            })
            .map_err(|e| format!("Не удалось начать стрим: {e}"))?;
        let halt = |thread: JoinHandle<()>, stop: &AtomicBool| {
            stop.store(true, Ordering::Relaxed);
            let _ = thread.join();
        };
        let ready = match ready_rx.await {
            Ok(Ok(ready)) => ready,
            Ok(Err(e)) => {
                halt(thread, &stop);
                return Err(e);
            }
            Err(_) => {
                halt(thread, &stop);
                return Err("Стрим остановился при запуске".to_owned());
            }
        };
        eprintln!("[oc-stream] encoder: {}", ready.encoder);
        let light = light_quality(quality);
        let layers = ready.layers(quality);
        let light_publication = match publish_layer(
            &room,
            LIGHT_TRACK,
            ready.light,
            light_bitrate(quality),
            light.fps,
        )
        .await
        {
            Ok(publication) => publication,
            Err(e) => {
                halt(thread, &stop);
                return Err(e);
            }
        };
        go.store(true, Ordering::Relaxed);
        let asks = AbortOnDrop(tauri::async_runtime::spawn(follow_asks(
            Arc::clone(&room),
            wanted,
            video_began,
        )));
        let (direct_stop, direct_stopped) = oneshot::channel();
        let direct = tauri::async_runtime::spawn(broadcast(
            Arc::clone(&room),
            layers,
            Arc::clone(&steering),
            stun,
            direct_stopped,
        ));
        Ok(Self {
            stop,
            thread: Some(thread),
            room,
            light_sid: light_publication.sid(),
            _asks: asks,
            direct: Some((direct_stop, direct)),
            #[cfg(test)]
            steering,
            ended: Some(ended),
            sound: None,
            sound_problem: None,
        })
    }

    /// Resolves, once, when the stream's thread is over: told to stop, or by itself when
    /// the source is gone or the encoder gave up. The track stays until [`Self::stop`].
    pub fn ended(&mut self) -> oneshot::Receiver<()> {
        self.ended.take().unwrap_or_else(|| oneshot::channel().1)
    }

    /// Stops the stream and takes it out of the room.
    pub async fn stop(mut self) {
        if let Some(sound) = self.sound.take() {
            sound.stop().await;
        }
        // Viewers hear the goodbye before the pictures stop.
        if let Some((stop, task)) = self.direct.take() {
            let _ = stop.send(());
            let _ = task.await;
        }
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = tauri::async_runtime::spawn_blocking(move || thread.join()).await;
        }
        if let Err(e) = self
            .room
            .local_participant()
            .unpublish_track(&self.light_sid)
            .await
        {
            eprintln!("[oc-stream] unpublish: {e}");
        }
    }
}

/// Who sets an encoder's rate.
enum Rate<'a> {
    /// The connections it goes into, through the source's requests: the light layer, in the
    /// room and on direct connections alike.
    Asked,
    /// The streamer's own look at every direct connection (ADR-0081): the full layer, whose
    /// requests from several connections would only overwrite each other.
    Steered(&'a AtomicU32),
}

/// The encoder and what it feeds. Remade when a window changes size.
struct Encoding {
    encoder: H264Encoder,
    width: u32,
    height: u32,
    bitrate: u32,
    /// The rate last given to the encoder.
    applied: u32,
    nv12: Vec<u8>,
}

impl Encoding {
    fn new(
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        choice: EncoderChoice,
    ) -> Result<Self, String> {
        let encoder = H264Encoder::new(
            EncoderSettings {
                width,
                height,
                fps,
                bitrate,
            },
            choice,
        )?;
        Ok(Self {
            encoder,
            width,
            height,
            bitrate,
            applied: bitrate,
            nv12: vec![0; (width * height * 3 / 2) as usize],
        })
    }

    /// The buffer's picture in NV12: what encoders take.
    fn fill(&mut self, buffer: &I420Buffer) {
        let (stride_y, stride_u, stride_v) = buffer.strides();
        let (y, u, v) = buffer.data();
        let (dst_y, dst_uv) = self.nv12.split_at_mut((self.width * self.height) as usize);
        yuv_helper::i420_to_nv12(
            y,
            stride_y,
            u,
            stride_u,
            v,
            stride_v,
            dst_y,
            self.width,
            dst_uv,
            self.width,
            self.width.cast_signed(),
            self.height.cast_signed(),
        );
    }

    /// One picture encoded and on its way. `key` is the wish for a key frame, until met;
    /// `force_key` is a viewer's who has just come to this layer.
    fn send(
        &mut self,
        frame: &I420Buffer,
        source: &NativeVideoSource,
        started: Instant,
        key: &mut bool,
        rate: &Rate<'_>,
        force_key: &AtomicBool,
    ) -> Result<(), String> {
        *key |= source.take_keyframe_request() | force_key.swap(false, Ordering::Relaxed);
        let asked = source.take_rate_control_request();
        let target = match rate {
            Rate::Asked => asked.map(|r| r.target_bitrate_bps.min(u64::from(self.bitrate)) as u32),
            Rate::Steered(target) => match target.load(Ordering::Relaxed) {
                0 => None,
                target => Some(target.min(self.bitrate)),
            },
        };
        if let Some(target) = target.map(|t| t.max(MIN_BITRATE)) {
            if target != self.applied {
                self.encoder.set_bitrate(target);
                self.applied = target;
            }
        }
        self.fill(frame);
        let timestamp = started.elapsed().as_micros() as i64;
        let encoded = self.encoder.encode(&self.nv12, timestamp, *key)?;
        *key = false;
        for unit in encoded {
            source.capture_encoded_frame(&EncodedVideoFrame {
                codec: EncodedVideoCodec::H264,
                payload: &unit.data,
                timestamp_us: unit.timestamp_us,
                frame_type: if unit.key {
                    EncodedFrameType::Key
                } else {
                    EncodedFrameType::Delta
                },
                resolution: VideoResolution {
                    width: self.width,
                    height: self.height,
                },
                frame_metadata: None,
            });
        }
        Ok(())
    }
}

/// The light layer's thread: encodes what it is given, and lets the encoder go when nothing
/// has come for a while. Ends when the sender does.
fn light_thread(
    pictures: &mpsc::Receiver<I420Buffer>,
    source: &NativeVideoSource,
    quality: StreamQuality,
    choice: EncoderChoice,
    started: Instant,
    video_began: &Notify,
    steering: &Steering,
) {
    let light = light_quality(quality);
    let mut encoding: Option<Encoding> = None;
    let mut key = true;
    // Long quiet makes `WebRTC` stop the video, and the next frame is a start again.
    let mut quiet = true;
    loop {
        let frame = match pictures.recv_timeout(LIGHT_IDLE) {
            Ok(frame) => frame,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                encoding = None;
                quiet = true;
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let size = (frame.width(), frame.height());
        let current = match encoding.take() {
            Some(encoding) if (encoding.width, encoding.height) == size => Ok(encoding),
            _ => {
                // Starting, or a window changed size.
                key = true;
                Encoding::new(size.0, size.1, light.fps, light_bitrate(quality), choice)
            }
        };
        let sent = current.and_then(|mut current| {
            current.send(
                &frame,
                source,
                started,
                &mut key,
                &Rate::Asked,
                &steering.light_key,
            )?;
            Ok(current)
        });
        match sent {
            Ok(current) => {
                encoding = Some(current);
                if std::mem::take(&mut quiet) {
                    video_began.notify_one();
                }
            }
            // The full layer goes on: the viewers who need this one see it stop.
            Err(e) => {
                eprintln!("[oc-stream] light layer: {e}");
                return;
            }
        }
    }
}

/// Hands pictures over to the light layer's thread, when someone wants them.
struct LightFeed<'a> {
    wanted: &'a LightWanted,
    pictures: mpsc::SyncSender<I420Buffer>,
    quality: StreamQuality,
    /// Every how many of the full layer's frames goes one.
    every: u32,
    count: u32,
}

impl LightFeed<'_> {
    fn offer(&mut self, frame: &mut I420Buffer) {
        if !self.wanted.any() {
            return;
        }
        self.count = (self.count + 1) % self.every;
        if self.count == 0 {
            let (width, height) = fit(frame.width(), frame.height(), self.quality);
            // Busy means behind: this picture is simply not needed.
            let _ = self
                .pictures
                .try_send(frame.scale(width.cast_signed(), height.cast_signed()));
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "one call, in `ScreenStream::run`"
)]
fn stream_thread(
    open: impl FnOnce() -> Result<Box<dyn Frames>, String>,
    quality: StreamQuality,
    choice: EncoderChoice,
    stop: &AtomicBool,
    go: &AtomicBool,
    wanted: &LightWanted,
    video_began: &Arc<Notify>,
    ready: oneshot::Sender<Result<Ready, String>>,
) {
    let tick = Duration::from_secs_f64(1.0 / f64::from(quality.fps));
    let mut frames = match open() {
        Ok(frames) => frames,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    // The size is known from the first frame, and the source is made for that size.
    let started = Instant::now();
    let first = loop {
        if let Some(frame) = frames.next(tick) {
            break frame;
        }
        if stop.load(Ordering::Relaxed) || started.elapsed() > FIRST_FRAME {
            let _ = ready.send(Err("Этот экран или окно не отдаёт кадры".to_owned()));
            return;
        }
        std::thread::sleep(tick);
    };
    let (width, height) = (first.width(), first.height());
    let encoding = match Encoding::new(width, height, quality.fps, ceiling(quality, height), choice)
    {
        Ok(encoding) => encoding,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let source = NativeVideoSource::new_encoded(VideoResolution { width, height });
    let light = light_quality(quality);
    let (light_width, light_height) = fit(width, height, light);
    let light_source = NativeVideoSource::new_encoded(VideoResolution {
        width: light_width,
        height: light_height,
    });
    let name = encoding.encoder.name().to_owned();
    if ready
        .send(Ok(Ready {
            source: source.clone(),
            light: light_source.clone(),
            encoder: name,
        }))
        .is_err()
    {
        return;
    }
    // Sent before the track is up, a frame would be lost, and a key frame with it.
    while !go.load(Ordering::Relaxed) {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let started = Instant::now();
    let (pictures, light_pictures) = mpsc::sync_channel(1);
    let light_began = Arc::clone(video_began);
    let steering = Arc::clone(&wanted.steering);
    let light_worker = std::thread::Builder::new()
        .name("oc-stream-light".into())
        .spawn(move || {
            light_thread(
                &light_pictures,
                &light_source,
                quality,
                choice,
                started,
                &light_began,
                &steering,
            );
        });
    let feed = LightFeed {
        wanted,
        pictures,
        quality: light,
        every: (quality.fps / light.fps).max(1),
        count: 0,
    };
    pump(
        frames.as_mut(),
        Some(first),
        encoding,
        &source,
        quality,
        choice,
        stop,
        started,
        feed,
        video_began,
    );
    // The sender is gone with the feed, and that ends the thread.
    match light_worker {
        Ok(worker) => {
            let _ = worker.join();
        }
        Err(e) => eprintln!("[oc-stream] light layer: {e}"),
    }
}

/// Sends frames until told to stop, at the chosen pace.
#[allow(clippy::too_many_arguments, reason = "one call, right above")]
fn pump(
    frames: &mut dyn Frames,
    mut current: Option<I420Buffer>,
    mut encoding: Encoding,
    source: &NativeVideoSource,
    quality: StreamQuality,
    choice: EncoderChoice,
    stop: &AtomicBool,
    started: Instant,
    mut light: LightFeed<'_>,
    began: &Notify,
) {
    let tick = Duration::from_secs_f64(1.0 / f64::from(quality.fps));
    let mut key = true;
    let mut first = true;
    let mut next = Instant::now();
    // A window that does not change gives no frames, and the stream goes on all the same: for
    // a viewer's key frame and for the fps on their panel, as with the SDK's capturer.
    let mut last: Option<I420Buffer> = None;
    while !stop.load(Ordering::Relaxed) {
        if frames.gone() {
            eprintln!("[oc-stream] the source is gone");
            return;
        }
        if let Some(frame) = current.take().or_else(|| frames.next(tick)) {
            last = Some(frame);
        }
        if let Some(frame) = &mut last {
            if (frame.width(), frame.height()) != (encoding.width, encoding.height) {
                // A window changed size: a new encoder, starting with a key frame.
                match Encoding::new(
                    frame.width(),
                    frame.height(),
                    quality.fps,
                    ceiling(quality, frame.height()),
                    choice,
                ) {
                    Ok(fresh) => encoding = fresh,
                    Err(e) => {
                        eprintln!("[oc-stream] {e}");
                        return;
                    }
                }
                key = true;
            }
            let steering = &light.wanted.steering;
            if let Err(e) = encoding.send(
                frame,
                source,
                started,
                &mut key,
                &Rate::Steered(&steering.full_target),
                &steering.full_key,
            ) {
                eprintln!("[oc-stream] {e}");
                return;
            }
            if std::mem::take(&mut first) {
                began.notify_one();
            }
            light.offer(frame);
        }
        next += tick;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            // Behind: drop the debt, do not rush to catch up.
            next = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::direct::signal::Signal;
    use super::*;
    use livekit::webrtc::peer_connection::PeerConnection;
    use livekit::webrtc::video_track::RtcVideoTrack;

    const fn q(height: u32, fps: u32) -> StreamQuality {
        StreamQuality { height, fps }
    }

    #[test]
    fn our_programs_are_known_by_their_files() {
        assert!(is_ourcamp_program(
            r"C:\Program Files\OurCamp\ourcamp-desktop.exe"
        ));
        assert!(is_ourcamp_program(r"D:\a\OURCAMP-SERVER-APP.EXE"));
        assert!(is_ourcamp_program("ourcamp-desktop.exe"));
        assert!(!is_ourcamp_program(r"C:\Games\deadlock.exe"));
        assert!(!is_ourcamp_program(r"C:\ourcamp-desktop.exe\game.exe"));
        assert!(!is_ourcamp_program(r"C:\Games\not-ourcamp-desktop.exe"));
    }

    #[test]
    fn a_process_tells_its_program() {
        let own = program_of(std::process::id()).expect("our own program");
        assert!(own.to_lowercase().ends_with(".exe"), "{own}");
        assert_eq!(program_of(0), None, "no such process to ask");
    }

    #[test]
    fn something_that_is_no_window_is_not_ours() {
        assert!(!is_ourcamp_window(0));
    }

    #[test]
    fn the_picture_fits_the_quality_with_its_proportions() {
        assert_eq!(fit(2560, 1440, q(1080, 60)), (1920, 1080));
        assert_eq!(fit(2560, 1440, q(720, 30)), (1280, 720));
        assert_eq!(fit(1280, 720, q(1080, 60)), (1280, 720), "never enlarged");
        assert_eq!(
            fit(3440, 1440, q(1080, 60)),
            (1920, 802),
            "ultrawide: by its width, even"
        );
        assert_eq!(
            fit(1081, 801, q(1080, 60)),
            (1080, 800),
            "odd sizes come down to even"
        );
        assert_eq!(fit(3, 3, q(720, 30)), (2, 2));
    }

    #[test]
    fn quality_sets_the_bitrate() {
        assert_eq!(bitrate(q(1080, 60)), 10_000_000);
        assert_eq!(bitrate(q(1080, 30)), 6_000_000);
        assert_eq!(bitrate(q(720, 60)), 5_000_000);
        assert_eq!(bitrate(q(720, 30)), 3_000_000);
        assert_eq!(bitrate(q(1440, 60)), 20_000_000);
        assert_eq!(bitrate(q(1440, 30)), 10_000_000);
    }

    #[test]
    fn a_small_picture_takes_no_more_than_its_size_asks() {
        assert_eq!(rate_for(q(1440, 60), 1440), 20_000_000);
        assert_eq!(rate_for(q(1440, 60), 1080), 10_000_000, "a 1080p screen");
        assert_eq!(rate_for(q(1440, 30), 600), 3_000_000, "a small window");
        assert_eq!(rate_for(q(1080, 60), 1000), 10_000_000, "just under 1080");
        assert_eq!(rate_for(q(720, 60), 720), 5_000_000);
    }

    /// Moving stripes at a fixed size.
    struct Stripes {
        width: u32,
        height: u32,
        frame: u32,
    }

    impl Frames for Stripes {
        fn next(&mut self, _wait: Duration) -> Option<I420Buffer> {
            let mut buffer = I420Buffer::new(self.width, self.height);
            let (stride_y, _, _) = buffer.strides();
            let (y, u, v) = buffer.data_mut();
            for (row, line) in y.chunks_mut(stride_y as usize).enumerate() {
                for (x, pixel) in line.iter_mut().enumerate() {
                    *pixel = (((x + row + self.frame as usize * 8) / 16) % 2 * 160 + 40) as u8;
                }
            }
            u.fill(128);
            v.fill(128);
            self.frame += 1;
            Some(buffer)
        }
    }

    /// Pictures no encoder can squeeze: random brightness, a few frames made once and taken
    /// in turn (a debug build cannot make 55 million random bytes a second). Stripes cost
    /// ~150 kbit/s; this fills whatever bitrate the encoder is given.
    struct Noise {
        width: u32,
        height: u32,
        planes: Vec<Vec<u8>>,
        frame: usize,
    }

    impl Noise {
        fn new(width: u32, height: u32) -> Self {
            let mut state = 0x9E37_79B9_7F4A_7C15_u64;
            let planes = (0..7)
                .map(|_| {
                    (0..width * height)
                        .map(|_| {
                            // xorshift64: plenty random for an encoder.
                            state ^= state << 13;
                            state ^= state >> 7;
                            state ^= state << 17;
                            (state >> 24) as u8
                        })
                        .collect()
                })
                .collect();
            Self {
                width,
                height,
                planes,
                frame: 0,
            }
        }
    }

    impl Frames for Noise {
        fn next(&mut self, _wait: Duration) -> Option<I420Buffer> {
            let mut buffer = I420Buffer::new(self.width, self.height);
            let (stride_y, _, _) = buffer.strides();
            let (y, u, v) = buffer.data_mut();
            let plane = &self.planes[self.frame % self.planes.len()];
            let width = self.width as usize;
            for (line, source) in y.chunks_mut(stride_y as usize).zip(plane.chunks(width)) {
                line[..width].copy_from_slice(source);
            }
            u.fill(128);
            v.fill(128);
            self.frame += 1;
            Some(buffer)
        }
    }

    /// Stripes until the source closes, like a window being closed.
    struct Closing {
        stripes: Stripes,
        left: u32,
    }

    impl Frames for Closing {
        fn next(&mut self, _wait: Duration) -> Option<I420Buffer> {
            self.left = self.left.saturating_sub(1);
            self.stripes.next(Duration::ZERO)
        }

        fn gone(&self) -> bool {
            self.left == 0
        }
    }

    /// A streamer and a viewer in one room of a fresh camp.
    struct Audience {
        camp: oc_server::Running,
        dir: std::path::PathBuf,
        streamer: Arc<Room>,
        viewer: Arc<Room>,
        events: tokio::sync::mpsc::UnboundedReceiver<livekit::RoomEvent>,
        /// Tracks that came while another was awaited.
        seen: Vec<(String, livekit::track::RemoteVideoTrack)>,
        /// The camp's STUN (ADR-0081).
        stun: Option<String>,
    }

    /// The viewer's end of a direct stream, as the app's viewer does it: says it watches,
    /// answers the offer, passes candidates (ADR-0081).
    struct DirectViewer {
        /// The picture's track, once the connection has it.
        tracks: tokio::sync::mpsc::UnboundedReceiver<RtcVideoTrack>,
        /// The connection, once there is one, for its numbers.
        connections: tokio::sync::mpsc::UnboundedReceiver<PeerConnection>,
        /// What the streamer said besides setting up.
        said: tokio::sync::mpsc::UnboundedReceiver<Signal>,
        _task: AbortOnDrop,
    }

    impl DirectViewer {
        /// Starts watching. `answers: false` is a viewer no connection reaches.
        async fn watch(audience: &Audience, answers: bool) -> Self {
            use super::super::direct::peer::{candidate_signal, received, send, PeerEvent};
            use super::super::direct::receive::{answer, Incoming};
            use super::super::direct::WATCHING;
            use livekit::webrtc::peer_connection::TrackEvent;
            use livekit::webrtc::prelude::MediaStreamTrack;
            use std::collections::HashMap;

            let room = Arc::clone(&audience.viewer);
            let streamer = audience.streamer.local_participant().identity();
            let stun = audience.stun.clone();
            let mut events = room.subscribe();
            room.local_participant()
                .set_attributes(HashMap::from([(WATCHING.to_owned(), streamer.to_string())]))
                .await
                .unwrap();
            let (track_tx, tracks) = tokio::sync::mpsc::unbounded_channel();
            let (connection_tx, connections) = tokio::sync::mpsc::unbounded_channel();
            let (said_tx, said) = tokio::sync::mpsc::unbounded_channel();
            let task = tauri::async_runtime::spawn(async move {
                let (peer_tx, mut peer_events) = tokio::sync::mpsc::unbounded_channel();
                let mut incoming: Option<Incoming> = None;
                loop {
                    tokio::select! {
                        event = events.recv() => {
                            let Some(event) = event else { return };
                            let Some((from, signal)) = received(&event) else { continue };
                            if from != streamer {
                                continue;
                            }
                            match signal {
                                Signal::Offer { session, sdp } if answers => {
                                    let made = answer(
                                        &room, &streamer, session, &sdp, stun.as_deref(), &peer_tx,
                                    )
                                    .await
                                    .unwrap();
                                    let _ = connection_tx.send(made.peer.connection.clone());
                                    incoming = Some(made);
                                }
                                Signal::Offer { .. } => {}
                                Signal::Ice { mid, line, candidate, .. } => {
                                    if let Some(incoming) = &incoming {
                                        incoming.peer.add_candidate(&mid, line, &candidate).await;
                                    }
                                }
                                other => {
                                    let _ = said_tx.send(other);
                                }
                            }
                        }
                        Some((session, event)) = peer_events.recv() => match event {
                            PeerEvent::Candidate(candidate) => {
                                send(&room, &streamer, &candidate_signal(session, &candidate)).await;
                            }
                            PeerEvent::Track(TrackEvent { track: MediaStreamTrack::Video(track), .. }) => {
                                let _ = track_tx.send(track);
                            }
                            PeerEvent::Track(_) | PeerEvent::State(_) => {}
                        },
                    }
                }
            });
            Self {
                tracks,
                connections,
                said,
                _task: AbortOnDrop(task),
            }
        }

        async fn track(&mut self) -> RtcVideoTrack {
            tokio::time::timeout(Duration::from_secs(15), self.tracks.recv())
                .await
                .expect("the picture comes on the direct connection")
                .unwrap()
        }

        /// Bytes of picture received so far.
        async fn received(connection: &PeerConnection) -> u64 {
            use livekit::webrtc::stats::RtcStats;
            connection
                .get_stats()
                .await
                .unwrap()
                .into_iter()
                .filter_map(|s| match s {
                    RtcStats::InboundRtp(rtp) => Some(rtp.inbound.bytes_received),
                    _ => None,
                })
                .sum()
        }
    }

    impl Audience {
        async fn gather(name: &str) -> Self {
            use crate::voice::room::tests::camp_room;
            use livekit::RoomOptions;
            use oc_camp_client::{CampClient, DeviceKey};

            let (camp, dir, params) = camp_room(name).await;
            let (streamer, _) = Room::connect(&params.url, &params.token, RoomOptions::default())
                .await
                .unwrap();
            let client = CampClient::new(&camp.links.join);
            let session = client
                .login(
                    &DeviceKey::generate(),
                    "Зритель",
                    Some(camp.links.join.token.as_str()),
                )
                .await
                .unwrap();
            let token = client.room_token(&session, "c0").await.unwrap().token;
            let (viewer, events) = Room::connect(&params.url, &token, RoomOptions::default())
                .await
                .unwrap();
            Self {
                camp,
                dir,
                streamer: Arc::new(streamer),
                viewer: Arc::new(viewer),
                events,
                seen: Vec::new(),
                stun: super::super::stun_url(&params.url),
            }
        }

        /// A track of the stream in the room as the viewer gets it. The streamer's, by
        /// identity: every camp in these tests has its room `c0` on one LiveKit, where someone
        /// from another test, or from a run just ended, may still count as present with a dead
        /// track.
        async fn track_named(&mut self, name: &str) -> livekit::track::RemoteVideoTrack {
            use livekit::track::RemoteTrack;
            let streamer = self.streamer.local_participant().identity();
            let seen = self
                .seen
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, t)| t.clone());
            if let Some(track) = seen {
                return track;
            }
            tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    if let Some(livekit::RoomEvent::TrackSubscribed {
                        track: RemoteTrack::Video(track),
                        publication,
                        participant,
                    }) = self.events.recv().await
                    {
                        if participant.identity() == streamer {
                            assert_eq!(publication.source(), STREAM_SOURCE);
                            if publication.name() == name {
                                return track;
                            }
                            self.seen.push((publication.name(), track));
                        }
                    }
                }
            })
            .await
            .expect("the viewer gets the stream's track")
        }

        async fn leave(self) {
            let _ = self.viewer.close().await;
            let _ = self.streamer.close().await;
            self.camp.stop().await;
            let _ = std::fs::remove_dir_all(self.dir);
        }
    }

    /// How many frames decode in `seconds`, and their size.
    async fn watch(track: &RtcVideoTrack, seconds: u64) -> (u32, (u32, u32)) {
        use futures_util::StreamExt;
        use livekit::webrtc::video_stream::native::NativeVideoStream;

        let mut decoded = NativeVideoStream::new(track.clone());
        let mut count = 0;
        let mut size = (0, 0);
        let _ = tokio::time::timeout(Duration::from_secs(seconds), async {
            while let Some(frame) = decoded.next().await {
                count += 1;
                size = (frame.buffer.width(), frame.buffer.height());
            }
        })
        .await;
        (count, size)
    }

    /// One picture and then nothing, like a window that does not change.
    struct Still {
        stripes: Stripes,
        given: bool,
    }

    impl Frames for Still {
        fn next(&mut self, wait: Duration) -> Option<I420Buffer> {
            if std::mem::replace(&mut self.given, true) {
                std::thread::sleep(wait);
                return None;
            }
            self.stripes.next(wait)
        }
    }

    #[test]
    #[ignore = "needs a local LiveKit: `pnpm livekit`"]
    fn a_picture_that_does_not_change_still_reaches_a_viewer() {
        tauri::async_runtime::block_on(async {
            let room = Audience::gather("stream-still").await;
            let mut viewer = DirectViewer::watch(&room, true).await;
            let stream = ScreenStream::run(
                Arc::clone(&room.streamer),
                room.stun.clone(),
                q(720, 30),
                EncoderChoice::Best,
                || {
                    Ok(Box::new(Still {
                        stripes: Stripes {
                            width: 1280,
                            height: 720,
                            frame: 0,
                        },
                        given: false,
                    }) as Box<dyn Frames>)
                },
            )
            .await
            .unwrap();
            let track = viewer.track().await;
            let _ = watch(&track, 1).await;
            let (count, size) = watch(&track, 3).await;
            assert_eq!(size, (1280, 720));
            assert!(count > 45, "near 30 a second, got {count}");
            stream.stop().await;
            room.leave().await;
        });
    }

    /// A viewer no connection reaches asks the room, and the light layer starts there; nobody
    /// asking, it stops, and the full layer goes on directly all the while (ADR-0065, 0081).
    #[test]
    #[ignore = "needs a local LiveKit: `pnpm livekit`"]
    fn the_light_layer_comes_when_asked_and_stops_when_not() {
        use std::collections::HashMap;

        tauri::async_runtime::block_on(async {
            let mut room = Audience::gather("stream-light").await;
            let mut viewer = DirectViewer::watch(&room, true).await;
            let stream = ScreenStream::run(
                Arc::clone(&room.streamer),
                room.stun.clone(),
                q(720, 60),
                EncoderChoice::Best,
                || {
                    Ok(Box::new(Stripes {
                        width: 1280,
                        height: 720,
                        frame: 0,
                    }) as Box<dyn Frames>)
                },
            )
            .await
            .unwrap();
            let full = viewer.track().await;
            let light = room.track_named(LIGHT_TRACK).await.rtc_track();
            let (count, _) = watch(&light, 2).await;
            assert_eq!(count, 0, "nobody has asked");

            let ask = |whose: String| {
                let attributes = HashMap::from([(ASK_LIGHT.to_owned(), whose)]);
                let viewer = &room.viewer;
                async move {
                    viewer
                        .local_participant()
                        .set_attributes(attributes)
                        .await
                        .unwrap();
                }
            };
            ask(room.streamer.local_participant().identity().to_string()).await;
            let _ = watch(&light, 2).await;
            let (count, size) = watch(&light, 3).await;
            assert!((470..=480).contains(&size.1), "{size:?}");
            assert!(count > 45, "near 30 a second, got {count}");
            let (count, size) = watch(&full, 3).await;
            assert_eq!(size, (1280, 720));
            assert!(count > 90, "the full layer keeps its pace, got {count}");

            ask(String::new()).await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            let (count, _) = watch(&light, 2).await;
            assert_eq!(count, 0, "nobody asks any more");

            stream.stop().await;
            room.leave().await;
        });
    }

    #[test]
    fn the_light_layer_is_lighter_than_any_full_one() {
        assert_eq!(light_quality(q(1440, 60)), q(720, 30));
        assert_eq!(light_quality(q(1080, 30)), q(720, 30));
        assert_eq!(light_quality(q(720, 60)), q(480, 30));
        for height in [720, 1080, 1440] {
            for fps in [30, 60] {
                assert!(light_bitrate(q(height, fps)) * 3 < bitrate(q(height, fps)) * 2);
            }
        }
    }

    /// A direct connection starts at the ceiling (ADR-0081), so the full layer is steered to
    /// near it and the pictures arrive at that rate within seconds: no climbing like in the
    /// room (ADR-0062, 0067). Noise, not stripes: stripes squeeze to ~150 kbit/s and would pass
    /// on the start bitrate alone (ADR-0092).
    #[test]
    #[ignore = "needs LiveKit: pnpm livekit"]
    fn a_stream_gets_its_bitrate_at_once() {
        tauri::async_runtime::block_on(async {
            let room = Audience::gather("stream-ramp").await;
            let mut viewer = DirectViewer::watch(&room, true).await;
            let stream = ScreenStream::run(
                Arc::clone(&room.streamer),
                room.stun.clone(),
                q(720, 60),
                EncoderChoice::Best,
                || Ok(Box::new(Noise::new(1280, 720)) as Box<dyn Frames>),
            )
            .await
            .unwrap();
            let track = viewer.track().await;
            let connection = viewer.connections.recv().await.unwrap();
            let _ = watch(&track, 1).await;
            let ceiling = f64::from(bitrate(q(720, 60)));
            let mut target = 0.0;
            for _ in 0..16 {
                target = f64::from(stream.steering.full_target.load(Ordering::Relaxed));
                if target > ceiling * 0.8 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            let before = DirectViewer::received(&connection).await;
            tokio::time::sleep(Duration::from_secs(2)).await;
            let arrived = DirectViewer::received(&connection).await - before;
            eprintln!(
                "target {target} of {ceiling}, {} bit/s arrived",
                arrived * 4
            );
            assert!(target > ceiling * 0.8, "target {target} of {ceiling}");
            // Noise fills any bitrate, so this is the stream itself at its ceiling, in its
            // first seconds — not the start bitrate the connection was told (ADR-0092).
            #[allow(clippy::cast_precision_loss)]
            let arrived_bps = (arrived * 4) as f64;
            assert!(
                arrived_bps > ceiling * 0.8,
                "{arrived_bps} bit/s arrived of {ceiling}"
            );
            stream.stop().await;
            room.leave().await;
        });
    }

    /// A viewer no direct connection reaches is told to take the light layer from the room
    /// (ADR-0081).
    #[test]
    #[ignore = "needs LiveKit: pnpm livekit"]
    fn a_viewer_no_connection_reaches_is_sent_round() {
        tauri::async_runtime::block_on(async {
            let room = Audience::gather("stream-relay").await;
            let mut viewer = DirectViewer::watch(&room, false).await;
            let stream = ScreenStream::run(
                Arc::clone(&room.streamer),
                room.stun.clone(),
                q(720, 30),
                EncoderChoice::Best,
                || {
                    Ok(Box::new(Stripes {
                        width: 1280,
                        height: 720,
                        frame: 0,
                    }) as Box<dyn Frames>)
                },
            )
            .await
            .unwrap();
            let said = tokio::time::timeout(Duration::from_secs(20), viewer.said.recv())
                .await
                .expect("the streamer gives up on the connection")
                .unwrap();
            assert!(matches!(said, Signal::Relay { .. }), "{said:?}");
            stream.stop().await;
            room.leave().await;
        });
    }

    /// A real window of ours through the direct capture: its size, a new size, and its end.
    /// Needs a desktop, so not in CI.
    #[test]
    #[ignore = "needs a desktop"]
    fn a_real_window_is_captured_resized_and_lost() {
        use windows::core::w;
        use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, PostMessageW,
            PostQuitMessage, RegisterClassW, SetWindowPos, CW_USEDEFAULT, MSG, SWP_NOMOVE,
            SWP_NOZORDER, WINDOW_EX_STYLE, WM_CLOSE, WM_DESTROY, WNDCLASSW, WS_OVERLAPPEDWINDOW,
            WS_VISIBLE,
        };

        extern "system" fn procedure(w: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
            if m == WM_DESTROY {
                // SAFETY: called on the thread that owns the window.
                unsafe { PostQuitMessage(0) };
                return LRESULT(0);
            }
            // SAFETY: the system's own default for what it just sent us.
            unsafe { DefWindowProcW(w, m, a, b) }
        }
        let frame_of = |capture: &mut Desktop, wanted: &dyn Fn(u32) -> bool| {
            let begun = Instant::now();
            while begun.elapsed() < Duration::from_secs(5) {
                if let Some(frame) = capture.next(Duration::from_millis(50)) {
                    if wanted(frame.height()) {
                        return Some((frame.width(), frame.height()));
                    }
                }
            }
            None
        };

        let (handle_tx, handle_rx) = mpsc::channel();
        let pump = std::thread::spawn(move || {
            // SAFETY: the class and window live for this thread's message loop; `message`
            // outlives each call.
            unsafe {
                let instance = GetModuleHandleW(None).unwrap();
                let class = WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hInstance: instance.into(),
                    lpszClassName: w!("OcCaptureTest"),
                    ..WNDCLASSW::default()
                };
                RegisterClassW(&raw const class);
                let window = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("OcCaptureTest"),
                    w!("capture test"),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    640,
                    480,
                    None,
                    None,
                    Some(instance.into()),
                    None,
                )
                .unwrap();
                handle_tx.send(window.0 as u64).unwrap();
                let mut message = MSG::default();
                while GetMessageW(&raw mut message, None, 0, 0).as_bool() {
                    DispatchMessageW(&raw const message);
                }
            }
        });
        let id = handle_rx.recv().unwrap();
        let window = HWND(id as *mut _);
        let mut capture = Desktop::open(SourceKind::Window, id, q(1080, 30)).unwrap();
        let first = frame_of(&mut capture, &|_| true).expect("the first frame");
        assert!((600..=640).contains(&first.0), "{first:?}");
        assert!((440..=480).contains(&first.1), "{first:?}");

        // SAFETY: the window is alive until the `WM_CLOSE` below.
        unsafe { SetWindowPos(window, None, 0, 0, 800, 700, SWP_NOMOVE | SWP_NOZORDER) }.unwrap();
        let bigger = frame_of(&mut capture, &|h| h > 600).expect("frames of the new size");
        assert!((760..=800).contains(&bigger.0), "{bigger:?}");

        assert!(!capture.gone());
        // SAFETY: posting to a live window; its thread then closes it.
        unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.unwrap();
        pump.join().unwrap();
        assert!(capture.gone());
    }

    /// A viewer's fps of the real first screen at 1080p60. Needs a desktop, so not in CI;
    /// prints the numbers to look at.
    #[test]
    #[ignore = "needs a desktop and a local LiveKit: `pnpm livekit`"]
    fn the_real_screen_reaches_a_viewer_at_speed() {
        tauri::async_runtime::block_on(async {
            let room = Audience::gather("stream-real").await;
            let mut viewer = DirectViewer::watch(&room, true).await;
            let screen = list_sources()
                .into_iter()
                .find(|s| s.kind == SourceKind::Screen)
                .expect("a screen");
            // Another quality to measure: `OC_TEST_QUALITY=1440x60`.
            let (height, fps) = std::env::var("OC_TEST_QUALITY")
                .ok()
                .and_then(|v| {
                    let (h, f) = v.split_once('x')?;
                    Some((h.parse().ok()?, f.parse().ok()?))
                })
                .unwrap_or((1080, 60));
            let stream = ScreenStream::start(
                Arc::clone(&room.streamer),
                room.stun.clone(),
                screen.kind,
                screen.id,
                q(height, fps),
                false,
            )
            .await
            .unwrap();
            let track = viewer.track().await;
            // The first frames settle the connection: a second, then count.
            let _ = watch(&track, 1).await;
            let seconds = 6;
            let (count, size) = watch(&track, seconds).await;
            eprintln!(
                "viewer: {:.1} fps at {size:?}",
                f64::from(count) / seconds as f64
            );
            assert_eq!(size.1, height);
            assert!(
                count > fps * 2 / 3 * seconds as u32,
                "near {fps} a second, got {count}"
            );
            stream.stop().await;
            room.leave().await;
        });
    }

    /// A tone on each side, and nothing else, must arrive each on its own side: stereo is
    /// not a given, the encoder takes it from the negotiation. The streamer's microphone is
    /// published first, as in a real channel, and stays mono.
    #[test]
    #[ignore = "needs a local LiveKit: `pnpm livekit`"]
    fn the_sound_of_a_stream_reaches_a_viewer_in_stereo() {
        use crate::stream::sound::tests::{
            test_publish, test_send, test_source, tone_in, TEST_FRAME, TEST_RATE,
        };
        use futures_util::StreamExt;
        use livekit::options::TrackPublishOptions;
        use livekit::track::{LocalAudioTrack, LocalTrack, RemoteTrack, TrackSource as Source};
        use livekit::webrtc::audio_source::native::NativeAudioSource;
        use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
        use livekit::webrtc::audio_stream::native::NativeAudioStream;

        const LEFT: f64 = 440.0;
        const RIGHT: f64 = 1000.0;
        tauri::async_runtime::block_on(async {
            let mut room = Audience::gather("stream-sound").await;
            let mic_source = NativeAudioSource::new(AudioSourceOptions::default(), 48_000, 1, 0);
            let mic =
                LocalAudioTrack::create_audio_track("mic", RtcAudioSource::Native(mic_source));
            room.streamer
                .local_participant()
                .publish_track(
                    LocalTrack::Audio(mic.clone()),
                    TrackPublishOptions {
                        source: Source::Microphone,
                        ..TrackPublishOptions::default()
                    },
                )
                .await
                .expect("the microphone is published");
            let source = test_source();
            test_publish(&room.streamer, source.clone()).await;
            let sending = Arc::new(AtomicBool::new(true));
            let feeder = std::thread::spawn({
                let sending = Arc::clone(&sending);
                move || {
                    let mut n = 0.0_f64;
                    let mut next = Instant::now();
                    let mut frame = vec![0_i16; TEST_FRAME];
                    while sending.load(Ordering::Relaxed) {
                        for pair in frame.as_chunks_mut::<2>().0 {
                            let at = std::f64::consts::TAU * n / TEST_RATE;
                            pair[0] = (6000.0 * (at * LEFT).sin()) as i16;
                            pair[1] = (6000.0 * (at * RIGHT).sin()) as i16;
                            n += 1.0;
                        }
                        test_send(&source, &frame);
                        next += Duration::from_millis(10);
                        std::thread::sleep(next.saturating_duration_since(Instant::now()));
                    }
                }
            });
            let streamer = room.streamer.local_participant().identity();
            let track = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    if let Some(livekit::RoomEvent::TrackSubscribed {
                        track: RemoteTrack::Audio(track),
                        publication,
                        participant,
                    }) = room.events.recv().await
                    {
                        if participant.identity() == streamer
                            && publication.source() == Source::ScreenshareAudio
                        {
                            return track;
                        }
                    }
                }
            })
            .await
            .expect("the sound arrives");
            let mut stream = NativeAudioStream::new(track.rtc_track(), 48_000, 2);
            let mut heard: Vec<i16> = Vec::new();
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(3) {
                let frame = tokio::time::timeout(Duration::from_secs(2), stream.next())
                    .await
                    .expect("frames keep coming")
                    .expect("the track goes on");
                // The first second settles the decoder.
                if started.elapsed() > Duration::from_secs(1) {
                    heard.extend_from_slice(&frame.data);
                }
            }
            sending.store(false, Ordering::Relaxed);
            feeder.join().unwrap();
            let on_left = (tone_in(&heard, 0, 2, LEFT), tone_in(&heard, 0, 2, RIGHT));
            let on_right = (tone_in(&heard, 1, 2, LEFT), tone_in(&heard, 1, 2, RIGHT));
            eprintln!("left {on_left:.0?}, right {on_right:.0?}");
            assert!(on_left.0 > 3000.0, "the left tone on the left: {on_left:?}");
            assert!(
                on_right.1 > 3000.0,
                "the right tone on the right: {on_right:?}"
            );
            assert!(on_left.1 < 600.0, "no right tone on the left: {on_left:?}");
            assert!(
                on_right.0 < 600.0,
                "no left tone on the right: {on_right:?}"
            );
            room.leave().await;
        });
    }

    #[test]
    #[ignore = "needs a local LiveKit: `pnpm livekit`"]
    fn a_stream_says_when_its_source_is_gone() {
        tauri::async_runtime::block_on(async {
            let room = Audience::gather("stream-source-gone").await;
            let mut stream = ScreenStream::run(
                Arc::clone(&room.streamer),
                room.stun.clone(),
                q(720, 30),
                EncoderChoice::Best,
                || {
                    Ok(Box::new(Closing {
                        stripes: Stripes {
                            width: 1280,
                            height: 720,
                            frame: 0,
                        },
                        left: 30,
                    }) as Box<dyn Frames>)
                },
            )
            .await
            .unwrap();
            tokio::time::timeout(Duration::from_secs(10), stream.ended())
                .await
                .expect("the stream ends by itself")
                .unwrap_err();
            assert_eq!(
                room.streamer.local_participant().track_publications().len(),
                1,
                "the light layer: the full one goes only on direct connections"
            );
            stream.stop().await;
            assert!(room
                .streamer
                .local_participant()
                .track_publications()
                .is_empty());
            room.leave().await;
        });
    }

    #[test]
    #[ignore = "needs a local LiveKit: `pnpm livekit`"]
    fn a_stream_reaches_another_member_and_decodes() {
        tauri::async_runtime::block_on(async {
            let room = Audience::gather("stream").await;
            let mut viewer = DirectViewer::watch(&room, true).await;
            let stream = ScreenStream::run(
                Arc::clone(&room.streamer),
                room.stun.clone(),
                q(720, 30),
                EncoderChoice::Best,
                || {
                    Ok(Box::new(Stripes {
                        width: 1280,
                        height: 720,
                        frame: 0,
                    }) as Box<dyn Frames>)
                },
            )
            .await
            .unwrap();
            let track = viewer.track().await;
            let (count, size) = watch(&track, 4).await;
            eprintln!("decoded {count} frames, {size:?}");
            assert_eq!(size, (1280, 720));
            assert!(count >= 60, "about 30 a second for 4 s, got {count}");
            stream.stop().await;
            room.leave().await;
        });
    }
}
