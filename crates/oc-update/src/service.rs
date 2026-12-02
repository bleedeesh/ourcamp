//! What an app runs: a look at the releases now and then, and the install when asked. The app
//! only shows [`Status`] and passes a click on: it never updates by itself (ADR-0082).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;

use super::{install, App, Update, UpdateError, Updater, Version};

/// The first look waits for the app to settle: a start is busy enough.
const FIRST_LOOK: Duration = Duration::from_secs(30);
/// And then again: a client may stay open for days in the tray.
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// What the window shows.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// A newer version, signed, ready to download.
    pub available: Option<Offer>,
    /// Downloaded so far, 0 to 1, while it downloads.
    pub progress: Option<f64>,
    /// The installer is starting: the app is about to close.
    pub installing: bool,
    /// Why the last try to install failed; a look that fails is not shown.
    pub error: Option<String>,
}

/// A version on offer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    /// `0.2.0`.
    pub version: String,
    /// What is new, as the release says; may be empty.
    pub notes: String,
    /// Bytes to download.
    pub size: u64,
}

type Listener = Box<dyn Fn(&Status) + Send + Sync>;

/// One per app.
pub struct Service {
    updater: Updater,
    app: App,
    current: Version,
    /// Where installers are downloaded; emptied before each.
    dir: PathBuf,
    state: Mutex<(Status, Option<Update>)>,
    listener: Listener,
}

impl Service {
    /// `None` when there is nothing to update from: no key built in, or a version that is not
    /// `major.minor.patch`.
    #[must_use]
    pub fn new(
        updater: Option<Updater>,
        app: App,
        current: &str,
        dir: PathBuf,
        listener: impl Fn(&Status) + Send + Sync + 'static,
    ) -> Option<Arc<Self>> {
        Some(Arc::new(Self {
            updater: updater?,
            app,
            current: Version::parse(current)?,
            dir,
            state: Mutex::default(),
            listener: Box::new(listener),
        }))
    }

    /// What to show now.
    ///
    /// # Panics
    /// If the lock was poisoned by a panic elsewhere.
    #[must_use]
    pub fn status(&self) -> Status {
        self.state.lock().unwrap().0.clone()
    }

    fn change(&self, change: impl FnOnce(&mut Status)) {
        let status = {
            let mut state = self.state.lock().unwrap();
            change(&mut state.0);
            state.0.clone()
        };
        (self.listener)(&status);
    }

    /// Looks at the releases now and then, for as long as the app runs.
    pub async fn watch(self: Arc<Self>) {
        tokio::time::sleep(FIRST_LOOK).await;
        loop {
            self.look().await;
            tokio::time::sleep(EVERY).await;
        }
    }

    /// One look. A failure only goes to the log: no network is no news.
    ///
    /// # Panics
    /// If the lock was poisoned by a panic elsewhere.
    pub async fn look(&self) {
        let found = match self.updater.check(self.app, self.current).await {
            Ok(found) => found,
            Err(e) => {
                eprintln!("[oc-update] check: {e}");
                return;
            }
        };
        let Some(update) = found else { return };
        let offer = Offer {
            version: update.version().to_string(),
            notes: update.notes().to_owned(),
            size: update.size(),
        };
        let unchanged = self.state.lock().unwrap().0.available.as_ref() == Some(&offer);
        if unchanged {
            return;
        }
        eprintln!("[oc-update] {} is available", offer.version);
        self.state.lock().unwrap().1 = Some(update);
        self.change(|s| {
            s.available = Some(offer);
            s.error = None;
        });
    }

    /// Downloads, checks and starts the installer of the version on offer. On success the
    /// caller exits the app at once: the installer replaces it and starts it again.
    ///
    /// # Errors
    /// For the window, as text; also kept in [`Status::error`].
    ///
    /// # Panics
    /// If the lock was poisoned by a panic elsewhere.
    pub async fn install(&self) -> Result<(), String> {
        // Checked and taken under one lock: a second click must not start a second download
        // into the same file.
        let update = {
            let mut state = self.state.lock().unwrap();
            if state.0.progress.is_some() || state.0.installing {
                return Err(oc_i18n::tr!(
                    "Обновление уже скачивается",
                    "The update is already downloading"
                )
                .into());
            }
            let update = state
                .1
                .clone()
                .ok_or(oc_i18n::tr!("Обновлений нет", "No updates"))?;
            state.0.progress = Some(0.0);
            update
        };
        self.change(|s| s.error = None);
        let result = self.download_and_run(&update).await;
        self.change(|s| {
            s.progress = None;
            s.installing = result.is_ok();
            s.error = result.as_ref().err().cloned();
        });
        result
    }

    async fn download_and_run(&self, update: &Update) -> Result<(), String> {
        // Leftovers of an earlier try, or of an update done.
        let _ = tokio::fs::remove_dir_all(&self.dir).await;
        let mut shown = 0.0;
        let path = self
            .updater
            .download(update, &self.dir, |done, all| {
                #[allow(clippy::cast_precision_loss, reason = "a share for a progress bar")]
                let share = done as f64 / all.max(1) as f64;
                // A percent at a time: a window needs no more.
                if share - shown >= 0.01 || done == all {
                    shown = share;
                    self.change(|s| s.progress = Some(share));
                }
            })
            .await
            .map_err(|e: UpdateError| e.to_string())?;
        install(&path).map_err(|e| {
            oc_i18n::trf!(
                "Не удалось запустить установщик: {e}",
                "Couldn’t start the installer: {e}"
            )
        })
    }
}
