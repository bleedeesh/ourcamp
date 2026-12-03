//! Watching someone's stream (ADR-0053): while a [`Viewer`] lives, we take the stream's track
//! in the room, and the frames go straight to the picture in the viewer's window. Only a few
//! numbers reach the page.
//!
//! The picture comes through the camp, as the streamer chose it (ADR-0114). Your own stream
//! comes from your own pipeline, with no track at all (ADR-0112).

mod arrivals;
mod awake;
mod pacing;
mod render;
mod surface;

use std::collections::{HashMap, VecDeque};
use std::num::NonZeroIsize;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use livekit::prelude::*;
use livekit::webrtc::audio_stream::native::{NativeAudioStream, NativeAudioStreamOptions};
use livekit::webrtc::prelude::I420Buffer;
use livekit::webrtc::stats::RtcStats;
use livekit::webrtc::video_frame::{FrameMetadata, VideoBuffer};
use livekit::webrtc::video_stream::native::NativeVideoStream;
use oc_proto::WatchStats;
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
};
use tauri::{Emitter, WebviewWindow};
use tokio::sync::{mpsc, Notify};

use super::preview::{Next, Preview};
use super::{ViewStatus, STREAM_SOURCE, STREAM_TRACK, WATCHING};
use crate::audio::engine::StreamOutlet;
use crate::voice::room::{play, AbortOnDrop, REMOTE_QUEUE_FRAMES};
use arrivals::{Arrivals, Received, Steps};
use awake::KeepDisplayOn;
use pacing::Pacing;
use render::Painter;
use surface::{Input, VideoSurface};
/// The numbers of the panel for the viewer's page. Must match `STREAM_VIEW_EVENT` in
/// `src/engine/tauri-stream-api.ts`.
const VIEW_EVENT: &str = "stream://view";
/// What was done to the picture, for the page. Must match `STREAM_INPUT_EVENT` there.
const INPUT_EVENT: &str = "stream://input";
/// The viewer exists and can be asked: the page may have opened before it did. Must match
/// `STREAM_READY_EVENT` there.
const READY_EVENT: &str = "stream://ready";

/// Pictures waiting longer than this many are dropped, the oldest first: the wait for
/// evenness is two frames at most, so only a stalled screen gets here.
const MOST_WAITING: usize = 8;

/// A picture and its moment to go on the screen (ADR-0115).
struct Timed {
    at: Instant,
    picture: I420Buffer,
    /// A new picture, not the last one again.
    new: bool,
}

/// What goes to the render thread: the pictures in the order of their moments. Of those
/// whose moment has come, only the newest is drawn.
#[derive(Default)]
struct Mailbox {
    pictures: VecDeque<Timed>,
    size: Option<(u32, u32)>,
    stop: bool,
    /// The new pictures as they went on the screen.
    steps: Steps,
}

#[derive(Default)]
struct Shared {
    mailbox: Mutex<Mailbox>,
    wake: Condvar,
}

impl Shared {
    fn with(&self, change: impl FnOnce(&mut Mailbox)) {
        change(&mut self.mailbox.lock().unwrap_or_else(PoisonError::into_inner));
        self.wake.notify_one();
    }
}

/// Someone's stream open in the viewer's window.
pub struct Viewer {
    user_id: String,
    name: String,
    window: WebviewWindow,
    surface: VideoSurface,
    shared: Arc<Shared>,
    status: Arc<Mutex<ViewStatus>>,
    render: JoinHandle<()>,
    stop: tokio::sync::oneshot::Sender<()>,
    follow: tauri::async_runtime::JoinHandle<()>,
    mixer_replaced: Arc<Notify>,
    /// Your own stream's pictures, each time it starts again; `None` for someone else's.
    own: Option<mpsc::UnboundedSender<Arc<Preview>>>,
    /// How the stream reached us over the last seconds, for the camp (ADR-0115).
    report: Arc<Mutex<Option<WatchStats>>>,
}

