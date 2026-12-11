//! Tsundoku desktop app: library, reader and job manager.

mod bridge;
mod service;
mod sync;
mod views;

use cxx_qt_lib::{QQmlApplicationEngine, QString, QUrl};
use cxx_qt_lib_extras::QApplication;
use tsundoku_core::progress::Reporter;

fn main() {
    let mut app = QApplication::new();
    if let Some(mut app) = app.as_mut() {
        // Names QSettings (reader preferences) and window titles.
        app.as_mut()
            .set_organization_name(&QString::from("Tsundoku"));
        app.as_mut()
            .set_application_name(&QString::from("Tsundoku"));
    }

    // A failure here is shown by the UI rather than ending the app.
    service::start(
        Reporter::new(bridge::notify_queue),
        std::sync::Arc::new(bridge::notify_sync),
    );

    let mut engine = QQmlApplicationEngine::new();
    if let Some(engine) = engine.as_mut() {
        engine.load(&QUrl::from("qrc:/qt/qml/nz/tsundoku/app/qml/Main.qml"));
    }
    if let Some(app) = app.as_mut() {
        app.exec();
    }
}
