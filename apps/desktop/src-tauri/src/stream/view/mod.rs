//! Watching someone's stream (ADR-0053): while a [`Viewer`] lives, the streamer connects to
//! us directly and the frames go straight to the picture in the viewer's window. Only a few
//! numbers reach the page.
//!
//! Which layer comes is the streamer's choice; when no connection gets through, the light
//! layer comes through the room (ADR-0081).

mod arrivals;
mod awake;
mod render;
mod surface;

use std::collections::HashMap;
use std::num::NonZeroIsize;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use livekit::prelude::*;
use livekit::webrtc::audio_stream::native::{NativeAudioStream, NativeAudioStreamOptions};
use livekit::webrtc::peer_connection::TrackEvent;
use livekit::webrtc::prelude::{I420Buffer, MediaStreamTrack};
use livekit::webrtc::video_frame::VideoBuffer;
use livekit::webrtc::video_stream::native::NativeVideoStream;
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
};
use tauri::{Emitter, WebviewWindow};
use tokio::sync::{mpsc, Notify};

use super::direct::peer::{candidate_signal, received, send, PeerEvent};
use super::direct::receive::{answer, Incoming, PeerEvents};
use super::direct::signal::Signal;
use super::direct::WATCHING;
use super::{ViewStatus, ASK_LIGHT, LIGHT_TRACK, STREAM_SOURCE};
use crate::audio::engine::StreamOutlet;
use crate::voice::room::{play, AbortOnDrop, REMOTE_QUEUE_FRAMES};
use arrivals::Arrivals;
use awake::KeepDisplayOn;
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

/// What goes to the render thread: only the newest, so a late one is never drawn.
#[derive(Default)]
struct Mailbox {
    picture: Option<I420Buffer>,
    size: Option<(u32, u32)>,
    stop: bool,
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
}

impl Viewer {
    /// Starts watching `user_id` in `window`.
    ///
    /// # Errors
    /// If the picture has nowhere to go; as text for the UI.
    pub async fn start(
        room: Arc<Room>,
        stun: Option<String>,
        user_id: String,
        name: String,
        window: WebviewWindow,
        outlet: StreamOutlet,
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
        let (peer_events, peer_received) = mpsc::unbounded_channel();
        let follow_task = tauri::async_runtime::spawn(follow(
            Follow {
                room,
                identity: ParticipantIdentity::from(user_id.clone()),
                surface,
                shared: Arc::clone(&shared),
                status: Arc::clone(&status),
                window: window.clone(),
                frames: None,
                shown: false,
                arrivals: Arrivals::new(Instant::now()),
                outlet,
                sound: None,
                stun,
                direct: None,
                peer_events,
                relayed: None,
            },
            peer_received,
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
        })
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
        // A window can be squeezed to nothing; a surface cannot.
        self.config.width = size.0.max(1);
        self.config.height = size.1.max(1);
        self.surface.configure(self.painter.device(), &self.config);
    }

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

/// Draws whatever is newest until told to stop. A thread of its own: presenting waits for
/// the screen, and nothing else should wait with it.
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
        let (picture, size) = {
            let mut mailbox = shared
                .wake
                .wait_while(
                    shared
                        .mailbox
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner),
                    |m| !m.stop && m.picture.is_none() && m.size.is_none(),
                )
                .unwrap_or_else(PoisonError::into_inner);
            if mailbox.stop {
                return;
            }
            (mailbox.picture.take(), mailbox.size.take())
        };
        if let Some(size) = size {
            screen.resize(size);
        }
        if let Some(picture) = picture {
            screen.painter.upload(&picture);
        }
        screen.draw();
    }
}

struct Follow {
    room: Arc<Room>,
    identity: ParticipantIdentity,
    surface: VideoSurface,
    shared: Arc<Shared>,
    status: Arc<Mutex<ViewStatus>>,
    window: WebviewWindow,
    /// The pictures coming: on the direct connection, or the light layer through the room.
    frames: Option<NativeVideoStream>,
    /// The child window is showing.
    shown: bool,
    /// The pictures that came, for the panel and the log.
    arrivals: Arrivals,
    outlet: StreamOutlet,
    /// The sound playing, for as long as it stays in here.
    sound: Option<AbortOnDrop>,
    /// The camp's STUN (ADR-0081).
    stun: Option<String>,
    /// The streamer's connection to us.
    direct: Option<Incoming>,
    peer_events: PeerEvents,
    /// The session the streamer could not reach us in: the light layer comes through the room.
    relayed: Option<u64>,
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