impl Viewer {
    /// Starts watching `user_id` in `window`; with `own`, your own stream from its pictures.
    ///
    /// # Errors
    /// If the picture has nowhere to go; as text for the UI.
    pub async fn start(
        room: Arc<Room>,
        user_id: String,
        name: String,
        window: WebviewWindow,
        outlet: StreamOutlet,
        own: Option<Arc<Preview>>,
    ) -> Result<Self, String> {
        let surface = make_surface(&window).await?;
        let shared = Arc::new(Shared::default());
        let (ready, painted) = tokio::sync::oneshot::channel();
        let render = std::thread::Builder::new()
            .name("oc-stream-view".into())
            .spawn({
                let shared = Arc::clone(&shared);
                move || render_thread(surface, &shared, ready)
            })
            .map_err(|e| e.to_string())?;
        painted.await.map_err(|_| {
            oc_i18n::tr!("Не удалось показать картинку", "Couldn’t show the picture").to_owned()
        })??;

        let status = Arc::new(Mutex::new(ViewStatus::default()));
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let mixer_replaced = Arc::new(Notify::new());
        let (previews, own_previews) = mpsc::unbounded_channel();
        let is_own = own.is_some();
        if let Some(preview) = own {
            let _ = previews.send(preview);
        }
        let report = Arc::new(Mutex::new(None));
        let follow_task = tauri::async_runtime::spawn(follow(
            Follow {
                room,
                identity: ParticipantIdentity::from(user_id.clone()),
                surface,
                shared: Arc::clone(&shared),
                status: Arc::clone(&status),
                window: window.clone(),
                frames: None,
                video: None,
                received: Received::default(),
                shown: false,
                arrivals: Arrivals::new(Instant::now()),
                pacing: Pacing::new(),
                report: Arc::clone(&report),
                outlet,
                sound: None,
                own: is_own,
                preview: None,
            },
            own_previews,
            stopped,
            Arc::clone(&mixer_replaced),
        ));
        Ok(Self {
            user_id,
            name,
            window,
            surface,
            shared,
            status,
            render,
            stop,
            follow: follow_task,
            mixer_replaced,
            own: is_own.then_some(previews),
            report,
        })
    }

    /// How the stream reached us over the last seconds, not taken yet (ADR-0115).
    pub fn take_report(&self) -> Option<WatchStats> {
        self.report
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Whether this is your own stream.
    pub const fn is_own(&self) -> bool {
        self.own.is_some()
    }

    /// Your stream started again: its pictures come from here on.
    pub fn own_stream(&self, preview: Arc<Preview>) {
        if let Some(previews) = &self.own {
            let _ = previews.send(preview);
        }
    }

    pub fn user_id(&self) -> &str {
        &self.user_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Tells the page it can ask for its context now.
    pub fn announce(&self) {
        let _ = self.window.emit_to(self.window.label(), READY_EVENT, ());
    }

    /// The panel's numbers now, for a page that has just opened.
    pub fn status(&self) -> ViewStatus {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Brings the window forward, for someone who clicks LIVE again.
    pub fn raise(&self) {
        let _ = self.window.unminimize();
        let _ = self.window.show();
        let _ = self.window.set_focus();
    }

    /// The picture's place in the window, in its pixels, as the page laid it out.
    pub fn place(&self, x: i32, y: i32, width: u32, height: u32) {
        let (w, h) = (
            i32::try_from(width).unwrap_or(i32::MAX),
            i32::try_from(height).unwrap_or(i32::MAX),
        );
        self.surface.place(x, y, w, h);
        self.shared.with(|m| m.size = Some((width, height)));
    }

    /// There is a new mixer: the sound starts over in it.
    pub fn mixer_replaced(&self) {
        self.mixer_replaced.notify_one();
    }

    /// Stops watching and closes the window. The surface goes before the window that holds
    /// it, and the render thread may need the window's thread to finish a frame: this must
    /// not run on that thread.
    pub async fn close(self) {
        let _ = self.stop.send(());
        let _ = self.follow.await;
        self.shared.with(|m| m.stop = true);
        let render = self.render;
        let _ = tauri::async_runtime::spawn_blocking(move || render.join()).await;
        close_window(&self.window).await;
    }
}

/// Destroys the window and waits until it is gone: `destroy` only asks, and the label stays
/// taken until the window's thread gets to it, so the next stream could not open.
async fn close_window(window: &WebviewWindow) {
    let (gone, wait) = tokio::sync::oneshot::channel();
    let gone = Mutex::new(Some(gone));
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            if let Some(gone) = gone.lock().unwrap_or_else(PoisonError::into_inner).take() {
                let _ = gone.send(());
            }
        }
    });
    if window.destroy().is_ok() {
        // Bounded: if the event is ever missed, the worst is one failed opening.
        let _ = tokio::time::timeout(Duration::from_secs(5), wait).await;
    }
}

