//! Translation task generation and result assembly, separate from generic assignment storage.

use crate::config::PromptsConfig;
use crate::work_queue::{QueueError, TaskSpec, WorkQueue};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Immutable chapter identity recorded before downloading begins.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentChapter {
    /// One-based chapter number.
    pub number: u32,
    /// Original title.
    pub title: String,
    /// Scraper URL for this chapter.
    pub url: String,
}

/// Immutable configuration for an agent translation workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslationJob {
    /// Workflow identifier/version (not the queue schema version).
    pub workflow: String,
    /// Canonical novel URL.
    pub novel_url: String,
    /// Original novel title.
    pub title: String,
    /// Platform scraper identifier.
    pub platform: String,
    /// Source language label.
    pub source_language: String,
    /// Hard Unicode character limit for source chunks.
    pub chunk_size: usize,
    /// Adapted title translation instructions.
    pub title_prompt: String,
    /// Adapted prose translation instructions.
    pub content_prompt: String,
    /// Chapters in this workspace, in reading order.
    pub chapters: Vec<AgentChapter>,
}

impl TranslationJob {
    /// Builds immutable instructions from the configured prompts without invoking an LLM.
    pub fn new(
        novel_url: String,
        title: String,
        platform: String,
        source_language: String,
        chunk_size: usize,
        prompts: &PromptsConfig,
        chapters: Vec<AgentChapter>,
    ) -> Self {
        Self {
            workflow: "translation-v1".into(),
            novel_url,
            title,
            platform,
            source_language,
            chunk_size,
            title_prompt: prompts.title_translation.clone(),
            content_prompt: format!(
                "{}\nIn this agent workflow no automatic name mapping has been applied. Translate names consistently, using established English character names where recognizable. Translate only the supplied source chunk; context is not part of the output.",
                prompts.content_translation
            ),
            chapters,
        }
    }

    /// Loads and validates a translation manifest from a generic queue.
    pub fn from_queue(queue: &WorkQueue) -> Result<Self, QueueError> {
        let job: Self = serde_json::from_value(queue.metadata()?)?;
        if job.workflow != "translation-v1" || job.chunk_size == 0 || job.chapters.is_empty() {
            return Err(QueueError::Invalid(
                "Invalid or unsupported translation workflow".into(),
            ));
        }
        Ok(job)
    }

    /// First task, translated by the agent rather than an API.
    pub fn novel_title_task(&self) -> TaskSpec {
        TaskSpec {
            id: "novel-title".into(),
            kind: "translation.title".into(),
            predecessor: None,
            payload: json!({"source":self.title,"source_language":self.source_language,"instructions":self.title_prompt,"scope":"novel"}),
        }
    }

    /// Stable chapter-title ID; its existence marks an atomically staged chapter.
    pub fn chapter_title_id(number: u32) -> String {
        format!("chapter-{number}-title")
    }

    /// Generates chapter title and sequential content tasks as a single staging batch.
    pub fn chapter_tasks(
        &self,
        chapter: &AgentChapter,
        source: &str,
    ) -> Result<Vec<TaskSpec>, QueueError> {
        if source.trim().is_empty() {
            return Err(QueueError::Invalid(format!(
                "Chapter {} is empty",
                chapter.number
            )));
        }
        if self.chunk_size == 0 {
            return Err(QueueError::Invalid("Chunk size must be positive".into()));
        }
        // Blank-only windows need no translation; the complete original remains in Original/.
        let chunks: Vec<_> =
            crate::utils::split_text_preserving_boundaries(source, self.chunk_size)
                .into_iter()
                .filter(|s| !s.trim().is_empty())
                .collect();
        let title_id = Self::chapter_title_id(chapter.number);
        let mut tasks = vec![TaskSpec {
            id: title_id.clone(),
            kind: "translation.title".into(),
            predecessor: Some("novel-title".into()),
            payload: json!({"source":chapter.title,"source_language":self.source_language,"instructions":self.title_prompt,"scope":"chapter","chapter":chapter.number,"novel_title":self.title}),
        }];
        let mut predecessor = title_id;
        for (index, chunk) in chunks.iter().enumerate() {
            let id = format!("chapter-{}-chunk-{}", chapter.number, index + 1);
            tasks.push(TaskSpec {id:id.clone(),kind:"translation.content".into(),predecessor:Some(predecessor),
                payload:json!({"source":chunk,"source_language":self.source_language,"instructions":self.content_prompt,
                    "chapter":chapter.number,"chapter_title":chapter.title,"chunk":index+1,"total_chunks":chunks.len(),
                    "previous_source":index.checked_sub(1).map(|i| &chunks[i]),
                    "context_note":"predecessor_result is the translated chapter title for chunk 1, or the previous translated chunk otherwise."})});
            predecessor = id;
        }
        Ok(tasks)
    }

