//! From a screen to the room, on the stream's own thread: frames as I420 at the chosen
//! size, NV12 for the encoder, encoded frames to the SDK. The encoder is tied to that
//! thread (COM); only the capture callback and the published source cross it.
//!
//! One track in the room, at the size and frame rate the streamer chose: the camp hands it to
//! every viewer (ADR-0114). Only the bitrate follows the streamer's line, and never below half
//! the ceiling (`super::rate`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use livekit::options::{
    DegradationPreference, FrameMetadataFeatures, TrackPublishOptions, VideoCodec,
    VideoEncoderBackend, VideoEncoding,
};
use livekit::publication::LocalTrackPublication;
use livekit::track::{LocalTrack, LocalVideoTrack};
use livekit::webrtc::desktop_capturer::{
    CaptureError, DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions, DesktopFrame,
};
use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::video_frame::{
    EncodedFrameType, EncodedVideoCodec, EncodedVideoFrame, FrameMetadata, I420Buffer, VideoBuffer,
};
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
use livekit::Room;
use oc_proto::StreamStats;
use tokio::sync::oneshot;
use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

use super::mf::{EncoderChoice, EncoderSettings, H264Encoder};
use super::pace::{Even, Pace};
use super::preview::Preview;
use super::rate::full_target;
use super::sound::{Com, StreamSound};
use super::wgc::{screen_monitor, Picture, Target, WindowCapture};
use super::{
    bitrate, bitrate_override, Sending, SourceKind, StreamQuality, StreamSource, STREAM_SOURCE,
    STREAM_TRACK,
};

/// The first frame must come within this, or the source is not there to capture.
const FIRST_FRAME: Duration = Duration::from_secs(5);
/// `WebRTC` may ask for little on a bad link; below this the picture is mush anyway.
const MIN_BITRATE: u32 = 300_000;
/// How often the stream says in the log how its frames went (ADR-0097).
const REPORT_EVERY: Duration = Duration::from_secs(10);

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
        ..quality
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

/// A frame at the chosen size, and when its source made it.
struct Captured {
    picture: I420Buffer,
    at: Instant,
    /// Frames the source made since the one before this that never came this far: the
    /// capture or the encoder was busy.
    missed: u32,
}

impl Captured {
    /// A frame made just now.
    fn now(picture: I420Buffer) -> Self {
        Self {
            picture,
            at: Instant::now(),
            missed: 0,
        }
    }
}