/// Makes the child window on the thread of its parent, and tells the page about input.
async fn make_surface(window: &WebviewWindow) -> Result<VideoSurface, String> {
    let parent = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
    let page = window.clone();
    let (made, surface) = tokio::sync::oneshot::channel();
    window
        .run_on_main_thread(move || {
            let result = VideoSurface::create(parent, move |input| {
                let name = match input {
                    Input::DoubleClick => "doubleClick",
                    Input::Escape => "escape",
                };
                let _ = page.emit_to(page.label(), INPUT_EVENT, name);
            });
            let _ = made.send(result);
        })
        .map_err(|e| e.to_string())?;
    surface.await.map_err(|e| e.to_string())?.map_err(|e| {
        oc_i18n::trf!(
            "Не удалось создать окно картинки: {e}",
            "Couldn’t create the picture window: {e}"
        )
    })
}

struct Screen {
    painter: Painter,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

/// Sets `wgpu` up for the child window.
fn make_screen(target: VideoSurface) -> Result<Screen, String> {
    tauri::async_runtime::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let hwnd = NonZeroIsize::new(target.raw()).ok_or(oc_i18n::tr!(
            "Нет окна для картинки",
            "No window for the picture"
        ))?;
        // SAFETY: the child window lives until its parent is destroyed, and `Viewer::close`
        // joins this thread, which owns the surface, before destroying the parent.
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(RawDisplayHandle::Windows(WindowsDisplayHandle::new())),
                raw_window_handle: RawWindowHandle::Win32(Win32WindowHandle::new(hwnd)),
            })
        }
        .map_err(|e| e.to_string())?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..wgpu::RequestAdapterOptions::default()
            })
            .await
            .map_err(|e| e.to_string())?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .map_err(|e| e.to_string())?;
        let capabilities = surface.get_capabilities(&adapter);
        // Plain 8 bits, not sRGB: the shader already gives the values to show, a second
        // conversion would wash the picture out.
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                )
            })
            .ok_or(oc_i18n::tr!(
                "Видеокарта не умеет показывать картинку",
                "The graphics card can’t show the picture"
            ))?;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: 1,
            height: 1,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 1,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            color_space: wgpu::SurfaceColorSpace::Auto,
            view_formats: Vec::new(),
        };
        let painter = Painter::new(device, queue, format);
        // Pictures can come before the page has said the size, and drawing needs a configured
        // surface.
        surface.configure(painter.device(), &config);
        Ok(Screen {
            painter,
            surface,
            config,
        })
    })
}

impl Screen {
    fn resize(&mut self, size: (u32, u32)) {
        let (width, height) = surface_size(
            size,
            self.painter.device().limits().max_texture_dimension_2d,
        );
        if (width, height) == (self.config.width, self.config.height) {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(self.painter.device(), &self.config);
    }

    /// Draws the picture and puts it on the screen at the next refresh.
    fn draw(&self) {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(self.painter.device(), &self.config);
                return;
            }
            // The window is covered, or the moment is unlucky: the next picture tries again.
            _ => return,
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.painter
            .draw(&view, (self.config.width, self.config.height));
        self.painter.queue().present(frame);
    }
}

