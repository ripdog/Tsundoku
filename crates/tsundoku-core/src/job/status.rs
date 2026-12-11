//! A display summary of a running job, folded from its events.

use super::events::{JobEvent, JobPhase};
use crate::name_scout::{NameScoutEvent, NameScoutStatus};
use crate::translator::{TranslationEvent, TranslationStage};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Notices kept per job; older ones are dropped.
const MAX_NOTICES: usize = 50;

/// What a job is doing, for a progress display.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct JobStatus {
    /// Current stage.
    pub phase: Option<JobPhase>,
    /// The novel's original title, once known.
    pub novel_title: Option<String>,
    /// The latest step, as a sentence.
    pub activity: String,
    /// Chapters finished in the current stage.
    pub done: u32,
    /// Chapters to process in the current stage.
    pub total: u32,
    /// What each busy worker is doing, by worker slot.
    pub workers: BTreeMap<usize, String>,
    /// Warnings and errors, oldest first.
    pub notices: Vec<StatusNotice>,
    /// The name review file to edit, while the job waits for a review.
    pub review_file: Option<PathBuf>,
    /// Why the last submitted review was rejected.
    pub review_error: Option<String>,
}

/// A warning or error reported during a job.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatusNotice {
    /// True for errors, false for warnings.
    pub error: bool,
    /// The message.
    pub message: String,
}

impl JobStatus {
    /// Updates the summary with one event.
    pub fn apply(&mut self, event: &JobEvent) {
        match event {
            JobEvent::PhaseStarted(phase) => {
                self.phase = Some(*phase);
                self.workers.clear();
                self.activity = match phase {
                    JobPhase::Preparing => "Fetching novel information",
                    JobPhase::Downloading => "Downloading chapters",
                    JobPhase::Scouting => "Looking for character names",
                    JobPhase::AwaitingNameReview => "Waiting for name review",
                    JobPhase::Translating => "Translating",
                }
                .to_string();
                if *phase != JobPhase::Downloading {
                    self.done = 0;
                    self.total = 0;
                }
            }
            JobEvent::NovelFound { title, .. } => {
                self.novel_title = Some(title.clone());
            }
            JobEvent::ChapterListFetched { chapters: None } => {
                self.done = 0;
                self.total = 1;
            }
            JobEvent::RangeSelected { start, end, .. } => {
                self.done = 0;
                self.total = end - start + 1;
            }
            JobEvent::TranslatingFolderTitle => {
                self.activity = "Translating the novel title".to_string();
            }
            JobEvent::ChaptersAlreadyDownloaded { chapters } => {
                self.done += chapters.len() as u32;
            }
            JobEvent::ChapterDownloading { number, .. } => {
                self.activity = format!("Downloading chapter {number}");
            }
            JobEvent::ChapterDownloaded { .. } => self.done += 1,
            JobEvent::NoChapters => self.activity = "No chapters to process".to_string(),
            JobEvent::ScoutStarted { chapters, .. } => {
                self.done = 0;
                self.total = *chapters as u32;
            }
            JobEvent::Scout(NameScoutEvent::Progress(progress)) => {
                if progress.chapter == 0 {
                    self.workers.remove(&progress.worker);
                } else {
                    let stage = match progress.status {
                        NameScoutStatus::Scouting => "reading",
                        NameScoutStatus::Waiting => "waiting for the model",
                        NameScoutStatus::Retrying => "retrying",
                        NameScoutStatus::Parsing => "reading the answer",
                    };
                    self.workers.insert(
                        progress.worker,
                        format!(
                            "Chapter {}: part {} of {}, {stage}",
                            progress.chapter, progress.chunk, progress.total_chunks
                        ),
                    );
                }
            }
            JobEvent::Scout(NameScoutEvent::Notice(notice)) => {
                self.notice(
                    notice.error,
                    format!("Chapter {}: {}", notice.chapter, notice.message),
                );
            }
            JobEvent::ChapterScouted { .. } => self.done += 1,
            JobEvent::NameReviewRequested { names_file } => {
                self.review_file = Some(names_file.clone());
                self.review_error = None;
            }
            JobEvent::NameReviewRejected { error } => {
                self.review_error = Some(error.clone());
            }
            JobEvent::NameReviewAccepted => {
                self.review_file = None;
                self.review_error = None;
            }
            JobEvent::TranslationStarted { chapters, .. } => {
                self.done = 0;
                self.total = *chapters as u32;
                if *chapters == 0 {
                    self.activity = "Everything is already translated".to_string();
                }
            }
            JobEvent::ChapterTranslating { number, .. } => {
                self.activity = format!("Translating chapter {number}");
            }
            JobEvent::Translation(TranslationEvent::Progress(progress)) => {
                if progress.stage == TranslationStage::Idle {
                    self.workers.remove(&progress.worker);
                } else {
                    let line = match progress.stage {
                        TranslationStage::Title => format!("Chapter {}: title", progress.chapter),
                        _ => format!(
                            "Chapter {}: part {} of {}, {} characters",
                            progress.chapter, progress.chunk, progress.total_chunks, progress.chars
                        ),
                    };
                    self.workers.insert(progress.worker, line);
                }
            }
            JobEvent::Translation(TranslationEvent::Notice(notice)) => {
                self.notice(
                    notice.error,
                    format!("Chapter {}: {}", notice.chapter, notice.message),
                );
            }
            JobEvent::ChapterTranslated { .. } => self.done += 1,
            _ => {}
        }
    }

    fn notice(&mut self, error: bool, message: String) {
        if self.notices.len() == MAX_NOTICES {
            self.notices.remove(0);
        }
        self.notices.push(StatusNotice { error, message });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translator::{TranslationNotice, TranslationProgress};

    #[test]
    fn counts_progress_per_phase_and_tracks_workers() {
        let mut status = JobStatus::default();
        for event in [
            JobEvent::PhaseStarted(JobPhase::Preparing),
            JobEvent::RangeSelected {
                start: 3,
                end: 6,
                total: 10,
            },
            JobEvent::PhaseStarted(JobPhase::Downloading),
            JobEvent::ChaptersAlreadyDownloaded {
                chapters: vec![3, 4],
            },
            JobEvent::ChapterDownloaded {
                number: 5,
                chars: 10,
            },
        ] {
            status.apply(&event);
        }
        assert_eq!((status.done, status.total), (3, 4));

        status.apply(&JobEvent::PhaseStarted(JobPhase::Translating));
        status.apply(&JobEvent::TranslationStarted {
            chapters: 2,
            workers: 1,
        });
        let mut progress = TranslationProgress::idle(1);
        progress.chapter = 5;
        progress.stage = TranslationStage::Content;
        progress.chunk = 2;
        progress.total_chunks = 3;
        status.apply(&JobEvent::Translation(TranslationEvent::Progress(progress)));
        assert_eq!(status.workers[&1], "Chapter 5: part 2 of 3, 0 characters");
        status.apply(&JobEvent::Translation(TranslationEvent::Progress(
            TranslationProgress::idle(1),
        )));
        assert!(status.workers.is_empty());

        status.apply(&JobEvent::Translation(TranslationEvent::Notice(
            TranslationNotice {
                chapter: 5,
                chunk: 1,
                message: "slow".into(),
                error: false,
            },
        )));
        status.apply(&JobEvent::ChapterTranslated {
            number: 5,
            file: None,
        });
        assert_eq!((status.done, status.total), (1, 2));
        assert_eq!(status.notices[0].message, "Chapter 5: slow");
        assert_eq!(status.phase, Some(JobPhase::Translating));
    }
}
