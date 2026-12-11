//! QML-facing objects.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;

        include!("snapshot.h");
        unsafe fn saveWindowSnapshot(window: *mut QObject, path: &QString) -> bool;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(QString, version)]
        #[qproperty(QString, snapshot_path, cxx_name = "snapshotPath")]
        type Backend = super::BackendRust;
    }

    unsafe extern "RustQt" {
        /// Saves an image of `window` to `snapshotPath`.
        #[qinvokable]
        unsafe fn snapshot(self: &Backend, window: *mut QObject) -> bool;
    }
}

impl qobject::Backend {
    /// Saves an image of `window` to `snapshotPath`.
    ///
    /// # Safety
    /// `window` must be a live QObject pointer, as QML passes it.
    unsafe fn snapshot(&self, window: *mut qobject::QObject) -> bool {
        unsafe { qobject::saveWindowSnapshot(window, &self.snapshot_path) }
    }
}

use cxx_qt_lib::QString;

/// State behind the `Backend` QML singleton.
pub struct BackendRust {
    version: QString,
    /// Development aid: when `TSUNDOKU_SNAPSHOT` names a file, the window saves
    /// an image of itself there and quits.
    snapshot_path: QString,
}

impl Default for BackendRust {
    fn default() -> Self {
        Self {
            version: QString::from(env!("CARGO_PKG_VERSION")),
            snapshot_path: QString::from(std::env::var("TSUNDOKU_SNAPSHOT").unwrap_or_default()),
        }
    }
}