/// The surface for a place of `size`: a window can be squeezed to nothing, and stretched over
/// several screens past what the device draws (wgpu panics on either); beyond that the
/// picture is stretched to the window, which is better than none.
fn surface_size(size: (u32, u32), most: u32) -> (u32, u32) {
    (size.0.clamp(1, most), size.1.clamp(1, most))
}

/// Draws the pictures at their moments until told to stop (ADR-0115). A thread of its own:
/// presenting waits for the screen's refresh, and nothing else should wait with it. The
/// thread sleeps until the next picture's moment and puts it on the screen at the refresh
/// after it, the newest of those whose moment has come. Only a new picture or a new size is
/// presented (ADR-0117): a window presenting on every refresh gets a plane of its own on some
/// screens, and going on and off it flashes black stripes.
fn render_thread(
    target: VideoSurface,
    shared: &Shared,
    ready: tokio::sync::oneshot::Sender<Result<(), String>>,
) {
    let mut screen = match make_screen(target) {
        Ok(screen) => {
            let _ = ready.send(Ok(()));
            screen
        }
        Err(e) => {
            let _ = ready.send(Err(oc_i18n::trf!(
                "Не удалось показать картинку: {e}",
                "Couldn’t show the picture: {e}"
            )));
            return;
        }
    };
    // Watching is not input: the screen must not go dark as if nobody were there.
    let _awake = KeepDisplayOn::new();
    loop {
        let (due, size) = {
            let mut mailbox = shared
                .mailbox
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            loop {
                if mailbox.stop {
                    return;
                }
                let now = Instant::now();
                let mut due = None;
                while mailbox.pictures.front().is_some_and(|p| p.at <= now) {
                    due = mailbox.pictures.pop_front();
                }
                if due.is_some() || mailbox.size.is_some() {
                    break (due, mailbox.size.take());
                }
                // Until the next picture's moment, or until something comes.
                mailbox = match mailbox.pictures.front().map(|p| p.at - now) {
                    Some(wait) => {
                        shared
                            .wake
                            .wait_timeout(mailbox, wait)
                            .unwrap_or_else(PoisonError::into_inner)
                            .0
                    }
                    None => shared
                        .wake
                        .wait(mailbox)
                        .unwrap_or_else(PoisonError::into_inner),
                };
            }
        };
        if let Some(size) = size {
            screen.resize(size);
        }
        if let Some(due) = &due {
            screen.painter.upload(&due.picture);
        }
        screen.draw();
        if due.is_some_and(|d| d.new) {
            let now = Instant::now();
            shared
                .mailbox
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .steps
                .shown(now);
        }
    }
}

struct Follow {
    /// Your own stream: no track, no sound, nobody told you watch.
    own: bool,
    /// Your own stream's pictures, while it goes.
    preview: Option<Arc<Preview>>,
    room: Arc<Room>,
    identity: ParticipantIdentity,
    surface: VideoSurface,
    shared: Arc<Shared>,
    status: Arc<Mutex<ViewStatus>>,
    window: WebviewWindow,
    /// The pictures coming on the stream's track.
    frames: Option<NativeVideoStream>,
    /// The stream's track, for what it brought (ADR-0120).
    video: Option<RemoteVideoTrack>,
    received: Received,
    /// The child window is showing.
    shown: bool,
    /// The pictures that came, for the panel and the log.
    arrivals: Arrivals,
    /// When each picture goes on the screen (ADR-0115).
    pacing: Pacing,
    /// How the stream reached us, for the camp.
    report: Arc<Mutex<Option<WatchStats>>>,
    outlet: StreamOutlet,
    /// The sound playing, for as long as it stays in here.
    sound: Option<AbortOnDrop>,
}

impl Follow {
    fn publication(
        &self,
        wanted: impl Fn(&RemoteTrackPublication) -> bool,
    ) -> Option<RemoteTrackPublication> {
        self.room
            .remote_participants()
            .get(&self.identity)?
            .track_publications()
            .into_values()
            .find(|p| wanted(p))
    }

