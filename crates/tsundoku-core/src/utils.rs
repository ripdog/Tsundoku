//! Utility functions for common operations.

use crate::error::TranslationError;

/// Splits text into chunks by lines, respecting a maximum chunk size.
///
/// This function splits text into chunks where each chunk is at most `chunk_size`
/// characters. It prefers to split on line boundaries to maintain context.
///
/// # Arguments
/// * `text` - The text to split
/// * `chunk_size` - Maximum size of each chunk in characters
///
/// # Returns
/// A vector of text chunks, each no larger than `chunk_size` (unless a single line
/// exceeds the limit, in which case that line becomes its own chunk).
pub fn split_text_into_line_chunks(text: &str, chunk_size: usize) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut chunks: Vec<String> = Vec::new();
    let mut current_chunk: Vec<&str> = Vec::new();
    let mut current_size: usize = 0;

    for line in lines {
        let line_chars = line.chars().count();
        let line_size = line_chars + if current_chunk.is_empty() { 0 } else { 1 };

        if current_size + line_size > chunk_size && !current_chunk.is_empty() {
            // Push current chunk and start new one
            chunks.push(current_chunk.join("\n"));
            current_chunk = vec![line];
            current_size = line_chars;
        } else {
            current_chunk.push(line);
            current_size += line_size;
        }
    }

    // Remember the last chunk
    if !current_chunk.is_empty() {
        chunks.push(current_chunk.join("\n"));
    }

    chunks
}

/// Splits source text without losing whitespace, with a hard Unicode character limit.
/// Prefers the last newline within each window. A zero limit returns no chunks;
/// callers accepting user input should reject zero before invoking this function.
pub fn split_text_preserving_boundaries(text: &str, max_chars: usize) -> Vec<String> {
    if max_chars == 0 {
        return Vec::new();
    }
    let mut rest = text;
    let mut chunks = Vec::new();
    while !rest.is_empty() {
        let end = rest
            .char_indices()
            .nth(max_chars)
            .map(|(i, _)| i)
            .unwrap_or(rest.len());
        let boundary = if end < rest.len() {
            rest[..end].rfind('\n').map(|i| i + 1).unwrap_or(end)
        } else {
            end
        };
        chunks.push(rest[..boundary].to_string());
        rest = &rest[boundary..];
    }
    chunks
}

/// Checks if an HTTP response is successful, and if not, returns a detailed error.
///
/// This helper extracts both the status code and response body for better error messages.
///
/// # Arguments
/// * `response` - The reqwest Response to check
///
/// # Returns
/// Ok(response) if successful, or Err(TranslationError) with details if not
pub async fn check_response_status(
    response: reqwest::Response,
) -> Result<reqwest::Response, TranslationError> {
    if !response.status().is_success() {
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        return Err(TranslationError::ApiError {
            status: Some(status.as_u16()),
            message: format!("HTTP {}: {}", status, text),
        });
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_chunking_is_lossless_and_unicode_bounded() {
        for text in [
            "가나다라마바",
            "first\n\n second\n",
            "漢字と長い行。\n다음 줄",
            "\n \n",
        ] {
            for limit in 1..10 {
                let chunks = split_text_preserving_boundaries(text, limit);
                assert_eq!(chunks.concat(), text);
                assert!(
                    chunks
                        .iter()
                        .all(|c| !c.is_empty() && c.chars().count() <= limit)
                );
            }
        }
        assert!(split_text_preserving_boundaries("", 3).is_empty());
        assert!(split_text_preserving_boundaries("test", 0).is_empty());
    }

    #[test]
    fn line_chunks_count_characters_not_bytes() {
        // Three lines of ten Japanese characters (thirty bytes each).
        let line = "あいうえおかきくけこ";
        let text = [line; 3].join("\n");
        let chunks = split_text_into_line_chunks(&text, 21);
        assert_eq!(chunks, [format!("{line}\n{line}"), line.to_string()]);
    }

    #[test]
    fn test_split_empty_text() {
        let chunks = split_text_into_line_chunks("", 100);
        assert_eq!(chunks.len(), 0);
    }

    #[test]
    fn test_split_single_line() {
        let text = "Hello world";
        let chunks = split_text_into_line_chunks(text, 100);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0], text);
    }

    #[test]
    fn test_split_multiple_lines_fits() {
        let text = "Line 1\nLine 2\nLine 3";
        let chunks = split_text_into_line_chunks(text, 100);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0], text);
    }

    #[test]
    fn test_split_multiple_chunks_needed() {
        let text = "Line 1\nLine 2\nLine 3\nLine 4";
        let chunks = split_text_into_line_chunks(text, 15);
        // "Line 1\nLine 2" = 13 chars
        // "Line 3\nLine 4" = 13 chars
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0], "Line 1\nLine 2");
        assert_eq!(chunks[1], "Line 3\nLine 4");
    }

    #[test]
    fn test_split_single_long_line() {
        let text = "This is a very long line that exceeds the chunk size limit";
        let chunks = split_text_into_line_chunks(text, 20);
        // Should keep the whole line as one chunk even though it exceeds limit
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0], text);
    }

    #[test]
    fn test_split_with_empty_lines() {
        let text = "Line 1\n\nLine 3";
        let chunks = split_text_into_line_chunks(text, 100);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0], text);
    }
}