/// Where frames come from: the screen, or a test's generator.
trait Frames {
    /// The newest frame, waiting for one at most `wait`; `None` when none came.
    fn next(&mut self, wait: Duration) -> Option<Captured>;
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
    frames: mpsc::Receiver<Captured>,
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
            .map_err(start_failed)?;
        opened.recv().unwrap_or_else(|_| {
            Err(oc_i18n::tr!(
                "Захват остановился при запуске",
                "Capture stopped while starting"
            )
            .to_owned())
        })?;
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
    sender: mpsc::Sender<Captured>,
    gone: Arc<AtomicBool>,
    stop: &AtomicBool,
    opened: &mpsc::Sender<Result<(), String>>,
) {
    let tick = Duration::from_secs_f64(1.0 / f64::from(quality.fps));
    let target = match kind {
        SourceKind::Window => Some(Target::Window(HWND(id as *mut _))),
        SourceKind::Screen => screen_monitor(id).map(Target::Screen),
    };
    let direct = target
        .ok_or_else(|| "no such screen".to_owned())
        .and_then(|target| {
            Com::init()
                .and_then(|com| Ok((com, WindowCapture::open(target, tick)?)))
                .map_err(|e| e.to_string())
        });
    match direct {
        Ok((_com, mut capture)) => {
            eprintln!("[oc-stream] capture: {kind:?}, directly");
            let _ = opened.send(Ok(()));
            let result = capture.run(stop, |picture, at, missed| {
                if let Some(picture) = picture_to_i420(picture, quality) {
                    let _ = sender.send(Captured {
                        picture,
                        at,
                        missed,
                    });
                }
            });
            if let Err(e) = result {
                eprintln!("[oc-stream] capture: {e}");
                gone.store(true, Ordering::Relaxed);
            }
            return;
        }
        Err(e) => eprintln!("[oc-stream] capture: {kind:?} directly: {e}; through the SDK"),
    }
    let Some(mut capturer) = capturer(kind) else {
        let _ = opened.send(Err(oc_i18n::tr!(
            "Захват экрана на этом компьютере недоступен",
            "Screen capture isn’t available on this computer"
        )
        .to_owned()));
        return;
    };
    let Some(source) = capturer
        .get_source_list()
        .into_iter()
        .find(|s| s.id() == id)
    else {
        let _ = opened.send(Err(oc_i18n::tr!(
            "Этого экрана или окна больше нет",
            "This screen or window is gone"
        )
        .to_owned()));
        return;
    };
    // The SDK's frames are as old as the call that asks for them: this pace is the source's.
    capturer.start_capture(Some(source), move |result| match result {
        Ok(frame) => {
            if let Some(picture) = to_i420(&frame, quality) {
                let _ = sender.send(Captured::now(picture));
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
    fn next(&mut self, wait: Duration) -> Option<Captured> {
        let mut newest = self.frames.recv_timeout(wait).ok()?;
        for frame in self.frames.try_iter() {
            let missed = newest.missed + 1 + frame.missed;
            newest = Captured { missed, ..frame };
        }
        Some(newest)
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
    encoder: String,
}

/// The stream's track, as the room should know it.
fn stream_options(max_bitrate: u32, fps: u32) -> TrackPublishOptions {
    // Each frame says when it was captured and which picture it shows (ADR-0115): the viewer
    // shows them evenly by the first and counts only new pictures by the second.
    let mut marks = FrameMetadataFeatures::default();
    marks.user_timestamp = true;
    marks.frame_id = true;
    TrackPublishOptions {
        frame_metadata_features: marks,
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

/// Puts the stream's track in the room.
async fn publish(
    room: &Room,
    source: NativeVideoSource,
    max_bitrate: u32,
    fps: u32,
) -> Result<LocalTrackPublication, String> {
    let track = LocalVideoTrack::create_video_track(STREAM_TRACK, RtcVideoSource::Native(source));
    room.local_participant()
        .publish_track(LocalTrack::Video(track), stream_options(max_bitrate, fps))
        .await
        .map_err(start_failed)
}

/// A running stream in the room.
pub struct ScreenStream {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    room: Arc<Room>,
    /// The stream's track in the room (ADR-0114).
    track_sid: livekit::id::TrackSid,
    ended: Option<oneshot::Receiver<()>>,
    sound: Option<StreamSound>,
    sound_problem: Option<String>,
    sending: Arc<Sending>,
    /// The pictures for your own viewer's window (ADR-0112).
    preview: Arc<Preview>,
}

impl ScreenStream {
    /// Starts streaming a screen or window to the viewers in `room`, with its `sound` if
    /// asked. Without sound is still a stream: see [`Self::sound_problem`].
    ///
    /// # Errors
    /// The source is gone, no encoder works, or the room refused the track (forbidden to
    /// speak, ADR-0028); as text for the UI.
    pub async fn start(
        room: Arc<Room>,
        kind: SourceKind,
        id: u64,
        quality: StreamQuality,
        sound: bool,
    ) -> Result<Self, String> {
        let mut stream = Self::run(room, quality, EncoderChoice::Best, move || {
            Ok(Box::new(Desktop::open(kind, id, quality)?) as Box<dyn Frames>)
        })
        .await?;
        if sound {
            match StreamSound::start(Arc::clone(&stream.room), kind, id).await {
                Ok(sound) => stream.sound = Some(sound),
                Err(e) => {
                    eprintln!("[oc-stream] sound: {e}");
                    stream.sound_problem = Some(oc_i18n::trf!(
                        "Стрим идёт без звука: {e}",
                        "The stream goes on without sound: {e}"
                    ));
                }
            }
        }
        Ok(stream)
    }

    /// Why the sound that was asked for did not start.
    pub fn sound_problem(&self) -> Option<String> {
        self.sound_problem.clone()
    }

    /// What the stream sends, counted as it goes (ADR-0101).
    pub fn sending(&self) -> Arc<Sending> {
        Arc::clone(&self.sending)
    }

    /// The pictures as they go, for your own viewer's window (ADR-0112).
    pub fn preview(&self) -> Arc<Preview> {
        Arc::clone(&self.preview)
    }

    async fn run(
        room: Arc<Room>,
        quality: StreamQuality,
        choice: EncoderChoice,
        open: impl FnOnce() -> Result<Box<dyn Frames>, String> + Send + 'static,
    ) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let go = Arc::new(AtomicBool::new(false));
        let sending = Arc::new(Sending::default());
        let preview = Arc::new(Preview::default());
        let (ready_tx, ready_rx) = oneshot::channel();
        let (ended_tx, ended) = oneshot::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("oc-stream".into())
            .spawn({
                let (stop, go, sending, preview) = (
                    Arc::clone(&stop),
                    Arc::clone(&go),
                    Arc::clone(&sending),
                    Arc::clone(&preview),
                );
                move || {
                    // Dropped when the thread ends, whatever ended it.
                    let _ended = ended_tx;
                    stream_thread(
                        open, quality, choice, &stop, &go, &sending, &preview, ready_tx,
                    );
                }
            })
            .map_err(start_failed)?;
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
                return Err(stopped_while_starting());
            }
        };
        eprintln!("[oc-stream] encoder: {}", ready.encoder);
        let publication = match publish(
            &room,
            ready.source,
            ceiling(quality, quality.height),
            quality.fps,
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
        Ok(Self {
            stop,
            thread: Some(thread),
            room,
            track_sid: publication.sid(),
            ended: Some(ended),
            sound: None,
            sound_problem: None,
            sending,
            preview,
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
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = tauri::async_runtime::spawn_blocking(move || thread.join()).await;
        }
        if let Err(e) = self
            .room
            .local_participant()
            .unpublish_track(&self.track_sid)
            .await
        {
            eprintln!("[oc-stream] unpublish: {e}");
        }
        self.preview.end();
    }
}

/// The times the stream's frames carry, from the moment each was captured (ADR-0097); the
/// viewer shows them by these (ADR-0115). New pictures get even times (`Even`, ADR-0116);
/// a repeat, or the same picture again, its own. Always forward: a repeat stamped when it was
/// sent may come just before a new one captured a moment earlier.
struct Stamps {
    started: Instant,
    last: Option<i64>,
    even: Even,
    /// The stream's interval, µs.
    least: f64,
}

impl Stamps {
    fn new(started: Instant, fps: u32) -> Self {
        Self {
            started,
            last: None,
            even: Even::default(),
            least: 1_000_000.0 / f64::from(fps.max(1)),
        }
    }

    /// Microseconds from the stream's start for a frame captured `at`, past the last one given.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "microseconds of a stream fit an f64 exactly for centuries"
    )]
    fn of(&mut self, at: Instant, new: bool) -> i64 {
        let micros = i64::try_from(at.saturating_duration_since(self.started).as_micros())
            .unwrap_or(i64::MAX);
        let time = if new {
            self.even.of(micros as f64, self.least).round() as i64
        } else {
            self.even.sent_at(micros as f64);
            micros
        };
        let stamp = self.last.map_or(time, |last| time.max(last + 1));
        self.last = Some(stamp);
        stamp
    }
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

    /// One picture encoded and on its way, with its time. `key` is the wish for a key frame,
    /// until met. The rate follows what `WebRTC` finds on the streamer's line to the camp, between
    /// half the ceiling and the ceiling (ADR-0114).
    fn send(
        &mut self,
        frame: &I420Buffer,
        timestamp: i64,
        picture: u32,
        source: &NativeVideoSource,
        key: &mut bool,
    ) -> Result<(), String> {
        *key |= source.take_keyframe_request();
        if let Some(rate) = source.take_rate_control_request() {
            let estimate = u32::try_from(rate.target_bitrate_bps).unwrap_or(u32::MAX);
            let target = full_target(self.bitrate, [estimate]).max(MIN_BITRATE);
            if target != self.applied {
                self.encoder.set_bitrate(target);
                self.applied = target;
            }
        }
        self.fill(frame);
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
                frame_metadata: Some(marks(unit.timestamp_us, picture)),
            });
        }
        Ok(())
    }
}

/// What a frame carries to the viewers (ADR-0115): when it was captured, in microseconds
/// from the stream's start (never 0, which means none), and the number of its picture.
fn marks(timestamp_us: i64, picture: u32) -> FrameMetadata {
    FrameMetadata {
        user_timestamp: Some(u64::try_from(timestamp_us).unwrap_or(0).max(1)),
        frame_id: Some(picture),
        user_data: None,
    }
}

/// A picture's fingerprint (ADR-0115): every eighth row of its brightness, enough to tell a
/// new picture from the same one again. Not a guard against anything: a change it misses only
/// counts as the same picture.
fn fingerprint(picture: &I420Buffer) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let (stride, _, _) = picture.strides();
    let (y, _, _) = picture.data();
    let width = picture.width() as usize;
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for row in y.chunks(stride.max(1) as usize).step_by(8) {
        let row = &row[..width.min(row.len())];
        let (words, rest) = row.as_chunks::<8>();
        for word in words {
            hash = (hash ^ u64::from_le_bytes(*word)).wrapping_mul(PRIME);
        }
        for &byte in rest {
            hash = (hash ^ u64::from(byte)).wrapping_mul(PRIME);
        }
    }
    hash
}

