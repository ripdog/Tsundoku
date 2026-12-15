//! A display summary of a running job, folded from its events.

use super::events::{JobEvent, JobPhase};
use crate::name_scout::{NameScoutEvent, NameScoutStatus};
use crate::translator::{TranslationEvent, TranslationStage};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Notices kept per job; older ones are dropped.
const MAX_NOTICES: usize = 50;

/// What a worker is doing to its chapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerStage {
    /// Looking for character names.
    Scouting,
    /// Translating.
    Translating,
}

impl WorkerStage {
    /// The stage, for people.
    pub fn label(self) -> &'static str {
        match self {
            Self::Scouting => "Name Scouting",
            Self::Translating => "Translating",
        }
    }
}

/// What a busy worker is doing.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorkerStatus {
    /// The chapter it is on.
    pub chapter: u32,
    /// What it is doing to it.
    pub stage: WorkerStage,
    /// How far it has got: "part 2 of 3: model is responding, …".
    pub detail: String,
}

/// What a job is doing, for a progress display.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct JobStatus {
    /// Current stage.
    pub phase: Option<JobPhase>,
    /// The novel's original title, once known.
    pub novel_title: Option<String>,
    /// The novel's address, as the library keeps it, once known.
    pub novel_url: Option<String>,
    /// The novel's English title, once known.
    pub novel_translated_title: Option<String>,
    /// The latest step, as a sentence.
    pub activity: String,
    /// Chapters finished in the current stage.
    pub done: u32,
    /// Chapters to process in the current stage.
    pub total: u32,
    /// How far through the current stage the job is, from 0 to 1, counting
    /// the finished parts of chapters in progress.
    pub progress: f64,
    /// Fraction finished of each chapter in progress.
    #[serde(skip)]
    partial: BTreeMap<u32, f64>,
    /// What each busy worker is doing, by worker slot.
    pub workers: BTreeMap<usize, WorkerStatus>,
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
        self.fold(event);
        let partial: f64 = self.partial.values().sum();
        self.progress = if self.total == 0 {
            0.0
        } else {
            ((self.done as f64 + partial) / self.total as f64).clamp(0.0, 1.0)
        };
    }

    fn fold(&mut self, event: &JobEvent) {
        match event {
            JobEvent::PhaseStarted(phase) => {
                self.phase = Some(*phase);
                self.workers.clear();
                self.partial.clear();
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
            JobEvent::NovelFound { title, url, .. } => {
                self.novel_title = Some(title.clone());
                self.novel_url = Some(url.clone());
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
            JobEvent::NovelTitleTranslated { title } => {
                self.novel_translated_title = Some(title.clone());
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
                        NameScoutStatus::Scouting => "getting ready".to_string(),
                        NameScoutStatus::Waiting => progress.reply.describe(),
                        NameScoutStatus::Retrying => "waiting to retry".to_string(),
                        NameScoutStatus::Parsing => "reading the names it found".to_string(),
                    };
                    self.workers.insert(
                        progress.worker,
                        WorkerStatus {
                            chapter: progress.chapter,
                            stage: WorkerStage::Scouting,
                            detail: format!(
                                "part {} of {}: {stage}",
                                progress.chunk, progress.total_chunks
                            ),
                        },
                    );
                    self.part(progress.chapter, progress.chunk, progress.total_chunks);
                }
            }
            JobEvent::Scout(NameScoutEvent::Notice(notice)) => {
                self.notice(
                    notice.error,
                    format!("Chapter {}: {}", notice.chapter, notice.message),
                );
            }
            JobEvent::ChapterScouted { number, .. } => {
                self.partial.remove(number);
                self.done += 1;
            }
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
            JobEvent::ChaptersLeftForLater { .. } if self.total == 0 => {
                self.activity = "The rest is translated as you read".to_string();
            }
            JobEvent::ChapterTranslating { worker, number, .. } => {
                self.activity = format!("Translating chapter {number}");
                self.workers.insert(
                    *worker,
                    WorkerStatus {
                        chapter: *number,
                        stage: WorkerStage::Translating,
                        detail: "getting ready".to_string(),
                    },
                );
            }
            JobEvent::Translation(TranslationEvent::Progress(progress)) => {
                if progress.stage == TranslationStage::Idle {
                    self.workers.remove(&progress.worker);
                } else {
                    let reply = progress.reply().describe();
                    let detail = match progress.stage {
                        TranslationStage::Title => format!("title: {reply}"),
                        _ => format!(
                            "part {} of {}: {reply}",
                            progress.chunk, progress.total_chunks
                        ),
                    };
                    self.workers.insert(
                        progress.worker,
                        WorkerStatus {
                            chapter: progress.chapter,
                            stage: WorkerStage::Translating,
                            detail,
                        },
                    );
                    self.part(progress.chapter, progress.chunk, progress.total_chunks);
                }
            }
            JobEvent::Translation(TranslationEvent::Notice(notice)) => {
                self.notice(
                    notice.error,
                    format!("Chapter {}: {}", notice.chapter, notice.message),
                );
            }
            JobEvent::ChapterTranslated { number, .. } => {
                self.partial.remove(number);
                self.done += 1;
            }
            _ => {}
        }
    }

    /// Notes that a chapter is on part `chunk` of `total_chunks`, so the parts
    /// before it are finished.
    fn part(&mut self, chapter: u32, chunk: u32, total_chunks: u32) {
        if total_chunks > 0 {
            let finished = chunk.saturating_sub(1).min(total_chunks);
            self.partial
                .insert(chapter, finished as f64 / total_chunks as f64);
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
        assert_eq!(
            status.workers[&1],
            WorkerStatus {
                chapter: 5,
                stage: WorkerStage::Translating,
                detail: "part 2 of 3: model is preparing to respond".to_string(),
            }
        );
        // One of three parts of one of two chapters is finished.
        assert!((status.progress - 1.0 / 6.0).abs() < 1e-9);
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
                problem: None,
            },
        )));
        status.apply(&JobEvent::ChapterTranslated {
            number: 5,
            file: None,
        });
        assert_eq!((status.done, status.total), (1, 2));
        assert_eq!(status.progress, 0.5);
        assert_eq!(status.notices[0].message, "Chapter 5: slow");
        assert_eq!(status.phase, Some(JobPhase::Translating));
    }

    #[test]
    fn describes_the_model_reply_and_keeps_the_translated_title() {
        let mut status = JobStatus::default();
        status.apply(&JobEvent::NovelTitleTranslated {
            title: "The Title".into(),
        });
        assert_eq!(status.novel_translated_title.as_deref(), Some("The Title"));

        let mut progress = TranslationProgress::idle(0);
        progress.chapter = 2;
        progress.stage = TranslationStage::Content;
        progress.chunk = 1;
        progress.total_chunks = 4;
        progress.chars = 2048;
        progress.chars_per_sec = 85;
        status.apply(&JobEvent::Translation(TranslationEvent::Progress(progress)));
        assert_eq!(
            status.workers[&0].detail,
            "part 1 of 4: model is responding, 2,048 characters received (85 characters/s)"
        );
    }
}
