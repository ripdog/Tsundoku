//! The app's single [`App`], started before QML loads.

use std::sync::OnceLock;
use tsundoku_app::{App, AppSetup};
use tsundoku_core::progress::Reporter;
use tsundoku_core::queue::QueueEvent;
use tsundoku_sync::engine::SyncListener;

static APP: OnceLock<Result<App, String>> = OnceLock::new();

/// Starts the app. `on_queue` hears about every queue change, `on_sync`
/// about sync and `on_dictionary` about the dictionary. A failure is kept and reported by [`get`], so the UI can show it.
pub fn start(on_queue: Reporter<QueueEvent>, on_sync: SyncListener, on_dictionary: Reporter<()>) {
    APP.get_or_init(|| {
        AppSetup::desktop(on_queue, on_sync, on_dictionary)
            .and_then(App::start)
            .map_err(|error| format!("{error:#}"))
    });
}

/// The running app, or why it could not start.
pub fn get() -> Result<&'static App, String> {
    match APP.get() {
        Some(Ok(app)) => Ok(app),
        Some(Err(error)) => Err(error.clone()),
        None => Err("The app has not started yet".to_string()),
    }
}