/// The pictures sent, by number (ADR-0115): a frame gets a new number only when it shows a
/// picture other than the last one sent.
#[derive(Default)]
struct Numbering {
    number: u32,
    print: Option<u64>,
}

impl Numbering {
    /// Whether a picture of this fingerprint is the one sent last.
    fn is_sent(&self, print: u64) -> bool {
        self.print == Some(print)
    }

    /// The number for a frame sent with the picture of fingerprint `print`, and whether it is
    /// a new picture; `None`: a repeat of what was sent, which shows nothing new.
    fn of(&mut self, print: Option<u64>) -> (u32, bool) {
        let Some(print) = print else {
            return (self.number, false);
        };
        let new = self.print.replace(print) != Some(print);
        if new {
            // Never 0: that is no number at all.
            self.number = self.number.wrapping_add(1).max(1);
        }
        (self.number, new)
    }
}

/// What becomes of a frame from the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Take {
    /// The picture on the stream already.
    Same,
    /// A new picture the pace thins out.
    Thinned,
    /// A new picture that goes.
    Send,
}

/// What becomes of a frame captured `at` with the picture of fingerprint `print`. The picture
/// on the stream already is not offered to the pace (ADR-0118): it must not take the place of
/// a new one the pace would thin out next. A still source is kept up by the repeats.
fn take(numbering: &Numbering, pace: &mut Pace, at: Instant, print: u64) -> Take {
    if numbering.is_sent(print) {
        Take::Same
    } else if pace.offer(at) {
        Take::Send
    } else {
        Take::Thinned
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
    sending: &Sending,
    preview: &Preview,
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
            let _ = ready.send(Err(oc_i18n::tr!(
                "Этот экран или окно не отдаёт кадры",
                "This screen or window gives no frames"
            )
            .to_owned()));
            return;
        }
        std::thread::sleep(tick);
    };
    let (width, height) = (first.picture.width(), first.picture.height());
    let encoding = match Encoding::new(width, height, quality.fps, ceiling(quality, height), choice)
    {
        Ok(encoding) => encoding,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let source = NativeVideoSource::new_encoded(VideoResolution { width, height });
    let name = encoding.encoder.name().to_owned();
    if ready
        .send(Ok(Ready {
            source: source.clone(),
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
    pump(
        frames.as_mut(),
        Some(first),
        encoding,
        &source,
        quality,
        choice,
        stop,
        started,
        sending,
        preview,
    );
}

/// How the frames went, for the log every [`REPORT_EVERY`] (ADR-0097): a stream that jerks
/// says here whether its source gave too few frames, the capture lost some, or the pace did.
#[derive(Default)]
struct Report {
    /// Frames the source made.
    made: u32,
    /// Of them, those the capture or the encoder was too busy for.
    missed: u32,
    /// Of them, those the pace thinned out: a source faster than the stream.
    thinned: u32,
    /// Of the frames sent that the source made, those showing the same picture as the one
    /// before (ADR-0115).
    same: u32,
    /// Frames sent, the repeats among them, and the new pictures among them.
    sent: u32,
    repeated: u32,
    new: u32,
    /// Of the repeats, those that carried a picture not sent before: a frame the pace had
    /// thinned out, going late. The rest show again what the viewers already have.
    late: u32,
    /// Between two frames sent that the source made: the longest wait, and how many waits
    /// were longer than one and a half of the stream's intervals.
    longest: Duration,
    long: u32,
}

impl Report {
    fn note_gap(&mut self, gap: Duration, interval: Duration) {
        self.longest = self.longest.max(gap);
        if gap > interval * 3 / 2 {
            self.long += 1;
        }
    }

    fn say(&self, over: Duration) {
        eprintln!(
            "[oc-stream] {} s: {} frames from the source ({} missed by the capture, {} thinned \
             out, {} the same picture), {} sent ({} new pictures, {} repeats, {} of them a \
             thinned frame late); longest wait {} ms, {} waits over 1.5 frames",
            over.as_secs(),
            self.made,
            self.missed,
            self.thinned,
            self.same,
            self.sent,
            self.new,
            self.repeated,
            self.late,
            self.longest.as_millis(),
            self.long,
        );
    }

    /// The same, for the camp's log (ADR-0115).
    fn stats(&self, over: Duration, quality: StreamQuality, kbps: u32) -> StreamStats {
        StreamStats {
            seconds: u32::try_from(over.as_secs()).unwrap_or(u32::MAX),
            height: quality.height,
            fps: quality.fps,
            made: self.made,
            missed: self.missed,
            thinned: self.thinned,
            same: self.same,
            sent: self.sent,
            repeated: self.repeated,
            new: self.new,
            longest_ms: u32::try_from(self.longest.as_millis()).unwrap_or(u32::MAX),
            kbps,
        }
    }
}

/// Sends frames until told to stop: each new one as it comes, as long as the pace takes it
/// (ADR-0097). A source that stays still gives no frames; then the last one is sent again,
/// half a frame's time after the next should have come, so a viewer coming in gets its key
/// frame and the stream does not fall quiet.
#[allow(clippy::too_many_arguments, reason = "one call, right above")]
fn pump(
    frames: &mut dyn Frames,
    mut current: Option<Captured>,
    mut encoding: Encoding,
    source: &NativeVideoSource,
    quality: StreamQuality,
    choice: EncoderChoice,
    stop: &AtomicBool,
    started: Instant,
    sending: &Sending,
    preview: &Preview,
) {
    let mut pace = Pace::new(quality.fps);
    let interval = pace.interval();
    let mut stamps = Stamps::new(started, quality.fps);
    let mut key = true;
    let mut last: Option<I420Buffer> = None;
    // `last` holds a picture the pace thinned out, not sent yet.
    let mut unsent = false;
    // When the last frame sent that the source made was made.
    let mut last_made: Option<Instant> = None;
    let mut repeat_at = Instant::now() + interval * 3 / 2;
    let mut report = Report::default();
    let mut reported = Instant::now();
    let mut numbering = Numbering::default();
    // The fingerprint of `last`.
    let mut last_print: Option<u64> = None;
    while !stop.load(Ordering::Relaxed) {
        if frames.gone() {
            eprintln!("[oc-stream] the source is gone");
            return;
        }
        if reported.elapsed() >= REPORT_EVERY {
            report.say(reported.elapsed());
            sending.put_report(report.stats(reported.elapsed(), quality, encoding.applied / 1000));
            report = Report::default();
            reported = Instant::now();
        }
        let wait = repeat_at.saturating_duration_since(Instant::now());
        let (at, repeat) = match current.take().or_else(|| frames.next(wait)) {
            Some(frame) => {
                report.made += 1 + frame.missed;
                report.missed += frame.missed;
                let print = fingerprint(&frame.picture);
                last = Some(frame.picture);
                match take(&numbering, &mut pace, frame.at, print) {
                    Take::Same => {
                        report.same += 1;
                        continue;
                    }
                    Take::Thinned => {
                        last_print = Some(print);
                        report.thinned += 1;
                        unsent = true;
                        continue;
                    }
                    Take::Send => last_print = Some(print),
                }
                if let Some(before) = last_made.replace(frame.at) {
                    report.note_gap(frame.at.saturating_duration_since(before), interval);
                }
                (frame.at, false)
            }
            None if Instant::now() >= repeat_at && last.is_some() => {
                // A repeat is a frame of the stream like any other: it spends the pace's
                // credit, or the repeats would come on top of the stream's rate (ADR-0102).
                let now = Instant::now();
                if !pace.offer(now) {
                    repeat_at = now + interval / 2;
                    continue;
                }
                report.repeated += 1;
                report.late += u32::from(unsent);
                (now, true)
            }
            None => continue,
        };
        let Some(frame) = &mut last else {
            continue;
        };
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
        // A repeat of a frame thinned out still brings its picture: it gets a number.
        let (picture, new) = numbering.of(if repeat && !unsent { None } else { last_print });
        if let Err(e) = encoding.send(frame, stamps.of(at, new), picture, source, &mut key) {
            eprintln!("[oc-stream] {e}");
            return;
        }
        report.sent += 1;
        unsent = false;
        if new {
            report.new += 1;
            sending.sent(encoding.height);
        }
        preview.offer(frame);
        repeat_at = if repeat {
            // Still nothing new: the stream keeps its rate.
            at + interval
        } else {
            // The next frame is due a frame's time after this one; a repeat waits longer than
            // the pause of a source that gives its pictures in pairs, so a picture a little
            // late still comes first (ADR-0116). Not from long ago: a frame that took long on
            // its way does not bring the repeat on at once.
            let floor = Instant::now().checked_sub(interval).unwrap_or(at);
            at.max(floor) + pace.repeat_after()
        };
    }
}

/// The stream's thread ended before it started, as a sentence for the UI.
fn stopped_while_starting() -> String {
    oc_i18n::tr!(
        "Стрим остановился при запуске",
        "The stream stopped while starting"
    )
    .to_owned()
}

/// A stream that could not start, as a sentence for the UI.
fn start_failed(e: impl std::fmt::Display) -> String {
    oc_i18n::trf!(
        "Не удалось начать стрим: {e}",
        "Couldn’t start the stream: {e}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_picture_again_does_not_push_out_a_new_one() {
        // 60 new pictures a second, and after every sixth the same one again 11 ms later:
        // 70 frames a second, as the streamer's report showed while the viewer saw jerks.
        let start = Instant::now() + Duration::from_secs(1);
        let frames: Vec<(Instant, u64)> = (0..1800_u32)
            .flat_map(|n| {
                let at = start + Duration::from_secs_f64(f64::from(n) / 60.0);
                let again = (n % 6 == 5).then(|| (at + Duration::from_millis(11), u64::from(n)));
                std::iter::once((at, u64::from(n))).chain(again)
            })
            .collect();
        let mut pace = Pace::new(60);
        let mut numbering = Numbering::default();
        let (mut sent, mut thinned, mut same) = (0, 0, 0);
        for &(at, print) in &frames {
            match take(&numbering, &mut pace, at, print) {
                Take::Same => same += 1,
                Take::Thinned => thinned += 1,
                Take::Send => {
                    numbering.of(Some(print));
                    sent += 1;
                }
            }
        }
        assert_eq!((sent, thinned, same), (1800, 0, 300));
    }
    use livekit::track::RemoteVideoTrack;

    const fn q(height: u32, fps: u32) -> StreamQuality {
        StreamQuality {
            height,
            fps,
            ceilings: oc_proto::Ceilings::DEFAULT,
        }
    }

    #[test]
    fn a_fingerprint_tells_a_new_picture_from_the_same_one() {
        let picture = |shade: u8, row: usize| {
            let mut buffer = I420Buffer::new(64, 32);
            let (stride, _, _) = buffer.strides();
            let (y, _, _) = buffer.data_mut();
            // A new buffer holds whatever its memory held.
            y.fill(0);
            y[row * stride as usize + 5] = shade;
            buffer
        };
        assert_eq!(fingerprint(&picture(9, 0)), fingerprint(&picture(9, 0)));
        assert_ne!(fingerprint(&picture(9, 0)), fingerprint(&picture(10, 0)));
        assert_ne!(fingerprint(&picture(9, 16)), fingerprint(&picture(10, 16)));
        assert_eq!(
            fingerprint(&picture(9, 3)),
            fingerprint(&picture(10, 3)),
            "only every eighth row is looked at"
        );
        let marked = marks(0, 7);
        assert_eq!(
            (marked.user_timestamp, marked.frame_id),
            (Some(1), Some(7)),
            "never 0"
        );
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
        assert_eq!(bitrate(q(1080, 60)), 25_000_000);
        assert_eq!(bitrate(q(1080, 30)), 12_000_000);
        assert_eq!(bitrate(q(720, 60)), 10_000_000);
        assert_eq!(bitrate(q(720, 30)), 6_000_000);
        assert_eq!(bitrate(q(1440, 60)), 35_000_000);
        assert_eq!(bitrate(q(1440, 30)), 20_000_000);
    }

    #[test]
    fn stamps_count_from_the_capture_and_never_go_back() {
        let started = Instant::now();
        let mut stamps = Stamps::new(started, 60);
        assert_eq!(stamps.of(started + Duration::from_millis(16), true), 16_000);
        // A repeat stamped when sent, then a frame captured a moment before it.
        assert_eq!(
            stamps.of(started + Duration::from_millis(40), false),
            40_000
        );
        assert_eq!(
            stamps.of(started + Duration::from_millis(39), false),
            40_001
        );
        assert_eq!(
            stamps.of(started + Duration::from_millis(50), false),
            50_000
        );
    }

    #[test]
    fn a_small_picture_takes_no_more_than_its_size_asks() {
        assert_eq!(rate_for(q(1440, 60), 1440), 35_000_000);
        assert_eq!(rate_for(q(1440, 60), 1080), 25_000_000, "a 1080p screen");
        assert_eq!(rate_for(q(1440, 30), 600), 6_000_000, "a small window");
        assert_eq!(rate_for(q(1080, 60), 1000), 25_000_000, "just under 1080");
        assert_eq!(rate_for(q(720, 60), 720), 10_000_000);
    }

    /// A test source's own clock: a frame every sixtieth of a second, as a screen makes them,
    /// whatever the stream's pace.
    #[derive(Default)]
    struct SourceClock {
        next: Option<Instant>,
    }

    impl SourceClock {
        const STEP: Duration = Duration::from_nanos(16_666_667);

        /// Waits for the next frame's moment and gives it.
        fn tick(&mut self) -> Instant {
            let now = Instant::now();
            let due = self.next.unwrap_or(now);
            if due > now {
                std::thread::sleep(due - now);
            }
            // A source left waiting does not make up for it in a burst.
            self.next = Some(due.max(now) + Self::STEP);
            due
        }
    }

    /// Moving stripes at a fixed size.
    struct Stripes {
        width: u32,
        height: u32,
        frame: u32,
        clock: SourceClock,
    }

    impl Stripes {
        fn new(width: u32, height: u32) -> Self {
            Self {
                width,
                height,
                frame: 0,
                clock: SourceClock::default(),
            }
        }
    }

    impl Frames for Stripes {
        fn next(&mut self, _wait: Duration) -> Option<Captured> {
            let at = self.clock.tick();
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
            Some(Captured {
                picture: buffer,
                at,
                missed: 0,
            })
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
        clock: SourceClock,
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
                clock: SourceClock::default(),
            }
        }
    }

    impl Frames for Noise {
        fn next(&mut self, _wait: Duration) -> Option<Captured> {
            let at = self.clock.tick();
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
            Some(Captured {
                picture: buffer,
                at,
                missed: 0,
            })
        }
    }

    /// Stripes until the source closes, like a window being closed.
    struct Closing {
        stripes: Stripes,
        left: u32,
    }

    impl Frames for Closing {
        fn next(&mut self, _wait: Duration) -> Option<Captured> {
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
            }
        }

        /// The stream's next track as the viewer gets it through the camp (ADR-0114). The
        /// streamer's, by identity: every camp in these tests has its room `c0` on one LiveKit,
        /// where someone from another test may still count as present with a dead track.
        async fn stream_track(&mut self) -> RemoteVideoTrack {
            use livekit::track::RemoteTrack;
            let streamer = self.streamer.local_participant().identity();
            tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    if let Some(livekit::RoomEvent::TrackSubscribed {
                        track: RemoteTrack::Video(track),
                        publication,
                        participant,
                    }) = self.events.recv().await
                    {
                        if participant.identity() == streamer && publication.name() == STREAM_TRACK
                        {
                            assert_eq!(publication.source(), STREAM_SOURCE);
                            return track;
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

    /// Bytes of picture the viewer has received on `track` so far.
    async fn received(track: &RemoteVideoTrack) -> u64 {
        use livekit::webrtc::stats::RtcStats;
        track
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

    /// How many frames decode in `seconds`, and their size.
    async fn watch(track: &RemoteVideoTrack, seconds: u64) -> (u32, (u32, u32)) {
        use futures_util::StreamExt;
        use livekit::webrtc::video_stream::native::NativeVideoStream;

        let mut decoded = NativeVideoStream::new(track.rtc_track());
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

    /// What the frames of `seconds` carried (ADR-0115): how many came, how many had marks, the
    /// pictures' numbers, and whether their capture times only went forward.
    async fn marks_seen(
        track: &RemoteVideoTrack,
        seconds: u64,
    ) -> (u32, u32, std::collections::BTreeSet<u32>, bool) {
        use futures_util::StreamExt;
        use livekit::webrtc::video_stream::native::NativeVideoStream;

        let mut decoded = NativeVideoStream::new(track.rtc_track());
        let (mut frames, mut marked) = (0, 0);
        let mut numbers = std::collections::BTreeSet::new();
        let (mut last, mut forward) = (0, true);
        let _ = tokio::time::timeout(Duration::from_secs(seconds), async {
            while let Some(frame) = decoded.next().await {
                frames += 1;
                let Some(marks) = frame.frame_metadata else {
                    continue;
                };
                marked += 1;
                numbers.extend(marks.frame_id);
                if let Some(at) = marks.user_timestamp {
                    forward &= at > last;
                    last = at;
                }
            }
        })
        .await;
        (frames, marked, numbers, forward)
    }

    /// One picture and then nothing, like a window that does not change.
    struct Still {
        stripes: Stripes,
        given: bool,
    }

    impl Frames for Still {
        fn next(&mut self, wait: Duration) -> Option<Captured> {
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
            let mut room = Audience::gather("stream-still").await;
            let stream = ScreenStream::run(
                Arc::clone(&room.streamer),
                q(720, 30),
                EncoderChoice::Best,
                || {
                    Ok(Box::new(Still {
                        stripes: Stripes::new(1280, 720),
                        given: false,
                    }) as Box<dyn Frames>)
                },
            )
            .await
            .unwrap();
            let track = room.stream_track().await;
            let _ = watch(&track, 1).await;
            let (count, size) = watch(&track, 3).await;
            assert_eq!(size, (1280, 720));
            assert!(count > 45, "near 30 a second, got {count}");
            // The repeats carry the one picture's number: a viewer counts no motion (ADR-0115).
            let (frames, marked, numbers, forward) = marks_seen(&track, 2).await;
            assert_eq!(marked, frames, "every frame marked");
            assert_eq!(numbers.len(), 1, "{numbers:?}");
            assert!(forward, "capture times go forward");
            stream.stop().await;
            room.leave().await;
        });
    }

    /// Through the camp the picture keeps the size and frame rate the streamer chose, and its
    /// bitrate: never below half the ceiling, the floor of a slow line (ADR-0114). Noise, not
    /// stripes: stripes squeeze to ~150 kbit/s and would say nothing about the rate (ADR-0092).
    #[test]
    #[ignore = "needs LiveKit: pnpm livekit"]
    fn a_stream_through_the_camp_keeps_the_chosen_picture() {
        tauri::async_runtime::block_on(async {
            let mut room = Audience::gather("stream-ramp").await;
            let stream = ScreenStream::run(
                Arc::clone(&room.streamer),
                q(720, 60),
                EncoderChoice::Best,
                || Ok(Box::new(Noise::new(1280, 720)) as Box<dyn Frames>),
            )
            .await
            .unwrap();
            let track = room.stream_track().await;
            // The encoder and the estimate of the line find their pace first.
            let _ = watch(&track, 2).await;
            let ceiling = f64::from(bitrate(q(720, 60)));
            let before = received(&track).await;
            let (frames, size) = watch(&track, 3).await;
            let arrived = received(&track).await - before;
            #[allow(clippy::cast_precision_loss)]
            let arrived_bps = (arrived * 8) as f64 / 3.0;
            eprintln!("{frames} frames in 3 s at {size:?}, {arrived_bps:.0} bit/s of {ceiling}");
            assert_eq!(size, (1280, 720));
            // A slow runner's software encoder gives some 50 of the 60.
            assert!(frames >= 120, "60 fps: {frames} in 3 s");
            assert!(
                arrived_bps > ceiling * 0.4,
                "{arrived_bps} bit/s arrived of {ceiling}"
            );
            // Noise is a new picture every frame, and the marks come through the camp.
            let (frames, marked, numbers, forward) = marks_seen(&track, 2).await;
            assert_eq!(marked, frames, "every frame marked");
            assert!(
                numbers.len() * 10 >= frames as usize * 9,
                "{} pictures in {frames} frames",
                numbers.len()
            );
            assert!(forward, "capture times go forward");
            stream.stop().await;
            room.leave().await;
        });
    }

    /// A stream that stops and starts again reaches the viewer who kept its window: a new
    /// track in the room, taken like the first.
    #[test]
    #[ignore = "needs LiveKit: pnpm livekit"]
    fn a_stream_started_again_reaches_the_viewer_who_stayed() {
        tauri::async_runtime::block_on(async {
            let mut room = Audience::gather("stream-again").await;
            let start = |streamer: Arc<Room>| {
                ScreenStream::run(streamer, q(720, 30), EncoderChoice::Best, || {
                    Ok(Box::new(Stripes::new(1280, 720)) as Box<dyn Frames>)
                })
            };
            let stream = start(Arc::clone(&room.streamer)).await.unwrap();
            let (frames, _) = watch(&room.stream_track().await, 2).await;
            assert!(frames > 0, "the first time");
            stream.stop().await;

            let stream = start(Arc::clone(&room.streamer)).await.unwrap();
            let (frames, size) = watch(&room.stream_track().await, 2).await;
            assert!(frames > 0, "again");
            assert_eq!(size, (1280, 720));
            stream.stop().await;
            room.leave().await;
        });
    }

    /// Every screen through the direct capture: frames come with the time the system made
    /// them, fresh and in order. A screen that does not change gives none, so the cursor moves
    /// on each.
    /// Needs a desktop, so not in CI.
    #[test]
    #[ignore = "needs a desktop"]
    fn real_screens_give_frames_with_their_times() {
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
        use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos};
        let mut cursor = windows::Win32::Foundation::POINT::default();
        // SAFETY: `cursor` outlives the call.
        unsafe { GetCursorPos(&raw mut cursor) }.unwrap();
        for screen in list_sources()
            .into_iter()
            .filter(|s| s.kind == SourceKind::Screen)
        {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let monitor = super::super::wgc::screen_monitor(screen.id).unwrap();
            // SAFETY: `info` outlives the call and says its own size.
            assert!(unsafe { GetMonitorInfoW(monitor, &raw mut info) }.as_bool());
            let (x, y) = (
                i32::midpoint(info.rcMonitor.left, info.rcMonitor.right),
                i32::midpoint(info.rcMonitor.top, info.rcMonitor.bottom),
            );
            let mut capture = Desktop::open(SourceKind::Screen, screen.id, q(1080, 60)).unwrap();
            let begun = Instant::now();
            let mut times = Vec::new();
            while begun.elapsed() < Duration::from_secs(2) {
                // SAFETY: plain values; the cursor goes back where it was below.
                let _ = unsafe {
                    SetCursorPos(x + begun.elapsed().subsec_millis().cast_signed() % 40, y)
                };
                if let Some(frame) = capture.next(Duration::from_millis(20)) {
                    let age = frame.at.elapsed();
                    assert!(age < Duration::from_millis(200), "{age:?} old");
                    times.push(frame.at);
                }
            }
            let steps: Vec<f64> = times
                .windows(2)
                .map(|w| w[1].saturating_duration_since(w[0]).as_secs_f64() * 1000.0)
                .collect();
            eprintln!(
                "screen {}: {} frames in 2 s, steps {:?} ms",
                screen.id,
                times.len(),
                &steps[..steps.len().min(12)]
            );
            assert!(times.len() > 10, "{}", times.len());
            assert!(times.windows(2).all(|w| w[0] < w[1]), "in order");
        }
        // SAFETY: plain values.
        let _ = unsafe { SetCursorPos(cursor.x, cursor.y) };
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
                    let frame = frame.picture;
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
            let mut room = Audience::gather("stream-real").await;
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
                screen.kind,
                screen.id,
                q(height, fps),
                false,
            )
            .await
            .unwrap();
            let track = room.stream_track().await;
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
                q(720, 30),
                EncoderChoice::Best,
                || {
                    Ok(Box::new(Closing {
                        stripes: Stripes::new(1280, 720),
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
                "one track: the picture"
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
            let mut room = Audience::gather("stream").await;
            let stream = ScreenStream::run(
                Arc::clone(&room.streamer),
                q(720, 30),
                EncoderChoice::Best,
                || Ok(Box::new(Stripes::new(1280, 720)) as Box<dyn Frames>),
            )
            .await
            .unwrap();
            let track = room.stream_track().await;
            let (count, size) = watch(&track, 4).await;
            eprintln!("decoded {count} frames, {size:?}");
            assert_eq!(size, (1280, 720));
            assert!(count >= 60, "about 30 a second for 4 s, got {count}");
            stream.stop().await;
            room.leave().await;
        });
    }
}
