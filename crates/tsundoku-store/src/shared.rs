//! Sharing one library between async tasks.

use crate::library::Library;
use std::sync::{Arc, Mutex, PoisonError};

/// A library shared between tasks. SQLite calls run on tokio's blocking
/// thread pool, so they never stall the async runtime.
#[derive(Debug, Clone)]
pub struct SharedLibrary(Arc<Mutex<Library>>);

impl SharedLibrary {
    /// Wraps a library for sharing.
    pub fn new(library: Library) -> Self {
        Self(Arc::new(Mutex::new(library)))
    }

    /// Runs `work` with exclusive access to the library, off the async runtime.
    ///
    /// # Panics
    /// Re-raises any panic from `work`.
    pub async fn call<R, F>(&self, work: F) -> R
    where
        F: FnOnce(&mut Library) -> R + Send + 'static,
        R: Send + 'static,
    {
        let library = Arc::clone(&self.0);
        let result = tokio::task::spawn_blocking(move || {
            let mut library = library.lock().unwrap_or_else(PoisonError::into_inner);
            work(&mut library)
        })
        .await;
        match result {
            Ok(value) => value,
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
    }

    /// Runs `work` with exclusive access, blocking the current thread.
    /// For synchronous callers only; async code should use [`SharedLibrary::call`].
    pub fn blocking<R>(&self, work: impl FnOnce(&mut Library) -> R) -> R {
        let mut library = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        work(&mut library)
    }
}
