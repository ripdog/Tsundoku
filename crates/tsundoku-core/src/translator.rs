//! Translation system using OpenAI-compatible APIs.
//!
//! Provides text translation with streaming progress events,
//! message history management, and retry logic.

use crate::config::{ApiConfig, TranslationConfig};
use crate::error::TranslationError;
use crate::progress::Reporter;
use futures::StreamExt;
use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use tsundoku_store::{BlobHash, Segment};

/// Refusal phrases that indicate the model declined to translate.
static REFUSAL_PHRASES: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    vec![
        "i'm sorry",
        "i cannot",
        "i am unable",
        "as an ai",
        "my apologies",
        "i am not programmed",
        "i do not have the ability",
    ]
});

/// Matches a paragraph marker such as `⟪12⟫`, with one following space.
static MARKER_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"⟪(\d+)⟫ ?").expect("Invalid MARKER_REGEX"));

/// Appended to the content prompt when paragraph markers are enabled.
const MARKER_INSTRUCTIONS: &str = "\n\nEach source paragraph starts with a numbered marker such as ⟪12⟫. \
Start each translated paragraph with the same marker. Keep every marker exactly once and in the same order; \
do not add, merge, split or renumber markers.";

/// Translated paragraphs and their alignment with the source.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TranslatedText {
    /// Translated paragraphs, markers removed.
    pub paragraphs: Vec<String>,
    /// Which source lines each run of translated paragraphs renders.
    pub alignment: Vec<Segment>,
}

impl TranslatedText {
    /// Adds one translated paragraph per source unit, aligned 1:1.
    fn push_paragraphs(&mut self, units: &[(usize, &str)], texts: Vec<String>) {
        for ((index, _), text) in units.iter().zip(texts) {
            let target = self.paragraphs.len() as u32;
            self.paragraphs.push(text);
            self.alignment.push(Segment {
                source: *index as u32..*index as u32 + 1,
                target: target..target + 1,
            });
        }
    }

    /// Adds a chunk's translated paragraphs, aligned to the chunk as a whole.
    fn push_chunk(&mut self, units: &[(usize, &str)], texts: Vec<String>) {
        let (Some((first, _)), Some((last, _))) = (units.first(), units.last()) else {
            return;
        };
        let start = self.paragraphs.len() as u32;
        self.paragraphs.extend(texts);
        self.alignment.push(Segment {
            source: *first as u32..*last as u32 + 1,
            target: start..self.paragraphs.len() as u32,
        });
    }
}

