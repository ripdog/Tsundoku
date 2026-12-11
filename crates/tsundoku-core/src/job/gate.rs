//! Pause and cancellation checkpoints.

use super::{JobControl, JobError};
use std::future::Future;
use tokio::sync::watch;

/// Observes the requested run state of a job.
#[derive(Debug, Clone)]
pub(crate) struct Gate {
    control: watch::Receiver<JobControl>,
}

impl Gate {
    pub(crate) fn new(control: watch::Receiver<JobControl>) -> Self {
        Self { control }
    }

    /// Returns once the job may start new work: immediately when running,
    /// after resume when paused. Fails when cancelled, or when paused with no
    /// handle left to resume it.
    pub(crate) async fn checkpoint(&self) -> Result<(), JobError> {
        let mut control = self.control.clone();
        loop {
            match *control.borrow_and_update() {
                JobControl::Run => return Ok(()),
                JobControl::Cancel => return Err(JobError::Cancelled),
                JobControl::Pause => {}
            }
            if control.changed().await.is_err() {
                return Err(JobError::Cancelled);
            }
        }
    }

    /// Completes when the job is cancelled. Never completes if the handle is
    /// dropped while running, since the job can then no longer be cancelled.
    pub(crate) async fn cancelled(&self) {
        let mut control = self.control.clone();
        loop {
            if *control.borrow_and_update() == JobControl::Cancel {
                return;
            }
            if control.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }

    /// Runs `work`, abandoning it if the job is cancelled first.
    pub(crate) async fn cancellable<T>(
        &self,
        work: impl Future<Output = T>,
    ) -> Result<T, JobError> {
        tokio::select! {
            biased;
            () = self.cancelled() => Err(JobError::Cancelled),
            result = work => Ok(result),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn checkpoint_waits_while_paused_and_fails_on_cancel() {
        let (tx, rx) = watch::channel(JobControl::Pause);
        let gate = Gate::new(rx);
        let waiting = tokio::spawn({
            let gate = gate.clone();
            async move { gate.checkpoint().await }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!waiting.is_finished());

        tx.send(JobControl::Run).unwrap();
        assert!(waiting.await.unwrap().is_ok());

        tx.send(JobControl::Cancel).unwrap();
        assert!(matches!(gate.checkpoint().await, Err(JobError::Cancelled)));
    }

    #[tokio::test]
    async fn dropped_handle_cancels_paused_job_but_not_running_job() {
        let (tx, rx) = watch::channel(JobControl::Pause);
        let gate = Gate::new(rx);
        drop(tx);
        assert!(matches!(gate.checkpoint().await, Err(JobError::Cancelled)));

        let (tx, rx) = watch::channel(JobControl::Run);
        let gate = Gate::new(rx);
        drop(tx);
        let result = gate.cancellable(async { 7 }).await;
        assert_eq!(result.ok(), Some(7));
    }

    #[tokio::test]
    async fn cancellable_abandons_work_on_cancel() {
        let (tx, rx) = watch::channel(JobControl::Run);
        let gate = Gate::new(rx);
        let work = tokio::spawn({
            let gate = gate.clone();
            async move { gate.cancellable(std::future::pending::<()>()).await }
        });
        tx.send(JobControl::Cancel).unwrap();
        assert!(matches!(work.await.unwrap(), Err(JobError::Cancelled)));
    }
}
