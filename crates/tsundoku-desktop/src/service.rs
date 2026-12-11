//! The app's long-lived state: async runtime, library and job queue.

use anyhow::{Context, Result};
use std::future::Future;
use std::sync::OnceLock;
use tsundoku_core::config::Config;
use tsundoku_core::progress::Reporter;
use tsundoku_core::queue::{JobQueue, QueueEvent, QueueSetup};
use tsundoku_store::{Library, SharedLibrary};
use tsundoku_sync::engine::SyncListener;

use crate::sync::DesktopSync;

/// Everything the QML backend works with.
pub struct Service {
    runtime: tokio::runtime::Runtime,
    library: SharedLibrary,
    queue: JobQueue,
    sync: DesktopSync,
}

static SERVICE: OnceLock<Result<Service, String>> = OnceLock::new();

/// Starts the service. `on_queue` hears about every queue change and `on_sync`
/// about sync. A failure is kept and reported by [`get`], so the UI can show it.
pub fn start(on_queue: Reporter<QueueEvent>, on_sync: SyncListener) {
    SERVICE.get_or_init(|| Service::start(on_queue, on_sync).map_err(|error| format!("{error:#}")));
}

/// The running service, or why it could not start.
pub fn get() -> Result<&'static Service, String> {
    match SERVICE.get() {
        Some(Ok(service)) => Ok(service),
        Some(Err(error)) => Err(error.clone()),
        None => Err("The app has not started yet".to_string()),
    }
}

impl Service {
    fn start(on_queue: Reporter<QueueEvent>, on_sync: SyncListener) -> Result<Self> {
        let config = Config::load().context("Failed to load the configuration")?;
        let library_path = config.library_path()?;
        let library = Library::open(&library_path)
            .with_context(|| format!("Failed to open the library at {}", library_path.display()))?;
        let library = SharedLibrary::new(library);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .context("Failed to start the async runtime")?;
        // The queue belongs to this device, so it lives beside the library.
        let queue_path = library_path.with_file_name("queue.json");
        let (queue, sync) = {
            let _runtime = runtime.enter();
            let queue =
                JobQueue::open(QueueSetup::new(Some(queue_path), library.clone(), on_queue))?;
            (queue, DesktopSync::start(library.clone(), on_sync))
        };
        Ok(Self {
            runtime,
            library,
            queue,
            sync,
        })
    }

    /// Runs `work` against the library on the calling thread. Reads take
    /// milliseconds; jobs hold the library only briefly per write.
    pub fn library<R>(&self, work: impl FnOnce(&mut Library) -> R) -> R {
        self.library.blocking(work)
    }

    /// The shared library, for async work.
    pub fn shared_library(&self) -> SharedLibrary {
        self.library.clone()
    }

    /// Sync.
    pub fn sync(&self) -> &DesktopSync {
        &self.sync
    }

    /// The job queue.
    pub fn queue(&self) -> &JobQueue {
        &self.queue
    }

    /// Runs a future on the app's runtime.
    pub fn spawn(&self, future: impl Future<Output = ()> + Send + 'static) {
        self.runtime.spawn(future);
    }
}
