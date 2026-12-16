//! Streaming chat completions, shared by the translator and the name scout,
//! and the categories of problems a model request can run into.

use crate::error::TranslationError;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How often to report a reply's progress while it streams in.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(500);

/// Header that carries a [`Session`]'s id. Neuralwatt groups usage by it; other
/// services ignore it.
const SESSION_HEADER: &str = "X-NW-Conversation-ID";

/// Ties model requests made in one go together, for services that report usage by
/// session. The id is random and says nothing about the user or the novel.
///
/// Clones share the id, so renewing one renews them all.
#[derive(Debug, Clone)]
pub struct Session(Arc<Mutex<String>>);

impl Session {
    /// Starts a session.
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(Self::fresh_id())))
    }

    /// The id to send with the next request.
    pub fn id(&self) -> String {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Starts another session: requests from now on get a new id.
    pub fn renew(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Self::fresh_id();
    }

    fn fresh_id() -> String {
        uuid::Uuid::new_v4().to_string()
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

/// How far a model's reply has got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ReplyProgress {
    /// Characters of reasoning received, for models that stream their thinking.
    pub thinking_chars: usize,
    /// Characters of the answer received.
    pub reply_chars: usize,
    /// How fast the thinking, or once it has begun the answer, is arriving, in
    /// characters per second. 0 until there is enough to measure.
    pub chars_per_sec: usize,
}

impl ReplyProgress {
    /// What the model is doing, for a progress line: "model is responding, 1,234
    /// characters received (56 characters/s)".
    pub fn describe(&self) -> String {
        let mut text = if self.reply_chars > 0 {
            format!(
                "model is responding, {} characters received",
                thousands(self.reply_chars)
            )
        } else if self.thinking_chars > 0 {
            format!(
                "model is thinking, {} characters so far",
                thousands(self.thinking_chars)
            )
        } else {
            return "model is preparing to respond".to_string();
        };
        if self.chars_per_sec > 0 {
            text.push_str(&format!(
                " ({} characters/s)",
                thousands(self.chars_per_sec)
            ));
        }
        text
    }
}

/// Measures how fast a reply arrives, from its first characters on, so the wait
/// before them doesn't count. Starts over when the model goes from thinking to answering.
#[derive(Default)]
struct Speedometer {
    answering: bool,
    /// When the first characters came, and how many they were.
    first: Option<(Instant, usize)>,
}

impl Speedometer {
    /// Characters per second as of `now`, or 0 while it is too early to tell.
    fn measure(&mut self, progress: &ReplyProgress, now: Instant) -> usize {
        let answering = progress.reply_chars > 0;
        if answering != self.answering {
            *self = Self {
                answering,
                first: None,
            };
        }
        let chars = if answering {
            progress.reply_chars
        } else {
            progress.thinking_chars
        };
        if chars == 0 {
            return 0;
        }
        let (start, before) = *self.first.get_or_insert((now, chars));
        let elapsed = now.duration_since(start);
        if elapsed < PROGRESS_INTERVAL {
            return 0;
        }
        ((chars - before) as f64 / elapsed.as_secs_f64()).round() as usize
    }
}

/// `1234567` as `1,234,567`.
pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A kind of problem a job ran into, for counting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ProblemKind {
    /// The API could not be reached, or the connection dropped.
    Network,
    /// The API asked to slow down (HTTP 429).
    RateLimited,
    /// The API answered with another error.
    ApiError,
    /// The model refused, or replied with nothing.
    Refusal,
    /// The reply could not be understood (for example, broken JSON).
    BadReply,
    /// The translation lost its paragraph markers, so it is aligned as a whole.
    LostMarkers,
}

impl ProblemKind {
    /// A plural label: "network errors".
    pub fn label(self) -> &'static str {
        match self {
            ProblemKind::Network => "network errors",
            ProblemKind::RateLimited => "rate limits",
            ProblemKind::ApiError => "API errors",
            ProblemKind::Refusal => "content refusals",
            ProblemKind::BadReply => "unreadable replies",
            ProblemKind::LostMarkers => "lost paragraph markers",
        }
    }
}