    /// Validates a plain-text translation before handing it to the generic queue.
    pub fn submit(
        queue: &mut WorkQueue,
        id: &str,
        token: &str,
        text: &str,
    ) -> Result<(), QueueError> {
        let task = queue
            .task(id)?
            .ok_or_else(|| QueueError::Invalid(format!("Unknown task {id}")))?;
        let text = text.trim();
        if text.is_empty() {
            return Err(QueueError::Invalid("Translation must not be empty".into()));
        }
        match task.task.kind.as_str() {
            "translation.title" if text.contains(['\n', '\r']) || text.chars().count() > 500 => {
                return Err(QueueError::Invalid(
                    "Title must be one line and at most 500 characters".into(),
                ));
            }
            "translation.title" | "translation.content" => {}
            _ => return Err(QueueError::Invalid("Task is not a translation task".into())),
        }
        queue.submit(id, token, &json!(text))
    }

    /// Assembles complete chapters only; unfinished chapters produce no exported partial text.
    /// Filenames use stable numbers, not untrusted agent-supplied path components.
    pub fn completed_outputs(
        &self,
        queue: &WorkQueue,
    ) -> Result<Vec<(String, String)>, QueueError> {
        let mut outputs = Vec::new();
        if let Some(title) = result(queue, "novel-title")? {
            outputs.push(("novel-title.txt".into(), format!("{title}\n")));
        }
        for chapter in &self.chapters {
            let Some(title) = result(queue, &Self::chapter_title_id(chapter.number))? else {
                continue;
            };
            let first_id = format!("chapter-{}-chunk-1", chapter.number);
            let Some(first) = queue.task(&first_id)? else {
                continue;
            };
            let count = first.task.payload["total_chunks"]
                .as_u64()
                .ok_or_else(|| QueueError::Invalid("Missing chunk count".into()))?;
            let mut chunks = Vec::new();
            for index in 1..=count {
                let Some(text) =
                    result(queue, &format!("chapter-{}-chunk-{index}", chapter.number))?
                else {
                    break;
                };
                chunks.push(text);
            }
            if chunks.len() as u64 == count {
                outputs.push((
                    format!("chapter-{}.txt", chapter.number),
                    format!("{title}\n\n{}\n", chunks.join("\n\n")),
                ));
            }
        }
        Ok(outputs)
    }
}

fn result(queue: &WorkQueue, id: &str) -> Result<Option<String>, QueueError> {
    queue
        .task(id)?
        .filter(|t| t.state == "completed")
        .map(|t| {
            t.result
                .and_then(|v| v.as_str().map(str::to_string))
                .ok_or_else(|| {
                    QueueError::Invalid(format!("Translation result for {id} is not text"))
                })
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translates_titles_and_assembles_only_complete_chapters() {
        let dir = tempfile::tempdir().unwrap();
        let chapter = AgentChapter {
            number: 1,
            title: "제목".into(),
            url: "https://example.test/1".into(),
        };
        let job = TranslationJob::new(
            "https://example.test".into(),
            "소설".into(),
            "test".into(),
            "Korean".into(),
            3,
            &PromptsConfig::default(),
            vec![chapter.clone()],
        );
        let mut q = WorkQueue::create(
            &dir.path().join("queue.db"),
            &serde_json::to_value(&job).unwrap(),
        )
        .unwrap();
        q.add_tasks(&[job.novel_title_task()]).unwrap();
        q.add_tasks(&job.chapter_tasks(&chapter, "가나다라마바").unwrap())
            .unwrap();
        q.seal().unwrap();
        assert!(job.completed_outputs(&q).unwrap().is_empty());
        for text in ["Novel", "Chapter", "First part"] {
            let claim = q.claim("agent").unwrap().unwrap();
            TranslationJob::submit(&mut q, &claim.task.id, &claim.token, text).unwrap();
        }
        assert_eq!(job.completed_outputs(&q).unwrap().len(), 1);
        let claim = q.claim("agent").unwrap().unwrap();
        assert_eq!(claim.predecessor_result, Some(json!("First part")));
        assert!(TranslationJob::submit(&mut q, &claim.task.id, &claim.token, "  ").is_err());
        TranslationJob::submit(&mut q, &claim.task.id, &claim.token, "Second part").unwrap();
        assert_eq!(
            job.completed_outputs(&q).unwrap()[1],
            (
                "chapter-1.txt".into(),
                "Chapter\n\nFirst part\n\nSecond part\n".into()
            )
        );
    }
}