    /// The light layer in the room: there while the stream is.
    fn light_publication(&self) -> Option<RemoteTrackPublication> {
        self.publication(is_light)
    }

    fn sound_publication(&self) -> Option<RemoteTrackPublication> {
        self.publication(|p| p.source() == TrackSource::ScreenshareAudio)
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

    /// The light layer through the room, for a viewer no direct connection reaches.
    fn take_relay(&mut self, session: u64) {
        self.relayed = Some(session);
        if let Some(publication) = self.light_publication() {
            publication.set_subscribed(true);
            if let Some(RemoteTrack::Video(track)) = publication.track() {
                self.frames = Some(NativeVideoStream::new(track.rtc_track()));
            }
        }
        let (room, whose) = (Arc::clone(&self.room), self.identity.to_string());
        // Not to wait for the room here: on a bad line that is when it is slow.
        tauri::async_runtime::spawn(async move { say_light(&room, whose).await });
        self.report(|s| s.reduced = true);
    }

    /// No more of the light layer through the room.
    fn leave_relay(&mut self) {
        if self.relayed.take().is_none() {
            return;
        }
        self.frames = None;
        if let Some(publication) = self.light_publication() {
            publication.set_subscribed(false);
        }
        let room = Arc::clone(&self.room);
        tauri::async_runtime::spawn(async move { say_light(&room, String::new()).await });
    }

    /// The stream is gone, for now: its window waits in case it comes back.
    fn ended(&mut self) {
        self.arrivals.pause();
        self.frames = None;
        self.direct = None;
        self.leave_relay();
        self.shown = false;
        self.surface.show(false);
        self.report(|s| {
            s.live = false;
            s.height = 0;
            s.fps = 0;
            s.reduced = false;
        });
    }

    /// A picture came: on screen.
    fn picture(&mut self, picture: I420Buffer) {
        let height = picture.height();
        self.arrivals.picture(Instant::now());
        self.shared.with(|m| m.picture = Some(picture));
        if !self.shown {
            self.surface.show(true);
            self.shown = true;
        }
        self.report(|s| {
            s.live = true;
            s.height = height;
        });
    }

    /// What the streamer says (ADR-0081).
    async fn signal(&mut self, signal: Signal) {
        let current = self.direct.as_ref().map(|d| d.session);
        match signal {
            Signal::Offer { session, sdp } => {
                // A new connection: whatever came before is over.
                self.direct = None;
                self.frames = None;
                self.leave_relay();
                match answer(
                    &self.room,
                    &self.identity,
                    session,
                    &sdp,
                    self.stun.as_deref(),
                    &self.peer_events,
                )
                .await
                {
                    Ok(incoming) => {
                        self.direct = Some(incoming);
                        self.report(|s| s.reduced = false);
                    }
                    Err(e) => eprintln!("[oc-direct] offer: {e}"),
                }
            }
            Signal::Ice {
                session,
                mid,
                line,
                candidate,
            } if current == Some(session) => {
                if let Some(direct) = &self.direct {
                    direct.peer.add_candidate(&mid, line, &candidate).await;
                }
            }
            Signal::Layer { session, light } if current == Some(session) => {
                self.report(|s| s.reduced = light);
            }
            Signal::Relay { session } if current == Some(session) || current.is_none() => {
                self.direct = None;
                self.frames = None;
                self.take_relay(session);
            }
            Signal::Bye { session }
                if current == Some(session) || self.relayed == Some(session) =>
            {
                self.ended();
            }
            _ => {}
        }
    }

    /// What our end of the streamer's connection says.
    async fn peer_event(&mut self, session: u64, event: PeerEvent) {
        if self.direct.as_ref().map(|d| d.session) != Some(session) {
            return;
        }
        match event {
            PeerEvent::Track(TrackEvent {
                track: MediaStreamTrack::Video(track),
                ..
            }) => self.frames = Some(NativeVideoStream::new(track)),
            PeerEvent::Candidate(candidate) => {
                send(
                    &self.room,
                    &self.identity,
                    &candidate_signal(session, &candidate),
                )
                .await;
            }
            // The streamer sees a failure too, and says what to do instead.
            PeerEvent::Track(_) | PeerEvent::State(_) => {}
        }
    }

    async fn event(&mut self, event: RoomEvent) {
        if let Some((from, signal)) = received(&event) {
            if from == self.identity {
                self.signal(signal).await;
            }
            return;
        }
        match event {
            RoomEvent::TrackPublished {
                publication,
                participant,
            } if self.is_sound(&participant, &publication) => publication.set_subscribed(true),
            RoomEvent::TrackPublished {
                publication,
                participant,
            } if self.is_streamers(&participant) && is_light(&publication) => {
                if let Some(session) = self.relayed {
                    // The stream came back while we were on the way round: ask again.
                    self.take_relay(session);
                }
            }
            RoomEvent::TrackSubscribed {
                track: RemoteTrack::Audio(track),
                publication,
                participant,
            } if self.is_sound(&participant, &publication) => self.play_sound(&track),
            RoomEvent::TrackSubscribed {
                track: RemoteTrack::Video(track),
                publication,
                participant,
            } if self.is_streamers(&participant)
                && is_light(&publication)
                && self.relayed.is_some() =>
            {
                self.frames = Some(NativeVideoStream::new(track.rtc_track()));
            }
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
            } if self.is_streamers(&participant) && is_light(&publication) => self.ended(),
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

async fn next_frame(
    frames: &mut Option<NativeVideoStream>,
) -> Option<livekit::webrtc::video_frame::BoxVideoFrame> {
    match frames {
        Some(frames) => frames.next().await,
        None => std::future::pending().await,
    }
}

/// Whether this publication is a stream's light layer, its sign in the room (ADR-0081).
fn is_light(publication: &RemoteTrackPublication) -> bool {
    publication.source() == STREAM_SOURCE && publication.name() == LIGHT_TRACK
}

/// Says in the room whose light layer we need; an empty value when we do not.
async fn say_light(room: &Room, whose: String) {
    let attributes = HashMap::from([(ASK_LIGHT.to_owned(), whose)]);
    if let Err(e) = room.local_participant().set_attributes(attributes).await {
        eprintln!("[ourcamp] stream layer: {e}");
    }
}

/// Says in the room whose stream we watch, an empty value when we stop. For the streamer it
/// is the wish to be connected (ADR-0081).
async fn say_watching(room: &Room, whose: String) {
    let attributes = HashMap::from([(WATCHING.to_owned(), whose)]);
    if let Err(e) = room.local_participant().set_attributes(attributes).await {
        eprintln!("[ourcamp] stream viewers: {e}");
    }
}

/// Keeps the connection and carries pictures for as long as the viewer lives.
async fn follow(
    mut this: Follow,
    mut peer_events: mpsc::UnboundedReceiver<(u64, PeerEvent)>,
    mut stopped: tokio::sync::oneshot::Receiver<()>,
    mixer_replaced: Arc<Notify>,
) {
    // Before looking at what is there: nothing can fall between the two.
    let mut events = this.room.subscribe();
    if let Some(publication) = this.sound_publication() {
        publication.set_subscribed(true);
        if let Some(RemoteTrack::Audio(track)) = publication.track() {
            this.play_sound(&track);
        }
    }
    // The streamer connects to whoever says this.
    say_watching(&this.room, this.identity.to_string()).await;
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
                this.report(|s| s.fps = fps);
                if let Some(line) = this.arrivals.report(now) {
                    eprintln!("{line}");
                }
            }
            frame = next_frame(&mut this.frames) => match frame {
                Some(frame) => this.picture(frame.buffer.to_i420()),
                None => this.frames = None,
            },
            Some((session, event)) = peer_events.recv() => this.peer_event(session, event).await,
            event = events.recv() => match event {
                Some(event) => this.event(event).await,
                None => break,
            },
        }
    }

    this.direct = None;
    let relayed = this.relayed.take().is_some();
    if let Some(publication) = this.light_publication() {
        publication.set_subscribed(false);
    }
    if let Some(publication) = this.sound_publication() {
        publication.set_subscribed(false);
    }
    this.sound_ended();
    if relayed {
        say_light(&this.room, String::new()).await;
    }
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
    use super::watchers;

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
