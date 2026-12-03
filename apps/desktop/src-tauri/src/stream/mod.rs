//! Screen streams (M6, ADR-0049). On Windows, capture (a window or a screen directly through
//! Windows.Graphics.Capture, ADR-0060, 0097; the SDK where that fails), paced by the frames'
//! own times (ADR-0097) → H.264 through Media Foundation → the SDK's pre-encoded path into the
//! voice room, where the camp hands the pictures and the sound to every viewer, as the streamer
//! chose them (ADR-0114). Other systems come with step 6.

use serde::{Deserialize, Serialize};

#[cfg(windows)]
mod h264;
#[cfg(windows)]
mod mf;
#[cfg(windows)]
mod pace;
#[cfg(windows)]
mod pipeline;
#[cfg(windows)]
mod preview;
#[cfg(windows)]
mod rate;

#[cfg(windows)]
mod sound;
#[cfg(windows)]
mod view;
#[cfg(windows)]
mod wgc;

#[cfg(windows)]
pub use pipeline::{list_sources, ScreenStream};
#[cfg(windows)]
pub use sound::available as sound_available;
#[cfg(windows)]
pub use view::Viewer;

/// A member's attribute saying whose stream they watch (ADR-0053): everyone reads it to count
/// viewers, and the streamer hears who comes and goes (ADR-0099).
pub const WATCHING: &str = "oc.watching";

/// What can be streamed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceKind {
    Screen,
    Window,
}

/// A screen or a window to offer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamSource {
    pub kind: SourceKind,
    pub id: u64,
    /// A window's title; empty for a screen on most systems.
    pub title: String,
}

/// Quality the streamer chose (ADR-0049).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "read by the Windows pipeline; others come with step 6"
    )
)]
#[serde(rename_all = "camelCase")]
pub struct StreamQuality {
    /// 720, 1080 or 1440: the height the picture is brought down to.
    pub height: u32,
    /// 30 or 60.
    pub fps: u32,
    /// The camp's ceilings of bitrate (ADR-0122): not from the window, the app puts in those of
    /// the camp it streams to; the defaults until then.
    #[serde(skip, default = "default_ceilings")]
    pub ceilings: oc_proto::Ceilings,
}

const fn default_ceilings() -> oc_proto::Ceilings {
    oc_proto::Ceilings::DEFAULT
}

/// The most bits per second for a quality: the camp's ceiling (ADR-0122), by default what game
/// streaming with a low-latency hardware encoder takes (ADR-0119). Less goes out when `WebRTC`
/// finds less room on the link.
#[must_use]
pub const fn bitrate(quality: StreamQuality) -> u32 {
    quality.ceilings.bits(quality.height, quality.fps)
}

/// A ceiling to try by eye instead of the table: `OC_STREAM_BITRATE=20` (Мбит/с), debug builds
/// only (ADR-0080). Read once.
#[cfg(windows)]
pub(crate) fn bitrate_override() -> Option<u32> {
    #[cfg(debug_assertions)]
    {
        static OVERRIDE: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
        *OVERRIDE.get_or_init(|| {
            let mbit = std::env::var("OC_STREAM_BITRATE").ok()?;
            let value = parse_mbit(&mbit);
            match value {
                Some(bits) => eprintln!("[oc-stream] ceiling from OC_STREAM_BITRATE: {bits} bit/s"),
                None => eprintln!("[oc-stream] OC_STREAM_BITRATE={mbit} is not Мбит/с, ignored"),
            }
            value
        })
    }
    #[cfg(not(debug_assertions))]
    None
}

/// "20" or "12.5" Мбит/с → bits per second; between 0.3 and 100.
#[cfg(windows)]
fn parse_mbit(text: &str) -> Option<u32> {
    let mbit: f64 = text.trim().replace(',', ".").parse().ok()?;
    (0.3..=100.0)
        .contains(&mbit)
        .then(|| (mbit * 1_000_000.0).round() as u32)
}

/// The stream's picture in the room, by name: a camera track that carries the pictures as the
/// streamer chose them, and the stream's sign by which the camp and everyone in the channel tell
/// a stream (ADR-0114). The name stays from when it carried a lighter picture (ADR-0065): apps
/// of every version look for it.
pub(crate) const STREAM_TRACK: &str = "screen-light";
#[cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "for the tests of the room; streams come with step 6"
    )
)]
pub(crate) const STREAM_SOURCE: livekit::track::TrackSource = livekit::track::TrackSource::Camera;

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn a_ceiling_to_try_is_read_in_megabits() {
        use super::parse_mbit;
        assert_eq!(parse_mbit("20"), Some(20_000_000));
        assert_eq!(parse_mbit(" 12,5 "), Some(12_500_000));
        assert_eq!(parse_mbit("0.1"), None, "below anything watchable");
        assert_eq!(parse_mbit("500"), None, "more than any line");
        assert_eq!(parse_mbit("fast"), None);
    }
}

/// A quality to offer, with what it costs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QualityOption {
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
}

/// What the window "Начать стрим" offers, under the camp's `ceilings` (ADR-0122).
#[must_use]
pub fn quality_options(ceilings: oc_proto::Ceilings) -> Vec<QualityOption> {
    [720, 1080, 1440]
        .into_iter()
        .flat_map(|height| {
            [30, 60].map(|fps| QualityOption {
                height,
                fps,
                bitrate: bitrate(StreamQuality {
                    height,
                    fps,
                    ceilings,
                }),
            })
        })
        .collect()
}

/// How your own stream is going, for the button in the main window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnStream {
    pub live: bool,
    /// What you should know and did not ask: why it stopped, or that it goes without sound.
    pub note: Option<String>,
}

