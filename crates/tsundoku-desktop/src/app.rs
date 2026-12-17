//! The process-wide [`App`]. It starts before QML loads if the library is where it
//! belongs; otherwise the window asks what to do and starts it from there.

use crate::bridge;
use std::sync::{Arc, OnceLock};
use tsundoku_app::{App, AppSetup};
use tsundoku_core::library_file::{LibraryError, MissingLibrary, Opening};
use tsundoku_core::progress::Reporter;

static APP: OnceLock<App> = OnceLock::new();
/// How the first attempt went, for the window to show.
static FIRST: OnceLock<Started> = OnceLock::new();

/// How an attempt to start went.
#[derive(Debug, Clone)]
pub enum Started {
    /// The app is running.
    Running,
    /// There is no library where it belongs.
    Missing(MissingLibrary),
    /// Something else went wrong.
    Failed(String),
}

/// Starts the app, opening the library as `opening` says. Does nothing once running.
pub fn start(opening: Opening) -> Started {
    if APP.get().is_some() {
        return Started::Running;
    }
    let started = AppSetup::desktop(
        Reporter::new(bridge::notify_queue),
        Arc::new(bridge::notify_sync),
        Reporter::new(bridge::notify_dictionary),
    )
    .and_then(|setup| App::start(setup, opening));
    match started {
        Ok(app) => {
            let _ = APP.set(app);
            Started::Running
        }
        Err(error) => match error.downcast_ref::<LibraryError>() {
            Some(LibraryError::Missing(missing)) => Started::Missing(missing.clone()),
            _ => Started::Failed(format!("{error:#}")),
        },
    }
}

/// The first attempt, made before the window opens.
pub fn start_first() {
    FIRST.get_or_init(|| start(Opening::Existing));
}

/// How the first attempt went.
pub fn first() -> Started {
    FIRST
        .get()
        .cloned()
        .unwrap_or_else(|| Started::Failed("The app has not started yet".to_string()))
}

/// The running app, or why there is none.
pub fn get() -> Result<&'static App, String> {
    APP.get().ok_or_else(|| match first() {
        Started::Failed(error) => error,
        _ => "No library is open".to_string(),
    })
}