impl TranslationError {
    /// The kind of problem this error is, if it is one worth counting.
    pub fn problem(&self) -> Option<ProblemKind> {
        match self {
            TranslationError::HttpError(_) => Some(ProblemKind::Network),
            TranslationError::ApiError {
                status: Some(429), ..
            } => Some(ProblemKind::RateLimited),
            TranslationError::ApiError { .. } => Some(ProblemKind::ApiError),
            TranslationError::ParseError(_) => Some(ProblemKind::BadReply),
            TranslationError::Refused(_) => Some(ProblemKind::Refusal),
            TranslationError::RetriesExhausted { .. } | TranslationError::InvalidConfig(_) => None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Vec<StreamChoice>,
    error: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct StreamChoice {
    delta: Option<Delta>,
    /// Completions-style servers send the text here instead.
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Delta {
    content: Option<String>,
    /// DeepSeek, vLLM and llama.cpp.
    reasoning_content: Option<String>,
    /// OpenRouter and Ollama.
    reasoning: Option<String>,
}

/// Sends a chat completion request (which must ask for `"stream": true`) and
/// collects the answer, calling `on_progress` as the reply streams in.
pub(crate) async fn stream_chat(
    request: reqwest::RequestBuilder,
    session: &Session,
    mut on_progress: impl FnMut(ReplyProgress),
) -> Result<String, TranslationError> {
    on_progress(ReplyProgress::default());
    let response = request.header(SESSION_HEADER, session.id()).send().await?;
    let response = crate::utils::check_response_status(response).await?;

    let mut answer = String::new();
    let mut progress = ReplyProgress::default();
    let mut speedometer = Speedometer::default();
    let mut last_report = Instant::now();
    let mut stream = response.bytes_stream();
    let mut buffer = Vec::new();

    'stream: while let Some(bytes) = stream.next().await {
        buffer.extend_from_slice(&bytes?);
        // Server-sent events: one `data:` line per chunk. A line may be split
        // across network reads, so only whole lines are handled.
        while let Some(end) = buffer.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buffer.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim_end().strip_prefix("data:") else {
                continue;
            };
            let data = data.trim_start();
            if data == "[DONE]" {
                break 'stream;
            }
            let Ok(chunk) = serde_json::from_str::<StreamChunk>(data) else {
                continue;
            };
            if let Some(error) = chunk.error {
                let message = error
                    .get("message")
                    .and_then(|m| m.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| error.to_string());
                let status = error
                    .get("code")
                    .and_then(|c| c.as_u64())
                    .and_then(|c| u16::try_from(c).ok());
                return Err(TranslationError::ApiError { status, message });
            }
            for choice in chunk.choices {
                let (content, thinking) = match choice.delta {
                    Some(delta) => (delta.content, delta.reasoning_content.or(delta.reasoning)),
                    None => (None, None),
                };
                if let Some(thinking) = thinking {
                    progress.thinking_chars += thinking.chars().count();
                }
                if let Some(content) = content.or(choice.text) {
                    progress.reply_chars += content.chars().count();
                    answer.push_str(&content);
                }
            }
            progress.chars_per_sec = speedometer.measure(&progress, Instant::now());
            if last_report.elapsed() >= PROGRESS_INTERVAL {
                on_progress(progress);
                last_report = Instant::now();
            }
        }
    }
    on_progress(progress);
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_each_stage_of_a_reply() {
        let mut progress = ReplyProgress::default();
        assert_eq!(progress.describe(), "model is preparing to respond");
        progress.thinking_chars = 1500;
        assert_eq!(
            progress.describe(),
            "model is thinking, 1,500 characters so far"
        );
        progress.reply_chars = 1234567;
        assert_eq!(
            progress.describe(),
            "model is responding, 1,234,567 characters received"
        );
        progress.chars_per_sec = 1050;
        assert_eq!(
            progress.describe(),
            "model is responding, 1,234,567 characters received (1,050 characters/s)"
        );
    }

    #[test]
    fn measures_speed_from_the_first_characters_of_each_stage() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut meter = Speedometer::default();
        let mut progress = ReplyProgress::default();
        assert_eq!(meter.measure(&progress, at(0)), 0);
        // Ten seconds of waiting don't count.
        progress.thinking_chars = 40;
        assert_eq!(meter.measure(&progress, at(10_000)), 0);
        progress.thinking_chars = 50;
        assert_eq!(meter.measure(&progress, at(10_100)), 0, "too early to tell");
        progress.thinking_chars = 240;
        assert_eq!(meter.measure(&progress, at(12_000)), 100);
        // The answer is measured on its own.
        progress.reply_chars = 5;
        assert_eq!(meter.measure(&progress, at(13_000)), 0);
        progress.reply_chars = 65;
        assert_eq!(meter.measure(&progress, at(15_000)), 30);
    }

    #[test]
    fn formats_thousands() {
        for (n, text) in [(0, "0"), (999, "999"), (1000, "1,000"), (123456, "123,456")] {
            assert_eq!(thousands(n), text);
        }
    }

    #[test]
    fn classifies_errors() {
        let error = |status| TranslationError::ApiError {
            status,
            message: String::new(),
        };
        assert_eq!(error(Some(429)).problem(), Some(ProblemKind::RateLimited));
        assert_eq!(error(Some(500)).problem(), Some(ProblemKind::ApiError));
        assert_eq!(error(None).problem(), Some(ProblemKind::ApiError));
        assert_eq!(
            TranslationError::Refused(String::new()).problem(),
            Some(ProblemKind::Refusal)
        );
        assert_eq!(
            TranslationError::RetriesExhausted { attempts: 3 }.problem(),
            None
        );
    }
}
