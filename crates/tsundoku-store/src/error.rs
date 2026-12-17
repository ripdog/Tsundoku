//! Store errors.

use thiserror::Error;

/// Errors from the library store.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum StoreError {
    /// SQLite failure.
    #[error("Library database error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    /// An op or stored value could not be (de)serialised.
    #[error("Library data is malformed: {0}")]
    Json(#[from] serde_json::Error),

    /// Creating the library's directory failed.
    #[error("Failed to create library directory: {0}")]
    Io(#[from] std::io::Error),

    /// There is no library at this path.
    #[error("There is no library at {}", .0.display())]
    NotFound(std::path::PathBuf),

    /// A blob an op refers to is not in the store.
    #[error("Library is missing blob {0}")]
    MissingBlob(String),

    /// The database was written by a newer version of Tsundoku.
    #[error("Library schema version {found} is newer than supported version {supported}")]
    TooNew {
        /// Version found in the database.
        found: u32,
        /// Newest version this build understands.
        supported: u32,
    },

    /// Stored data violates an invariant.
    #[error("Library data is invalid: {0}")]
    Invalid(String),
}
