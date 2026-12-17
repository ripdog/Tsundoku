//! Tsundoku desktop app: library, reader and job manager.

mod app;
mod bridge;

use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QString, QUrl};
use cxx_qt_lib_extras::QApplication;

fn main() {
    let mut app = QApplication::new();
    if let Some(mut app) = app.as_mut() {
        // Names QSettings (reader preferences) and window titles.
        app.as_mut()
            .set_organization_name(&QString::from("Tsundoku"));
        app.as_mut()
            .set_application_name(&QString::from("Tsundoku"));
    }
    // Matches the installed .desktop file, so the desktop shows its name and icon.
    QGuiApplication::set_desktop_file_name(&QString::from("nz.tsundoku.Tsundoku"));

    // A failure, or a library that isn't there, is shown by the UI rather than ending the app.
    app::start_first();

    let mut engine = QQmlApplicationEngine::new();
    if let Some(engine) = engine.as_mut() {
        engine.load(&QUrl::from("qrc:/qt/qml/nz/tsundoku/app/qml/Main.qml"));
    }
    if let Some(app) = app.as_mut() {
        app.exec();
    }
}