    fn sound_publication(&self) -> Option<RemoteTrackPublication> {
        self.publication(|p| p.source() == TrackSource::ScreenshareAudio)
    }

    fn picture_publication(&self) -> Option<RemoteTrackPublication> {
        self.publication(is_stream)
    }

    fn is_picture(
        &self,
        participant: &RemoteParticipant,
        publication: &RemoteTrackPublication,
    ) -> bool {
        self.is_streamers(participant) && is_stream(publication)
    }

    fn show_track(&mut self, track: &RemoteVideoTrack) {
        self.frames = Some(NativeVideoStream::new(track.rtc_track()));
        self.video = Some(track.clone());
        self.received.reset();
    }

    /// kbit/s the stream's track brought since the last reading; 0 without one.
    async fn read_received(&mut self, now: Instant) -> u32 {
        let Some(track) = &self.video else {
            return 0;
        };
        let Ok(stats) = track.get_stats().await else {
            return 0;
        };
        let total = stats
            .into_iter()
            .filter_map(|s| match s {
                RtcStats::InboundRtp(rtp) => Some(rtp.inbound.bytes_received),
                _ => None,
            })
            .sum();
        self.received.reading(now, total)
    }

    fn is_streamers(&self, participant: &RemoteParticipant) -> bool {
        participant.identity() == self.identity
    }

    fn is_sound(
        &self,
        participant: &RemoteParticipant,
        publication: &RemoteTrackPublication,
    ) -> bool {
        self.is_streamers(participant) && publication.source() == TrackSource::ScreenshareAudio
    }

    fn play_sound(&mut self, track: &RemoteAudioTrack) {
        self.sound = None;
        let Some((input, rate)) = self.outlet.open() else {
            return;
        };
        let stream = NativeAudioStream::with_options(
            track.rtc_track(),
            i32::try_from(rate).expect("sample rate fits in i32"),
            2,
            NativeAudioStreamOptions {
                queue_size_frames: Some(REMOTE_QUEUE_FRAMES),
            },
        );
        self.sound = Some(AbortOnDrop(tauri::async_runtime::spawn(play(
            stream, input,
        ))));
        self.report(|s| s.sound = true);
    }

    fn sound_ended(&mut self) {
        if self.sound.take().is_some() {
            self.outlet.close();
            self.report(|s| s.sound = false);
        }
    }

    /// You, and everyone with the attribute for this stream.
    fn watchers(&self) -> Vec<String> {
        let wanted: &str = self.identity.as_str();
        let others = self
            .room
            .remote_participants()
            .into_values()
            .filter(|p| p.attributes().get(WATCHING).is_some_and(|w| w == wanted))
            .map(|p| p.identity().to_string());
        watchers(self.room.local_participant().identity().to_string(), others)
    }

    /// Only a change goes to the page.
    fn report(&self, change: impl FnOnce(&mut ViewStatus)) {
        let now = {
            let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
            let before = status.clone();
            change(&mut status);
            (*status != before).then(|| status.clone())
        };
        if let Some(now) = now {
            let _ = self.window.emit_to(self.window.label(), VIEW_EVENT, now);
        }
    }

    fn recount(&self) {
        let watchers = self.watchers();
        self.report(|s| s.watchers = watchers);
    }

    /// The stream is gone, for now: its window waits in case it comes back.
    fn ended(&mut self) {
        self.pacing.reset();
        self.shared.with(|m| m.steps.pause());
        self.frames = None;
        self.video = None;
        self.received.reset();
        self.shown = false;
        self.surface.show(false);
        self.report(|s| {
            s.live = false;
            s.height = 0;
            s.fps = 0;
            s.kbps = 0;
        });
    }