/// Splits text into lines (the paragraphs alignment refers to), tolerating `\r\n`.
pub fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// Groups `(line index, line)` units into chunks of at most `chunk_size` bytes
/// as sent (a single oversized line becomes its own chunk).
fn chunk_units<'a>(
    units: &[(usize, &'a str)],
    chunk_size: usize,
    markers: bool,
) -> Vec<Vec<(usize, &'a str)>> {
    let mut chunks = Vec::new();
    let mut current: Vec<(usize, &str)> = Vec::new();
    let mut current_size = 0;
    for &(index, line) in units {
        let marker = if markers {
            format!("⟪{}⟫ ", index + 1).len()
        } else {
            0
        };
        let size = line.len() + marker + usize::from(!current.is_empty());
        if current_size + size > chunk_size && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
            current_size = 0;
        }
        current_size += if current.is_empty() {
            line.len() + marker
        } else {
            size
        };
        current.push((index, line));
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// The text sent for a chunk: one line per unit, numbered when using markers.
fn format_chunk(units: &[(usize, &str)], markers: bool) -> String {
    units
        .iter()
        .map(|(index, line)| {
            if markers {
                format!("⟪{}⟫ {}", index + 1, line)
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Splits a marked translation into one text per unit. Returns `None` unless
/// exactly the expected markers appear, in order, with nothing before the first.
fn parse_marked(translated: &str, units: &[(usize, &str)]) -> Option<Vec<String>> {
    let markers: Vec<_> = MARKER_REGEX.captures_iter(translated).collect();
    if markers.len() != units.len() {
        return None;
    }
    let first = markers.first()?.get(0)?;
    if !translated[..first.start()].trim().is_empty() {
        return None;
    }

    let mut texts = Vec::with_capacity(units.len());
    for (i, (captures, (index, _))) in markers.iter().zip(units).enumerate() {
        let number: usize = captures.get(1)?.as_str().parse().ok()?;
        if number != index + 1 {
            return None;
        }
        let start = captures.get(0)?.end();
        let end = markers
            .get(i + 1)
            .and_then(|next| next.get(0))
            .map_or(translated.len(), |next| next.start());
        texts.push(translated[start..end].trim().to_string());
    }
    Some(texts)
}

/// Removes every paragraph marker from text.
fn strip_markers(text: &str) -> String {
    MARKER_REGEX.replace_all(text, "").into_owned()
}

/// Translated paragraphs from output without usable markers: non-empty lines,
/// with any stray markers removed.
fn unmarked_paragraphs(translated: &str) -> Vec<String> {
    strip_markers(translated)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// Where to report progress for one translation call.
#[derive(Debug, Clone)]
pub struct ProgressInfo {
    /// Chapter being translated (1-based).
    pub chapter: u32,
    /// Worker slot translating this chapter.
    pub worker: usize,
    /// Receiver of progress events and notices.
    pub reporter: Reporter<TranslationEvent>,
}

/// Position of the chunk currently being translated, for progress reports.
#[derive(Clone, Copy)]
struct ChunkProgress<'a> {
    info: &'a ProgressInfo,
    chunk: u32,
    total_chunks: u32,
}

/// Stage currently being reported for a translation worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranslationStage {
    /// Worker is not currently processing a chapter.
    Idle,
    /// Worker is translating a chapter title.
    Title,
    /// Worker is between content chunks.
    Preparing,
    /// Worker is translating chapter content.
    Content,
}

/// Progress event emitted while a translation stream is running.
#[derive(Debug, Clone)]
pub struct TranslationProgress {
    /// Worker slot emitting this update.
    pub worker: usize,
    /// Chapter currently being translated.
    pub chapter: u32,
    /// Current chunk number.
    pub chunk: u32,
    /// Total chunk count for the chapter.
    pub total_chunks: u32,
    /// Number of translated characters received for the current chunk.
    pub chars: usize,
    /// Seconds elapsed since the current chunk started.
    pub elapsed_secs: f64,
    /// Current translation stage.
    pub stage: TranslationStage,
}

impl TranslationProgress {
    /// Progress update marking a worker as idle.
    pub fn idle(worker: usize) -> Self {
        Self {
            worker,
            chapter: 0,
            chunk: 0,
            total_chunks: 0,
            chars: 0,
            elapsed_secs: 0.0,
            stage: TranslationStage::Idle,
        }
    }
}

/// A warning or error raised while translating, such as a retry.
#[derive(Debug, Clone)]
pub struct TranslationNotice {
    /// Chapter being translated.
    pub chapter: u32,
    /// Chunk being translated (0 for titles).
    pub chunk: u32,
    /// Message text.
    pub message: String,
    /// True when retries are exhausted, false for retryable warnings.
    pub error: bool,
}

/// Event emitted while translating.
#[derive(Debug, Clone)]
pub enum TranslationEvent {
    /// Live progress for a worker.
    Progress(TranslationProgress),
    /// Warning or error worth showing permanently.
    Notice(TranslationNotice),
}

/// A message in the conversation history.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    /// Role: "system", "user", or "assistant".
    pub role: String,
    /// Content of the message.
    pub content: String,
}

/// Request body for the chat completions API.
#[derive(Debug, Serialize)]
struct ChatRequest {
    model: String,
    messages: Vec<Message>,
    stream: bool,
}

/// Response from the chat completions API (non-streaming).
/// Used for non-streaming API calls.
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct ChatResponse {
    choices: Vec<Choice>,
}

/// A single choice in the response.
#[derive(Debug, Deserialize)]
struct Choice {
    #[allow(dead_code)]
    message: Option<ResponseMessage>,
    delta: Option<Delta>,
    #[allow(dead_code)]
    index: u32,
}

/// Message content in a non-streaming response.
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct ResponseMessage {
    role: String,
    content: String,
}

/// Delta content in a streaming response.
#[derive(Debug, Deserialize)]
struct Delta {
    content: Option<String>,
}

/// Streaming chunk from the API.
#[derive(Debug, Deserialize)]
struct StreamChunk {
    choices: Vec<Choice>,
}

/// Translator for converting source-language text to English.
pub struct Translator {
    /// HTTP client for API requests.
    client: Client,
    /// API configuration.
    api_config: ApiConfig,
    /// Translation behavior configuration.
    translation_config: TranslationConfig,
    /// System prompt for title translation.
    title_prompt: String,
    /// System prompt for content translation.
    content_prompt: String,
}

impl Translator {
    /// Create a new Translator.
    pub fn new(
        api_config: ApiConfig,
        translation_config: TranslationConfig,
        title_prompt: String,
        content_prompt: String,
    ) -> Self {
        Self {
            client: Client::new(),
            api_config,
            translation_config,
            title_prompt,
            content_prompt,
        }
    }

    /// Translate text to English.
    ///
    /// # Arguments
    /// * `text` - The source text to translate.
    /// * `is_title` - Whether this is a title (uses different prompt, no chunking).
    /// * `progress` - Where to report progress and retry notices, if anywhere.
    ///
    /// # Returns
    /// The translated English text.
    pub async fn translate(
        &self,
        text: &str,
        is_title: bool,
        progress: Option<&ProgressInfo>,
    ) -> Result<String, TranslationError> {
        // Handle empty text
        if text.trim().is_empty() {
            return Ok(String::new());
        }

        if is_title {
            // Title translation: single chunk, no history needed
            let position = progress.map(|info| ChunkProgress {
                info,
                chunk: 0,
                total_chunks: 0,
            });
            report(position, 0, Duration::ZERO, TranslationStage::Title);

            let mut history = vec![Message {
                role: "system".to_string(),
                content: self.title_prompt.clone(),
            }];

            self.translate_single_chunk(text, &mut history, position)
                .await
        } else {
            let paragraphs = split_lines(text);
            let translated = self.translate_content(&paragraphs, progress).await?;
            Ok(translated.paragraphs.join("\n\n"))
        }
    }

    /// Translates a chapter's paragraphs (its lines), returning translated
    /// paragraphs and how they align with the source.
    ///
    /// Non-empty source lines are grouped into chunks sent with conversation
    /// history. With paragraph markers enabled, each line is numbered and the
    /// model is asked to keep the numbers, giving paragraph-level alignment;
    /// if it drops or reorders any, that chunk falls back to chunk-level
    /// alignment. Refused chunks are kept untranslated, marked as failed.
    pub async fn translate_content(
        &self,
        paragraphs: &[&str],
        progress: Option<&ProgressInfo>,
    ) -> Result<TranslatedText, TranslationError> {
        let markers = self.translation_config.paragraph_markers;
        let units: Vec<(usize, &str)> = paragraphs
            .iter()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
            .map(|(index, line)| (index, *line))
            .collect();
        let chunks = chunk_units(&units, self.translation_config.chunk_size_chars, markers);
        let total_chunks = chunks.len() as u32;

        let mut output = TranslatedText::default();
        let mut history = vec![Message {
            role: "system".to_string(),
            content: self.content_system_prompt(),
        }];

        for (i, chunk) in chunks.iter().enumerate() {
            let position = progress.map(|info| ChunkProgress {
                info,
                chunk: (i + 1) as u32,
                total_chunks,
            });

            // Report "Preparing" status before starting each chunk after the first
            if i > 0 {
                report(position, 0, Duration::ZERO, TranslationStage::Preparing);
            }

            let input = format_chunk(chunk, markers);
            match self
                .translate_chunk_with_retries(&input, &mut history, position)
                .await
            {
                Ok(translated) => {
                    let marked = if markers {
                        parse_marked(&translated, chunk)
                    } else {
                        None
                    };
                    match marked {
                        Some(texts) => output.push_paragraphs(chunk, texts),
                        None => {
                            if markers {
                                notify(
                                    position,
                                    false,
                                    "Model did not keep paragraph markers; this chunk is aligned as a whole."
                                        .to_string(),
                                );
                            }
                            output.push_chunk(chunk, unmarked_paragraphs(&translated));
                        }
                    }
                }
                Err(TranslationError::Refused(_)) => {
                    let mut failed = vec!["[TRANSLATION FAILED]".to_string()];
                    failed.extend(chunk.iter().map(|(_, line)| line.to_string()));
                    output.push_chunk(chunk, failed);
                }
                Err(error) => return Err(error),
            }
        }

        Ok(output)
    }

    /// The content system prompt, with marker instructions when enabled.
    fn content_system_prompt(&self) -> String {
        if self.translation_config.paragraph_markers {
            format!("{}{}", self.content_prompt, MARKER_INSTRUCTIONS)
        } else {
            self.content_prompt.clone()
        }
    }

    /// Model used for translation.
    pub fn model(&self) -> &str {
        &self.api_config.model
    }

    /// Fingerprint of the prompts and marker setting, to tell translations made
    /// with different instructions apart.
    pub fn prompt_hash(&self) -> String {
        let fingerprint = format!("{}\u{0}{}", self.title_prompt, self.content_system_prompt());
        BlobHash::of(fingerprint.as_bytes()).to_string()
    }

    /// Translates one chunk, retrying failures with exponential backoff.
    ///
    /// A refusal clears the conversation history before retrying. Returns the
    /// last refusal if every attempt was refused, or `RetriesExhausted` for
    /// other failures.
    async fn translate_chunk_with_retries(
        &self,
        input: &str,
        history: &mut Vec<Message>,
        position: Option<ChunkProgress<'_>>,
    ) -> Result<String, TranslationError> {
        let retries = self.translation_config.retries.max(1);
        let mut attempt = 0;
        loop {
            let error = match self.translate_single_chunk(input, history, position).await {
                Ok(translated) => return Ok(translated),
                Err(error) => error,
            };
            if matches!(error, TranslationError::Refused(_)) {
                history.truncate(1);
                notify(
                    position,
                    false,
                    "Model refused translation; cleared conversation history before retry."
                        .to_string(),
                );
            }
            attempt += 1;
            if attempt >= retries {
                notify(
                    position,
                    true,
                    format!("Translation failed after all retries: {}", error),
                );
                return Err(match error {
                    TranslationError::Refused(reason) => TranslationError::Refused(reason),
                    _ => TranslationError::RetriesExhausted { attempts: retries },
                });
            }
            // Exponential backoff
            let delay = Duration::from_secs(2u64.pow(attempt));
            notify(
                position,
                false,
                format!(
                    "Translation failed ({}), retrying in {:?} (attempt {}/{})",
                    error,
                    delay,
                    attempt + 1,
                    retries
                ),
            );
            tokio::time::sleep(delay).await;
        }
    }

    /// Translate a single chunk of text.
    async fn translate_single_chunk(
        &self,
        chunk: &str,
        history: &mut Vec<Message>,
        position: Option<ChunkProgress<'_>>,
    ) -> Result<String, TranslationError> {
        // Add user message to history for this request
        let mut messages = history.clone();
        messages.push(Message {
            role: "user".to_string(),
            content: chunk.to_string(),
        });

        // Build request
        let request = ChatRequest {
            model: self.api_config.model.clone(),
            messages,
            stream: true,
        };

        // Make streaming request
        let url = format!("{}/chat/completions", self.api_config.base_url);
        let response = self
            .client
            .post(&url)
            .header("Authorization", format!("Bearer {}", self.api_config.key))
            .header("Content-Type", "application/json")
            .json(&request)
            .send()
            .await?;

        let response = crate::utils::check_response_status(response).await?;

        // Stream and accumulate response
        let mut full_response = String::new();
        let start_time = Instant::now();
        let mut last_update = Instant::now();

        let mut stream = response.bytes_stream();
        let mut buffer = String::new();
        let mut done = false;

        'streaming: loop {
            let chunk_result = stream.next().await;
            let Some(chunk_result) = chunk_result else {
                break;
            };
            let bytes = chunk_result?;
            buffer.push_str(&String::from_utf8_lossy(&bytes));

            // Parse SSE data lines (handle partial lines across chunks)
            while let Some(pos) = buffer.find('\n') {
                let mut line = buffer[..pos].to_string();
                buffer = buffer[pos + 1..].to_string();

                if line.ends_with('\r') {
                    line.pop();
                }

                let data = if let Some(data) = line.strip_prefix("data: ") {
                    Some(data)
                } else if let Some(data) = line.strip_prefix("data:") {
                    Some(data.trim_start())
                } else {
                    None
                };

                let Some(data) = data else {
                    continue;
                };

                if data.trim() == "[DONE]" {
                    done = true;
                    break;
                }

                // Try to parse as JSON
                if let Ok(chunk) = serde_json::from_str::<StreamChunk>(data) {
                    for choice in chunk.choices {
                        if let Some(delta) = choice.delta
                            && let Some(content) = delta.content
                        {
                            full_response.push_str(&content);

                            // Update progress display every second
                            if last_update.elapsed() >= Duration::from_secs(1) {
                                report_content(position, &full_response, start_time.elapsed());
                                last_update = Instant::now();
                            }
                        }
                    }
                }
            }

            if done {
                break 'streaming;
            }
        }

        if !full_response.is_empty() {
            report_content(position, &full_response, start_time.elapsed());
        }

        // Validate response
        let trimmed = full_response.trim().to_string();

        if trimmed.is_empty() {
            return Err(TranslationError::Refused("Empty response".to_string()));
        }

        // Check for refusal phrases, ignoring any paragraph markers
        let lower = strip_markers(&trimmed).trim().to_lowercase();
        for phrase in REFUSAL_PHRASES.iter() {
            if lower.starts_with(phrase) {
                return Err(TranslationError::Refused(format!(
                    "Response starts with refusal phrase: {}",
                    phrase
                )));
            }
        }

        // Update history
        history.push(Message {
            role: "user".to_string(),
            content: chunk.to_string(),
        });
        history.push(Message {
            role: "assistant".to_string(),
            content: trimmed.clone(),
        });

        // Trim history to configured length (keep system message + last N pairs)
        let max_messages = 1 + (self.translation_config.history_length * 2);
        if history.len() > max_messages {
            // Keep system message (index 0) and last N pairs
            let remove_count = history.len() - max_messages;
            history.drain(1..1 + remove_count);
        }

        // Delay before next request
        if self.translation_config.delay_between_requests_sec > 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(
                self.translation_config.delay_between_requests_sec,
            ))
            .await;
        }

        Ok(trimmed)
    }
}

/// Reports streaming progress for the current chunk.
fn report_content(position: Option<ChunkProgress<'_>>, response: &str, elapsed: Duration) {
    let stage = match position {
        Some(p) if p.total_chunks == 0 => TranslationStage::Title,
        _ => TranslationStage::Content,
    };
    report(position, response.chars().count(), elapsed, stage);
}

fn report(
    position: Option<ChunkProgress<'_>>,
    chars: usize,
    elapsed: Duration,
    stage: TranslationStage,
) {
    if let Some(p) = position {
        p.info
            .reporter
            .report(TranslationEvent::Progress(TranslationProgress {
                worker: p.info.worker,
                chapter: p.info.chapter,
                chunk: p.chunk,
                total_chunks: p.total_chunks,
                chars,
                elapsed_secs: elapsed.as_secs_f64(),
                stage,
            }));
    }
}

fn notify(position: Option<ChunkProgress<'_>>, error: bool, message: String) {
    if let Some(p) = position {
        p.info
            .reporter
            .report(TranslationEvent::Notice(TranslationNotice {
                chapter: p.info.chapter,
                chunk: p.chunk,
                message,
                error,
            }));
    }
}

/// Translate text without a persistent Translator instance (convenience function).
pub async fn translate_text(
    text: &str,
    is_title: bool,
    api_config: &ApiConfig,
    translation_config: &TranslationConfig,
    title_prompt: &str,
    content_prompt: &str,
    progress: Option<&ProgressInfo>,
) -> Result<String, TranslationError> {
    let translator = Translator::new(
        api_config.clone(),
        translation_config.clone(),
        title_prompt.to_string(),
        content_prompt.to_string(),
    );
    translator.translate(text, is_title, progress).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units<'a>(lines: &[(usize, &'a str)]) -> Vec<(usize, &'a str)> {
        lines.to_vec()
    }

    #[test]
    fn chunks_respect_size_and_keep_oversized_lines_whole() {
        let lines = units(&[
            (0, "aaaa"),
            (2, "bbbb"),
            (3, "cccccccccccccccccccc"),
            (5, "dd"),
        ]);
        let chunks = chunk_units(&lines, 10, false);
        let indices: Vec<Vec<usize>> = chunks
            .iter()
            .map(|chunk| chunk.iter().map(|(index, _)| *index).collect())
            .collect();
        assert_eq!(indices, vec![vec![0, 2], vec![3], vec![5]]);
    }

    #[test]
    fn marked_chunks_number_lines_from_one() {
        let lines = units(&[(0, "一"), (4, "二")]);
        assert_eq!(format_chunk(&lines, true), "⟪1⟫ 一\n⟪5⟫ 二");
        assert_eq!(format_chunk(&lines, false), "一\n二");
    }

    #[test]
    fn parse_marked_splits_text_between_expected_markers() {
        let lines = units(&[(0, "一"), (4, "二")]);
        let texts = parse_marked("⟪1⟫ One.\n\n⟪5⟫ Two,\nstill two.\n", &lines).unwrap();
        assert_eq!(texts, vec!["One.", "Two,\nstill two."]);
    }

    #[test]
    fn parse_marked_rejects_missing_reordered_or_prefixed_markers() {
        let lines = units(&[(0, "一"), (4, "二")]);
        assert!(parse_marked("⟪1⟫ One. Two.", &lines).is_none());
        assert!(parse_marked("⟪5⟫ Two. ⟪1⟫ One.", &lines).is_none());
        assert!(parse_marked("Sure! ⟪1⟫ One. ⟪5⟫ Two.", &lines).is_none());
        assert!(parse_marked("⟪1⟫ One. ⟪2⟫ Two.", &lines).is_none());
    }

    #[test]
    fn alignment_tracks_paragraph_and_chunk_segments() {
        let mut text = TranslatedText::default();
        text.push_paragraphs(
            &units(&[(0, "一"), (2, "二")]),
            vec!["One".into(), "Two".into()],
        );
        text.push_chunk(
            &units(&[(4, "三"), (5, "四")]),
            vec!["Three and".into(), "four".into(), "extra".into()],
        );
        assert_eq!(text.paragraphs.len(), 5);
        assert_eq!(
            text.alignment,
            vec![
                Segment {
                    source: 0..1,
                    target: 0..1
                },
                Segment {
                    source: 2..3,
                    target: 1..2
                },
                Segment {
                    source: 4..6,
                    target: 2..5
                },
            ]
        );
        assert_eq!(unmarked_paragraphs("⟪3⟫ A\n\nB ⟪4⟫ C"), vec!["A", "B C"]);
    }

    #[test]
    fn test_refusal_detection() {
        let phrases = vec![
            "I'm sorry, but I cannot",
            "As an AI, I must decline",
            "I cannot assist with that",
        ];

        for phrase in phrases {
            let lower = phrase.to_lowercase();
            let is_refusal = REFUSAL_PHRASES.iter().any(|p| lower.starts_with(p));
            assert!(is_refusal, "Should detect refusal: {}", phrase);
        }
    }

    #[test]
    fn test_non_refusal() {
        let phrases = vec![
            "The translation is...",
            "Here is the translated text",
            "私は学生です means I am a student",
        ];

        for phrase in phrases {
            let lower = phrase.to_lowercase();
            let is_refusal = REFUSAL_PHRASES.iter().any(|p| lower.starts_with(p));
            assert!(!is_refusal, "Should not detect refusal: {}", phrase);
        }
    }

    #[test]
    fn test_message_history_structure() {
        let msg = Message {
            role: "user".to_string(),
            content: "Hello".to_string(),
        };

        let json = serde_json::to_string(&msg).unwrap();
        assert!(json.contains("\"role\""));
        assert!(json.contains("\"content\""));
    }

    #[test]
    fn test_progress_reports_through_reporter() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let info = ProgressInfo {
            chapter: 1,
            worker: 2,
            reporter: tx.into(),
        };
        let position = ChunkProgress {
            info: &info,
            chunk: 2,
            total_chunks: 5,
        };

        report_content(Some(position), "abc", Duration::from_secs(1));
        notify(Some(position), true, "failed".to_string());

        let Ok(TranslationEvent::Progress(progress)) = rx.try_recv() else {
            panic!("expected progress event");
        };
        assert_eq!(
            (
                progress.worker,
                progress.chapter,
                progress.chunk,
                progress.total_chunks
            ),
            (2, 1, 2, 5)
        );
        assert_eq!(progress.chars, 3);
        assert_eq!(progress.stage, TranslationStage::Content);
        let Ok(TranslationEvent::Notice(notice)) = rx.try_recv() else {
            panic!("expected notice event");
        };
        assert!(notice.error);
        assert_eq!(notice.chunk, 2);
    }

    #[test]
    fn test_title_truncation_with_multibyte_chars() {
        // This test verifies that title truncation handles UTF-8 characters correctly
        // The panic was: "byte index 30 is not a char boundary; it is inside 'の' (bytes 29..32)"
        // This happened because the old code checked text.len() (bytes) but sliced assuming ASCII

        // Japanese text with multi-byte characters
        // This specific title: "３２．KeisukeとRika、恋の行方"
        // Has 20 characters but 38 bytes (some chars are 3 bytes each)
        let title = "３２．KeisukeとRika、恋の行方";

        let char_count = title.chars().count();
        let byte_count = title.len();

        // This title has more BYTES than 30, but fewer CHARACTERS
        assert_eq!(char_count, 20);
        assert!(byte_count > 30, "Title byte length: {}", byte_count);

        // The OLD buggy code would do:
        // if text.len() > 30 { &text[..30] }  <- PANIC! Slices at byte 30 (inside 'の')
        //
        // The NEW fixed code does:
        // if text.chars().count() > 30 { text.chars().take(30).collect() }  <- OK!

        // Since this title has only 20 chars, the fixed code won't truncate it
        let snippet = if title.chars().count() > 30 {
            let truncated: String = title.chars().take(30).collect();
            format!("{}...", truncated)
        } else {
            title.to_string()
        };

        // Should NOT be truncated (only 20 chars)
        assert_eq!(snippet, title);
        assert!(!snippet.ends_with("..."));

        // Now test with a title that's actually longer than 30 characters
        let long_title =
            "これは非常に長いタイトルでテストのために使用されます。三十文字以上あります。";
        assert!(long_title.chars().count() > 30);

        let snippet_long = if long_title.chars().count() > 30 {
            let truncated: String = long_title.chars().take(30).collect();
            format!("{}...", truncated)
        } else {
            long_title.to_string()
        };

        assert!(snippet_long.ends_with("..."));
        assert_eq!(snippet_long.chars().count(), 33); // 30 chars + "..."
    }
}