#[cfg(not(windows))]
pub use other::{list_sources, sound_available, ScreenStream, Viewer};

/// What your stream sends, counted as it goes, for the overlay (ADR-0101): the new pictures
/// sent (a repeat or the same picture again is not one, ADR-0115) and the height of the last
/// one. Read once a second; atomics, as the stream's thread writes. And how the stream went
/// over its last seconds, for the camp's log.
#[derive(Debug, Default)]
pub struct Sending {
    frames: std::sync::atomic::AtomicU32,
    height: std::sync::atomic::AtomicU32,
    report: std::sync::Mutex<Option<oc_proto::StreamStats>>,
}

impl Sending {
    /// How the stream went over the last seconds; replaces one not taken yet.
    #[cfg(windows)]
    pub fn put_report(&self, stats: oc_proto::StreamStats) {
        *self
            .report
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(stats);
    }

    /// The newest report not taken yet, for the camp (ADR-0115).
    pub fn take_report(&self) -> Option<oc_proto::StreamStats> {
        self.report
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    /// One more new picture went out, this high. Only the Windows pipeline sends pictures
    /// (ADR-0056).
    #[cfg(windows)]
    pub fn sent(&self, height: u32) {
        use std::sync::atomic::Ordering::Relaxed;
        self.frames.fetch_add(1, Relaxed);
        self.height.store(height, Relaxed);
    }

    /// Pictures sent so far (wraps; take differences with `wrapping_sub`), and the last one's height.
    #[must_use]
    pub fn now(&self) -> (u32, u32) {
        use std::sync::atomic::Ordering::Relaxed;
        (self.frames.load(Relaxed), self.height.load(Relaxed))
    }
}

/// What the panel of the viewer's window shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewStatus {
    /// Pictures are arriving.
    pub live: bool,
    /// Height of the picture.
    pub height: u32,
    /// Pictures in the last second.
    pub fps: u32,
    /// What the picture brought in the last second, kbit/s; 0 for your own stream, which
    /// comes from the pipeline and not over the network (ADR-0120).
    pub kbps: u32,
    /// Who is watching: you first, then the others by id (ADR-0100). Their avatars are
    /// the panel's group, their number its "N смотрят".
    pub watchers: Vec<String>,
    /// The stream comes with sound.
    pub sound: bool,
}

/// Until step 6 of M6: everything but Windows says so and streams nothing.
#[cfg(not(windows))]
mod other {
    use std::future::Future;
    use std::sync::Arc;

    use livekit::Room;
    use tauri::WebviewWindow;
    use tokio::sync::oneshot;

    use super::{SourceKind, StreamQuality, StreamSource, ViewStatus};
    use crate::audio::engine::StreamOutlet;

    fn later() -> String {
        oc_i18n::tr!(
            "Стримы на этой системе появятся позже (M6, шаг 6)",
            "Streams on this system arrive later (M6, step 6)"
        )
        .to_owned()
    }

    /// Your own stream's pictures (ADR-0112); there are none here.
    pub struct Preview;

    pub struct ScreenStream;

    #[must_use]
    pub fn list_sources() -> Vec<StreamSource> {
        Vec::new()
    }

    #[must_use]
    pub fn sound_available() -> bool {
        false
    }

    // Awaited like the `async fn`s on Windows; here there is nothing to wait for.
    impl ScreenStream {
        pub fn start(
            _room: Arc<Room>,
            _kind: SourceKind,
            _id: u64,
            _quality: StreamQuality,
            _sound: bool,
        ) -> impl Future<Output = Result<Self, String>> {
            std::future::ready(Err(later()))
        }

        pub fn ended(&mut self) -> oneshot::Receiver<()> {
            let Self = self;
            oneshot::channel().1
        }

        pub fn sound_problem(&self) -> Option<String> {
            let Self = self;
            None
        }

        pub fn sending(&self) -> Arc<super::Sending> {
            let Self = self;
            Arc::default()
        }

        pub fn preview(&self) -> Arc<Preview> {
            let Self = self;
            Arc::new(Preview)
        }

        #[allow(clippy::unused_async, reason = "the same signature as on Windows")]
        pub async fn stop(self) {}
    }

    pub struct Viewer;

    // No viewer is ever made here: `start` says so, and the rest is what Windows has.
    impl Viewer {
        pub fn start(
            _room: Arc<Room>,
            _user_id: String,
            _name: String,
            _window: WebviewWindow,
            _outlet: StreamOutlet,
            _own: Option<Arc<Preview>>,
        ) -> impl Future<Output = Result<Self, String>> {
            std::future::ready(Err(later()))
        }

        pub fn user_id(&self) -> &'static str {
            let Self = self;
            ""
        }

        pub fn name(&self) -> &'static str {
            let Self = self;
            ""
        }

        pub fn status(&self) -> ViewStatus {
            let Self = self;
            ViewStatus::default()
        }

        pub fn raise(&self) {
            let Self = self;
        }

        pub fn is_own(&self) -> bool {
            let Self = self;
            false
        }

        pub fn own_stream(&self, _preview: Arc<Preview>) {
            let Self = self;
        }

        pub fn announce(&self) {
            let Self = self;
        }

        pub fn mixer_replaced(&self) {
            let Self = self;
        }

        pub fn place(&self, _x: i32, _y: i32, _width: u32, _height: u32) {
            let Self = self;
        }

        pub fn take_report(&self) -> Option<oc_proto::WatchStats> {
            let Self = self;
            None
        }

        #[allow(clippy::unused_async, reason = "the same signature as on Windows")]
        pub async fn close(self) {
            let Self = self;
        }
    }
}
