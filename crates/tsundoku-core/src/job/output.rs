//! Story folder and file naming in the output directory.

use std::path::{Path, PathBuf};

/// Longest file or folder name most filesystems accept, in bytes.
pub(crate) const MAX_FILENAME_COMPONENT_BYTES: usize = 255;

/// Name of the original-text subfolder of a multi-chapter story.
pub(crate) const ORIGINAL_DIR: &str = "Original";
/// Original text of a one-shot story.
pub(crate) const ONESHOT_ORIGINAL: &str = "original.txt";
/// Translated text of a one-shot story.
pub(crate) const ONESHOT_TRANSLATED: &str = "oneshot.txt";

/// Prefix of a story folder name: `[scraper: novel_id] `.
pub(crate) fn folder_prefix(scraper_id: &str, novel_id: &str) -> String {
    format!("[{}: {}] ", scraper_id, novel_id)
}

/// Finds an existing story folder in `output_dir`, in the current or the
/// legacy (`[novel_id]`) naming format.
pub(crate) async fn find_story_folder(
    output_dir: &Path,
    scraper_id: &str,
    novel_id: &str,
) -> Option<String> {
    let new_format_prefix = format!("[{}: {}]", scraper_id, novel_id);
    let old_format_prefix = format!("[{}]", novel_id);

    let mut entries = tokio::fs::read_dir(output_dir).await.ok()?;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let is_dir = tokio::fs::metadata(entry.path())
            .await
            .is_ok_and(|metadata| metadata.is_dir());
        if !is_dir {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with(&new_format_prefix) || name.starts_with(&old_format_prefix) {
            return Some(name);
        }
    }
    None
}

/// Builds a new story folder name from a translated title.
pub(crate) fn new_folder_name(scraper_id: &str, novel_id: &str, translated_title: &str) -> String {
    let prefix = folder_prefix(scraper_id, novel_id);
    let safe_title = sanitize_filename_with_max_bytes(
        translated_title,
        MAX_FILENAME_COMPONENT_BYTES.saturating_sub(prefix.len()),
    );
    format!("{}{}", prefix, safe_title)
}

/// Zero-padded chapter number, padded to the width of the chapter count.
pub(crate) fn chapter_number(number: u32, total_chapters: usize) -> String {
    let padding = total_chapters.to_string().len();
    format!("{:0width$}", number, width = padding)
}

/// Whether `story_dir` holds a translated file for this chapter number.
pub(crate) async fn translation_exists(
    story_dir: &Path,
    chapter_num_str: &str,
) -> std::io::Result<bool> {
    let pattern = format!("{} - ", chapter_num_str);
    let mut entries = match tokio::fs::read_dir(story_dir).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    while let Some(entry) = entries.next_entry().await? {
        let is_file = tokio::fs::metadata(entry.path())
            .await
            .is_ok_and(|metadata| metadata.is_file());
        if is_file && entry.file_name().to_string_lossy().starts_with(&pattern) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Deletes translated files for this chapter number from `story_dir`, so a
/// re-translation replaces them.
pub(crate) async fn remove_translations(
    story_dir: &Path,
    chapter_num_str: &str,
) -> std::io::Result<()> {
    let pattern = format!("{} - ", chapter_num_str);
    let mut entries = match tokio::fs::read_dir(story_dir).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    while let Some(entry) = entries.next_entry().await? {
        let is_file = tokio::fs::metadata(entry.path())
            .await
            .is_ok_and(|metadata| metadata.is_file());
        if is_file && entry.file_name().to_string_lossy().starts_with(&pattern) {
            tokio::fs::remove_file(entry.path()).await?;
        }
    }
    Ok(())
}

/// Where the editable name list for a review is written.
pub(crate) fn review_file(names_dir: &Path, site: &str, novel_id: &str) -> PathBuf {
    // Colons are not allowed in Windows file names.
    let name = if cfg!(windows) {
        format!("{} - {}.review.json", site, novel_id)
    } else {
        format!("{}: {}.review.json", site, novel_id)
    };
    names_dir.join(name)
}

/// File name for a chapter: `{number} - {title}.txt`, within the byte limit.
pub(crate) fn chapter_filename(chapter_num_str: &str, title: &str) -> String {
    let prefix = format!("{} - ", chapter_num_str);
    let extension = ".txt";
    let max_title_bytes = MAX_FILENAME_COMPONENT_BYTES
        .saturating_sub(prefix.len())
        .saturating_sub(extension.len());
    let safe_title = sanitize_filename_with_max_bytes(title, max_title_bytes);

    format!("{}{}{}", prefix, safe_title, extension)
}

/// Sanitizes a string for use as a filename.
fn sanitize_filename(name: &str) -> String {
    // Replace invalid characters with underscore
    let sanitized: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();

    // Remove trailing dots and spaces
    sanitized.trim_end_matches(['.', ' ']).to_string()
}

/// Sanitizes a string for use as a filename and truncates it to `max_bytes`
/// on a character boundary.
pub(crate) fn sanitize_filename_with_max_bytes(name: &str, max_bytes: usize) -> String {
    truncate_to_byte_boundary(&sanitize_filename(name), max_bytes)
}

fn truncate_to_byte_boundary(name: &str, max_bytes: usize) -> String {
    if name.len() <= max_bytes {
        return name.to_string();
    }

    let mut truncated = String::new();
    for ch in name.chars() {
        if truncated.len() + ch.len_utf8() > max_bytes {
            break;
        }
        truncated.push(ch);
    }

    truncated.trim_end_matches(['.', ' ']).to_string()
}

/// Expands a leading `~/` to the home directory.
pub(crate) fn expand_path(path: &Path) -> PathBuf {
    let path_str = path.to_string_lossy();
    if let Some(stripped) = path_str.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(stripped);
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_filename_respects_component_byte_limit() {
        let title = "第".repeat(200);

        let filename = chapter_filename("001", &title);

        assert!(filename.len() <= MAX_FILENAME_COMPONENT_BYTES);
        assert!(filename.ends_with(".txt"));
        assert!(filename.is_char_boundary(filename.len() - ".txt".len()));
    }

    #[test]
    fn filename_truncation_keeps_utf8_boundary_without_hash() {
        let title = "あいうえお";

        let filename = sanitize_filename_with_max_bytes(title, 7);

        assert_eq!(filename, "あい");
        assert!(filename.is_char_boundary(filename.len()));
    }

    #[test]
    fn folder_name_is_prefixed_and_within_limit() {
        let name = new_folder_name("syosetu", "n1234ab", &"長".repeat(200));
        assert!(name.starts_with("[syosetu: n1234ab] "));
        assert!(name.len() <= MAX_FILENAME_COMPONENT_BYTES);
    }

    #[test]
    fn chapter_numbers_are_padded_to_chapter_count() {
        assert_eq!(chapter_number(7, 120), "007");
        assert_eq!(chapter_number(7, 9), "7");
    }

    #[tokio::test]
    async fn finds_current_and_legacy_story_folders() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("[n999] Legacy")).unwrap();
        std::fs::create_dir(dir.path().join("[syosetu: n1] Current")).unwrap();

        assert_eq!(
            find_story_folder(dir.path(), "syosetu", "n1")
                .await
                .as_deref(),
            Some("[syosetu: n1] Current")
        );
        assert_eq!(
            find_story_folder(dir.path(), "syosetu", "n999")
                .await
                .as_deref(),
            Some("[n999] Legacy")
        );
        assert_eq!(find_story_folder(dir.path(), "syosetu", "n2").await, None);
    }
}
