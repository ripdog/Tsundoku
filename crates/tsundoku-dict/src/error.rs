//! What can go wrong with a dictionary.

/// An error from opening, reading, downloading or building a dictionary.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DictError {
    /// The dictionary file could not be read or written.
    #[error("dictionary database error: {0}")]
    Database(#[from] rusqlite::Error),
    /// A file could not be read or written.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// The data could not be downloaded.
    #[error("could not download the dictionary: {0}")]
    Download(#[from] reqwest::Error),
    /// The downloaded data was not what it should be.
    #[error("the dictionary data could not be read: {0}")]
    BadData(String),
    /// The file was made by another version of this program.
    #[error("the dictionary is from another version and must be downloaded again")]
    OtherVersion,
}
