//! Novelpia's Korean novel catalogue and reader endpoints.

use super::{ChapterInfo, ChapterList, NovelInfo, Scraper, SourceLanguage, rate_limit};
use crate::config::{Config, ScrapingConfig};
use crate::cookies::load_netscape_cookie_jar;
use crate::error::ScraperError;
use async_trait::async_trait;
use regex::Regex;
use scraper::{Html, Selector};
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::LazyLock;

static EP_NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"EP\.\s*(\d+)").unwrap());

/// Scraper for novels hosted on novelpia.com.
pub struct NovelpiaScraper {
    config: ScrapingConfig,
    client: std::sync::OnceLock<reqwest::Client>,
}

impl NovelpiaScraper {
    /// Creates a scraper. Cookies and a pooled HTTP client are initialized lazily.
    pub fn new(config: ScrapingConfig) -> Self {
        Self {
            config,
            client: std::sync::OnceLock::new(),
        }
    }

    fn url_id(url: &str, kind: &str) -> Result<String, ScraperError> {
        let parsed =
            reqwest::Url::parse(url).map_err(|_| ScraperError::InvalidUrl(url.to_string()))?;
        if !matches!(parsed.scheme(), "http" | "https")
            || !matches!(parsed.host_str(), Some("novelpia.com" | "www.novelpia.com"))
        {
            return Err(ScraperError::UnsupportedUrl(url.to_string()));
        }
        let parts: Vec<_> = parsed.path().trim_end_matches('/').split('/').collect();
        if parts.len() != 3
            || parts[1] != kind
            || parts[2].is_empty()
            || !parts[2].bytes().all(|b| b.is_ascii_digit())
        {
            return Err(ScraperError::InvalidUrl(url.to_string()));
        }
        Ok(parts[2].to_string())
    }

    async fn client(&self) -> Result<reqwest::Client, ScraperError> {
        if let Some(client) = self.client.get() {
            return Ok(client.clone());
        }
        // Cookie discovery reads the filesystem, so keep it off the async runtime.
        let jar = tokio::task::spawn_blocking(|| {
            let dir = Config::config_dir().map_err(|e| ScraperError::ParseError(e.to_string()))?;
            if !dir.exists() {
                return Ok(std::sync::Arc::new(reqwest::cookie::Jar::default()));
            }
            load_netscape_cookie_jar(&dir, &["novelpia"])
                .map(|(jar, _)| jar)
                .map_err(|e| ScraperError::ParseError(format!("Novelpia cookies: {e}")))
        })
        .await
        .map_err(|e| ScraperError::ParseError(e.to_string()))??;
        let client = reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36")
            .cookie_provider(jar)
            .timeout(std::time::Duration::from_secs(30))
            .build()?;
        // Concurrent first callers may race; use whichever pooled client wins.
        Ok(self.client.get_or_init(|| client).clone())
    }

    fn title(html: &str) -> Result<String, ScraperError> {
        let doc = Html::parse_document(html);
        let selector = Selector::parse("meta[property='og:title']").unwrap();
        let title = doc
            .select(&selector)
            .next()
            .and_then(|e| e.value().attr("content"))
            .map(|s| {
                s.strip_prefix("노벨피아 - 웹소설로 꿈꾸는 세상! - ")
                    .unwrap_or(s)
            })
            .unwrap_or("")
            .trim();
        if title.is_empty() || title == "노벨피아 - 웹소설로 꿈꾸는 세상!" {
            return Err(ScraperError::ElementNotFound("Novelpia novel title".into()));
        }
        Ok(title.to_string())
    }