    /// A picture came, with what the streamer marked on it: to the screen at its moment.
    fn picture(&mut self, picture: I420Buffer, marks: Option<&FrameMetadata>) {
        let height = picture.height();
        let due = self
            .pacing
            .due(Instant::now(), marks.and_then(|m| m.user_timestamp));
        let new = self
            .arrivals
            .frame(marks.and_then(|m| m.frame_id), due.late);
        self.shared.with(|m| {
            m.pictures.push_back(Timed {
                at: due.at,
                picture,
                new,
            });
            while m.pictures.len() > MOST_WAITING {
                m.pictures.pop_front();
            }
        });
        if !self.shown {
            self.surface.show(true);
            self.shown = true;
        }
        self.report(|s| {
            s.live = true;
            s.height = height;
        });
    }

    /// Every [`arrivals::REPORT_EVERY`]: how the pictures came, to the log, and for someone
    /// else's stream to the camp as well (ADR-0115).
    fn say_how_it_came(&mut self, now: Instant) {
        let height = self
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .height;
        let stats = {
            let mut mailbox = self
                .shared
                .mailbox
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.arrivals
                .report(now, &mut mailbox.steps, self.pacing.delay(), height)
        };
        let Some(mut stats) = stats else {
            return;
        };
        stats.kbps = self.received.report(stats.seconds);
        eprintln!("{}", arrivals::line(&stats));
        if !self.own {
            stats.streamer = self.identity.to_string();
            *self.report.lock().unwrap_or_else(PoisonError::into_inner) = Some(stats);
        }
    }

    fn event(&mut self, event: RoomEvent) {
        match event {
            RoomEvent::TrackPublished {
                publication,
                participant,
            } if self.is_sound(&participant, &publication)
                || self.is_picture(&participant, &publication) =>
            {
                publication.set_subscribed(true);
            }
            RoomEvent::TrackSubscribed {
                track: RemoteTrack::Video(track),
                publication,
                participant,
            } if self.is_picture(&participant, &publication) => self.show_track(&track),
            RoomEvent::TrackSubscribed {
                track: RemoteTrack::Audio(track),
                publication,
                participant,
            } if self.is_sound(&participant, &publication) => self.play_sound(&track),
            RoomEvent::TrackUnsubscribed {
                publication,
                participant,
                ..
            }
            | RoomEvent::TrackUnpublished {
                publication,
                participant,
            } if self.is_sound(&participant, &publication) => self.sound_ended(),
            RoomEvent::TrackUnpublished {
                publication,
                participant,
            } if self.is_picture(&participant, &publication) => self.ended(),
            RoomEvent::ParticipantDisconnected(participant) => {
                if self.is_streamers(&participant) {
                    self.ended();
                    self.sound_ended();
                }
                self.recount();
            }
            RoomEvent::ParticipantAttributesChanged { .. } | RoomEvent::ParticipantConnected(_) => {
                self.recount();
            }
            _ => {}
        }
    }
}

/// Your own stream's next picture; never, without one going.
async fn next_preview(preview: Option<&Preview>) -> Next {
    match preview {
        Some(preview) => preview.next().await,
        None => std::future::pending().await,
    }
}

async fn next_frame(
    frames: &mut Option<NativeVideoStream>,
) -> Option<livekit::webrtc::video_frame::BoxVideoFrame> {
    match frames {
        Some(frames) => frames.next().await,
        None => std::future::pending().await,
    }
}

/// Whether this publication is a stream's picture (ADR-0114).
fn is_stream(publication: &RemoteTrackPublication) -> bool {
    publication.source() == STREAM_SOURCE && publication.name() == STREAM_TRACK
}

/// Says in the room whose stream we watch, an empty value when we stop: everyone counts the
/// viewers by it (ADR-0053, 0100).
async fn say_watching(room: &Room, whose: String) {
    let attributes = HashMap::from([(WATCHING.to_owned(), whose)]);
    if let Err(e) = room.local_participant().set_attributes(attributes).await {
        eprintln!("[ourcamp] stream viewers: {e}");
    }
}