    fn episodes(html: &str) -> Result<Vec<ChapterInfo>, ScraperError> {
        let doc = Html::parse_fragment(html);
        let rows = Selector::parse("tr[data-episode-no]").unwrap();
        let title_selector = Selector::parse("td.font12 > b").unwrap();
        let mut chapters = Vec::new();
        for row in doc.select(&rows) {
            let id = row.value().attr("data-episode-no").unwrap_or("");
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
                return Err(ScraperError::ParseError(
                    "Invalid Novelpia episode ID".into(),
                ));
            }
            let text = row.text().collect::<String>();
            let number = EP_NUMBER
                .captures(&text)
                .and_then(|c| c[1].parse::<u32>().ok())
                .filter(|n| *n > 0)
                .ok_or_else(|| {
                    ScraperError::ParseError(format!("Missing episode number for {id}"))
                })?;
            // Labels and bookmark icons are child elements; the actual title is direct text.
            let title = row
                .select(&title_selector)
                .next()
                .map(|e| {
                    e.children()
                        .filter_map(|n| n.value().as_text())
                        .map(|t| &**t)
                        .collect::<String>()
                })
                .unwrap_or_default()
                .trim()
                .to_string();
            if title.is_empty() {
                return Err(ScraperError::ElementNotFound(format!("Episode {id} title")));
            }
            chapters.push(ChapterInfo {
                title,
                number,
                url: format!("https://novelpia.com/viewer/{id}"),
            });
        }
        Ok(chapters)
    }

    fn page_count(html: &str) -> Result<u32, ScraperError> {
        let doc = Html::parse_fragment(html);
        let selector = Selector::parse(".select_episode_box strong").unwrap();
        doc.select(&selector)
            .next()
            .and_then(|e| {
                e.text()
                    .collect::<String>()
                    .trim()
                    .trim_start_matches('/')
                    .trim()
                    .parse()
                    .ok()
            })
            .filter(|count| *count > 0 && *count <= 1000)
            .ok_or_else(|| {
                ScraperError::ParseError("Missing or invalid Novelpia page count".into())
            })
    }

    fn content(body: &str) -> Result<String, ScraperError> {
        #[derive(Deserialize)]
        struct Line {
            text: String,
        }
        #[derive(Deserialize)]
        struct Reader {
            s: Vec<Line>,
        }
        let reader: Reader = serde_json::from_str(body).map_err(|_| Self::access_error())?;
        let mut output = Vec::new();
        for line in reader.s {
            let doc = Html::parse_fragment(&line.text);
            let root = doc.root_element();
            let mut text = String::new();
            Self::visible_text(root, &mut text);
            output.push(text.trim_matches(['\n', '\r']).replace('\u{a0}', " "));
        }
        let content = output.join("\n");
        if content.trim().is_empty() {
            return Err(Self::access_error());
        }
        Ok(content.trim().to_string())
    }

    fn visible_text(element: scraper::ElementRef<'_>, out: &mut String) {
        let value = element.value();
        let style = value
            .attr("style")
            .unwrap_or("")
            .to_ascii_lowercase()
            .replace(' ', "");
        if matches!(value.name(), "script" | "style" | "img")
            || value.attr("hidden").is_some()
            || value
                .classes()
                .any(|c| c == "cover-wrapper" || c == "cover-text")
            || style.contains("display:none")
            || style.contains("visibility:hidden")
            || style.contains("opacity:0")
            || style.contains("height:0px")
        {
            return;
        }
        for child in element.children() {
            if let Some(text) = child.value().as_text() {
                out.push_str(text);
            } else if let Some(child) = scraper::ElementRef::wrap(child) {
                if child.value().name() == "br" {
                    out.push('\n');
                } else {
                    Self::visible_text(child, out);
                    if matches!(child.value().name(), "p" | "div") {
                        out.push('\n');
                    }
                }
            }
        }
    }

    fn access_error() -> ScraperError {
        ScraperError::AccessDenied("Novelpia returned no readable episode text. Log in and verify access in your browser (including age verification or subscription), then export Netscape cookies to novelpia-cookies.txt in the Tsundoku config directory. The reader response may also have changed.".into())
    }
}

#[async_trait]
impl Scraper for NovelpiaScraper {
    fn name(&self) -> &'static str {
        "Novelpia"
    }
    fn id(&self) -> &'static str {
        "novelpia"
    }
    fn source_language(&self) -> SourceLanguage {
        SourceLanguage::Korean
    }
    fn can_handle(&self, url: &str) -> bool {
        Self::url_id(url, "novel").is_ok()
    }

    async fn get_novel_info(&self, url: &str) -> Result<NovelInfo, ScraperError> {
        let novel_id = Self::url_id(url, "novel")?;
        let base_url = format!("https://novelpia.com/novel/{novel_id}");
        let client = self.client().await?;
        rate_limit(self.config.delay_between_requests_sec).await;
        let body = client
            .get(&base_url)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        Ok(NovelInfo {
            title: Self::title(&body)?,
            base_url,
            novel_id,
        })
    }

    async fn get_chapter_list(&self, base_url: &str) -> Result<ChapterList, ScraperError> {
        let id = Self::url_id(base_url, "novel")?;
        let client = self.client().await?;
        let mut chapters = Vec::new();
        let mut seen = HashSet::new();
        // Bound pagination even if the endpoint starts repeating or changes shape.
        for page in 0..1000 {
            rate_limit(self.config.delay_between_requests_sec).await;
            let body = client
                .post("https://novelpia.com/proc/episode_list")
                .header("Referer", base_url)
                .form(&[
                    ("novel_no", id.clone()),
                    ("sort", "UP".into()),
                    ("page", page.to_string()),
                ])
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?;
            let batch = Self::episodes(&body)?;
            if batch.is_empty() {
                if !body.contains("episode_table") {
                    return Err(Self::access_error());
                }
                if chapters.is_empty() {
                    return Err(ScraperError::NotFound("No Novelpia episodes".into()));
                }
                chapters.sort_by_key(|c: &ChapterInfo| c.number);
                return Ok(ChapterList::Chapters(chapters));
            }
            let pages = Self::page_count(&body)?;
            for chapter in batch {
                if !seen.insert(chapter.url.clone()) {
                    return Err(ScraperError::ParseError("Novelpia pagination repeated an episode; refusing an incomplete chapter list".into()));
                }
                chapters.push(chapter);
            }
            if page + 1 >= pages {
                chapters.sort_by_key(|c| c.number);
                return Ok(ChapterList::Chapters(chapters));
            }
        }
        Err(ScraperError::ParseError(
            "Novelpia pagination exceeded 1000 pages".into(),
        ))
    }

    async fn download_chapter(&self, chapter_url: &str) -> Result<String, ScraperError> {
        let id = Self::url_id(chapter_url, "viewer")?;
        let client = self.client().await?;
        rate_limit(self.config.delay_between_requests_sec).await;
        let body = client
            .post(format!("https://novelpia.com/proc/viewer_data/{id}"))
            .header("Referer", format!("https://novelpia.com/viewer/{id}"))
            .form(&[("size", "14")])
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        Self::content(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_validated() {
        let scraper = NovelpiaScraper::new(ScrapingConfig::default());
        assert!(scraper.can_handle("https://novelpia.com/novel/3291"));
        assert!(scraper.can_handle("https://www.novelpia.com/novel/3291/?foo=bar"));
        for url in [
            "https://novelpia.com.evil.test/novel/3291",
            "https://evil.test/novelpia.com/novel/3291",
            "https://novelpia.com/viewer/58128",
            "https://novelpia.com/novel/3291/extra",
            "https://novelpia.com/novel/nope",
        ] {
            assert!(!scraper.can_handle(url));
        }
    }

    #[test]
    fn parses_metadata_and_episodes() {
        assert_eq!(NovelpiaScraper::title(r#"<meta property="og:title" content="노벨피아 - 웹소설로 꿈꾸는 세상! - 악역영애 말포이">"#).unwrap(), "악역영애 말포이");
        let rows = NovelpiaScraper::episodes(r#"<table id="episode_table"><tr data-episode-no="58128"><td class="font12"><b><span>무료</span><span>19</span><i></i>프롤로그 &amp; 시작</b><div>EP.1</div></td></tr></table>"#).unwrap();
        assert_eq!(rows[0].number, 1);
        assert_eq!(rows[0].title, "프롤로그 & 시작");
        assert_eq!(rows[0].url, "https://novelpia.com/viewer/58128");
        assert!(
            NovelpiaScraper::episodes(r#"<table><tr data-episode-no="1"><td></td></tr></table>"#)
                .is_err()
        );
    }

    #[test]
    fn parses_pagination() {
        assert_eq!(
            NovelpiaScraper::page_count(
                "<div class='select_episode_box'><strong> / 6</strong></div>"
            )
            .unwrap(),
            6
        );
        assert!(NovelpiaScraper::page_count("<html>login</html>").is_err());
        assert!(
            NovelpiaScraper::page_count(
                "<div class='select_episode_box'><strong> / 0</strong></div>"
            )
            .is_err()
        );
    }

    #[test]
    fn cleans_reader_text() {
        let body = serde_json::json!({"s": [
            {"text": "<div class='cover-wrapper'><img src='cover'>커버접기</div>"},
            {"text": "&nbsp;안녕하세요.<p style='height: 0px; opacity: 0;'>tracking</p>"},
            {"text": ""}, {"text": "해리 &amp; 말포이<br>끝."}
        ]});
        let text = NovelpiaScraper::content(&body.to_string()).unwrap();
        assert!(text.contains("안녕하세요.\n\n해리 & 말포이\n끝."));
        assert!(!text.contains("tracking"));
        assert!(!text.contains("커버접기"));
        for body in [
            "",
            "<html>Login</html>",
            r#"{"s":[]}"#,
            r#"{"error":"login"}"#,
        ] {
            assert!(matches!(
                NovelpiaScraper::content(body),
                Err(ScraperError::AccessDenied(_))
            ));
        }
    }

    #[tokio::test]
    #[ignore = "live Novelpia smoke test; requires network"]
    async fn live_target_novel() {
        let scraper = NovelpiaScraper::new(ScrapingConfig::default());
        let info = scraper
            .get_novel_info("https://novelpia.com/novel/3291")
            .await
            .unwrap();
        assert_eq!(info.title, "악역영애 말포이");
        let ChapterList::Chapters(chapters) =
            scraper.get_chapter_list(&info.base_url).await.unwrap()
        else {
            panic!("expected chapters")
        };
        assert!(chapters.len() >= 111);
        assert_eq!(chapters[0].number, 1);
        let text = scraper.download_chapter(&chapters[0].url).await.unwrap();
        assert!(text.contains("말포이"));
        assert!(!text.contains("커버접기"));
    }
}