/// Takes the stream's tracks and carries pictures for as long as the viewer lives.
async fn follow(
    mut this: Follow,
    mut previews: mpsc::UnboundedReceiver<Arc<Preview>>,
    mut stopped: tokio::sync::oneshot::Receiver<()>,
    mixer_replaced: Arc<Notify>,
) {
    // Before looking at what is there: nothing can fall between the two.
    let mut events = this.room.subscribe();
    if !this.own {
        if let Some(publication) = this.sound_publication() {
            publication.set_subscribed(true);
            if let Some(RemoteTrack::Audio(track)) = publication.track() {
                this.play_sound(&track);
            }
        }
        if let Some(publication) = this.picture_publication() {
            publication.set_subscribed(true);
            if let Some(RemoteTrack::Video(track)) = publication.track() {
                this.show_track(&track);
            }
        }
        say_watching(&this.room, this.identity.to_string()).await;
    }
    this.recount();

    let mut second = tokio::time::interval(Duration::from_secs(1));
    // A late tick is not made up for with quick ones: the rate is counted by the time anyway.
    second.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = &mut stopped => break,
            () = mixer_replaced.notified() => {
                if this.sound.is_some() {
                    if let Some(RemoteTrack::Audio(track)) =
                        this.sound_publication().and_then(|p| p.track())
                    {
                        this.play_sound(&track);
                    }
                }
            }
            _ = second.tick() => {
                let now = Instant::now();
                let fps = this.arrivals.fps(now);
                let kbps = this.read_received(now).await;
                this.report(|s| {
                    s.fps = fps;
                    s.kbps = kbps;
                });
                this.say_how_it_came(now);
            }
            frame = next_frame(&mut this.frames) => match frame {
                Some(frame) => this.picture(frame.buffer.to_i420(), frame.frame_metadata.as_ref()),
                None => this.frames = None,
            },
            next = next_preview(this.preview.as_deref()) => match next {
                Next::Picture(picture) => this.picture(picture, None),
                Next::Ended => {
                    this.ended();
                    if let Some(preview) = this.preview.take() {
                        preview.want(false);
                    }
                }
            },
            Some(preview) = previews.recv() => {
                if let Some(old) = this.preview.replace(Arc::clone(&preview)) {
                    old.want(false);
                }
                preview.want(true);
            }
            event = events.recv() => match event {
                Some(event) => this.event(event),
                None => break,
            },
        }
    }

    this.frames = None;
    if let Some(preview) = this.preview.take() {
        preview.want(false);
    }
    if this.own {
        return;
    }
    for publication in [this.sound_publication(), this.picture_publication()]
        .into_iter()
        .flatten()
    {
        publication.set_subscribed(false);
    }
    this.sound_ended();
    say_watching(&this.room, String::new()).await;
}

/// The panel's order: you first, then the others by id, so the group does not shuffle when
/// the room lists them differently.
fn watchers(me: String, others: impl Iterator<Item = String>) -> Vec<String> {
    let mut others: Vec<String> = others.filter(|id| *id != me).collect();
    others.sort_unstable();
    others.dedup();
    let mut all = Vec::with_capacity(others.len() + 1);
    all.push(me);
    all.extend(others);
    all
}

#[cfg(test)]
mod watcher_tests {
    use super::{surface_size, watchers};

    #[test]
    fn a_surface_is_never_empty_nor_past_what_the_device_draws() {
        assert_eq!(surface_size((1920, 1080), 8192), (1920, 1080));
        assert_eq!(surface_size((0, 0), 8192), (1, 1));
        assert_eq!(surface_size((960, 65_438), 8192), (960, 8192));
    }

    #[test]
    fn you_come_first_and_the_others_keep_their_places() {
        let others = ["vera", "anya", "me", "anya"].map(str::to_owned);
        assert_eq!(
            watchers("me".to_owned(), others.into_iter()),
            ["me", "anya", "vera"].map(str::to_owned)
        );
        assert_eq!(watchers("me".to_owned(), std::iter::empty()), ["me"]);
    }
}
