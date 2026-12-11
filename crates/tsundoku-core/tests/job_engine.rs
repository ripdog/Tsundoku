//! End-to-end tests of the job engine against a fake scraper and a mock LLM API.

use async_trait::async_trait;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tsundoku_core::config::{ApiConfig, Config};
use tsundoku_core::error::ScraperError;
use tsundoku_core::job::{self, JobError, JobEvent, JobEvents, JobSpec, ScoutSkipReason};
use tsundoku_core::scrapers::{ChapterInfo, ChapterList, NovelInfo, Scraper, ScraperRegistry};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const NOVEL_URL: &str = "fake://novel/n1";
const STORY_FOLDER: &str = "[fake: n1] Translated";

/// Scraper serving fixed chapters, counting downloads, optionally failing or hanging.
#[derive(Clone, Default)]
struct FakeScraper {
    /// (title, content) per chapter. Empty means a one-shot story.
    chapters: Vec<(&'static str, &'static str)>,
    downloads: Arc<AtomicUsize>,
    fail_chapter: Option<u32>,
    hang_chapter: Option<u32>,
}

impl FakeScraper {
    fn with_chapters(chapters: Vec<(&'static str, &'static str)>) -> Self {
        Self {
            chapters,
            ..Self::default()
        }
    }

    fn registry(&self) -> ScraperRegistry {
        ScraperRegistry::with_scrapers(vec![Box::new(self.clone())])
    }
}

#[async_trait]
impl Scraper for FakeScraper {
    fn name(&self) -> &'static str {
        "Fake"
    }

    fn id(&self) -> &'static str {
        "fake"
    }

    fn can_handle(&self, url: &str) -> bool {
        url.starts_with("fake://")
    }

    async fn get_novel_info(&self, url: &str) -> Result<NovelInfo, ScraperError> {
        Ok(NovelInfo {
            title: "偽の小説".to_string(),
            base_url: url.to_string(),
            novel_id: "n1".to_string(),
        })
    }

    async fn get_chapter_list(&self, _base_url: &str) -> Result<ChapterList, ScraperError> {
        if self.chapters.is_empty() {
            return Ok(ChapterList::OneShot);
        }
        Ok(ChapterList::Chapters(
            (1..)
                .zip(&self.chapters)
                .map(|(number, (title, _))| ChapterInfo {
                    title: title.to_string(),
                    url: format!("fake://chapter/{number}"),
                    number,
                })
                .collect(),
        ))
    }

    async fn download_chapter(&self, chapter_url: &str) -> Result<String, ScraperError> {
        self.downloads.fetch_add(1, Ordering::SeqCst);
        let Some(number) = chapter_url.strip_prefix("fake://chapter/") else {
            return Ok("一話完結の本文。".to_string());
        };
        let number: u32 = number.parse().expect("fake chapter URLs carry a number");
        if self.hang_chapter == Some(number) {
            std::future::pending::<()>().await;
        }
        if self.fail_chapter == Some(number) {
            return Err(ScraperError::NotFound(chapter_url.to_string()));
        }
        Ok(self.chapters[number as usize - 1].1.to_string())
    }
}

fn two_chapters() -> FakeScraper {
    FakeScraper::with_chapters(vec![
        ("第一章", "太郎は走った。"),
        ("第二章", "太郎は止まった。"),
    ])
}

fn api(server: &MockServer) -> ApiConfig {
    ApiConfig {
        key: "test-key".to_string(),
        base_url: server.uri(),
        model: "test-model".to_string(),
    }
}

/// Config pointing at mock servers and temp directories, with no delays and no retries.
fn config(root: &Path, translator: &MockServer, scout: Option<&MockServer>) -> Config {
    let mut config = Config {
        api: api(translator),
        scout_api: scout.map(api),
        ..Config::default()
    };
    config.translation.delay_between_requests_sec = 0.0;
    config.translation.retries = 1;
    config.name_scout.delay_between_requests_sec = 0.0;
    config.name_scout.retries = 1;
    config.name_scout.json_retries = 1;
    config.paths.output_directory = root.join("out");
    config.paths.names_directory = Some(root.join("names"));
    config
}

fn spec_without_scout() -> JobSpec {
    let mut spec = JobSpec::new(NOVEL_URL);
    spec.scout.enabled = false;
    spec
}

/// Translation API answering every request with a streamed "Translated".
async fn translation_api() -> MockServer {
    let server = MockServer::start().await;
    let sse = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Translated\"},\"index\":0}]}\n\n",
        "data: [DONE]\n\n",
    );
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(sse, "text/event-stream"))
        .mount(&server)
        .await;
    server
}

/// Name scout API reporting 太郎 as Taro.
async fn scout_api() -> MockServer {
    let server = MockServer::start().await;
    let names = r#"{"names":[{"original":"太郎","english":"Taro","part":"given"}]}"#;
    let body = serde_json::json!({ "choices": [{ "message": { "content": names } }] });
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    server
}

async fn drain(events: &mut JobEvents) -> Vec<JobEvent> {
    let mut all = Vec::new();
    while let Some(event) = events.recv().await {
        all.push(event);
    }
    all
}

fn story_dir(root: &Path) -> PathBuf {
    root.join("out").join(STORY_FOLDER)
}

#[tokio::test]
async fn translates_every_chapter_into_story_files() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scraper = two_chapters();

    let (handle, mut events) = job::spawn(
        config(root.path(), &translator, None),
        scraper.registry(),
        spec_without_scout(),
    );
    let events = drain(&mut events).await;
    let outcome = handle.wait().await.unwrap();

    let story = story_dir(root.path());
    assert_eq!(outcome.story_dir, story);
    assert_eq!(outcome.chapters_downloaded, 2);
    assert_eq!(outcome.chapters_translated, 2);
    assert_eq!(
        std::fs::read_to_string(story.join("Original/1 - 第一章.txt")).unwrap(),
        "太郎は走った。"
    );
    assert_eq!(
        std::fs::read_to_string(story.join("2 - Translated.txt")).unwrap(),
        "Translated"
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, JobEvent::ScoutSkipped(ScoutSkipReason::Disabled)))
    );
    let saved: Vec<u32> = events
        .iter()
        .filter_map(|event| match event {
            JobEvent::ChapterTranslated { number, .. } => Some(*number),
            _ => None,
        })
        .collect();
    assert_eq!(saved.len(), 2);
}

#[tokio::test]
async fn rerun_skips_work_already_on_disk() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scraper = two_chapters();
    let (handle, mut events) = job::spawn(
        config(root.path(), &translator, None),
        scraper.registry(),
        spec_without_scout(),
    );
    drain(&mut events).await;
    handle.wait().await.unwrap();
    assert_eq!(scraper.downloads.load(Ordering::SeqCst), 2);

    // A second run must make no API calls and no downloads.
    let idle_api = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&idle_api)
        .await;
    let (handle, mut events) = job::spawn(
        config(root.path(), &idle_api, None),
        scraper.registry(),
        spec_without_scout(),
    );
    let events = drain(&mut events).await;
    let outcome = handle.wait().await.unwrap();

    assert_eq!(outcome.chapters_translated, 0);
    assert_eq!(scraper.downloads.load(Ordering::SeqCst), 2);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, JobEvent::StoryFolder { existing: true, .. }))
    );
    assert!(events.iter().any(|event| matches!(
        event,
        JobEvent::ChaptersAlreadyDownloaded { chapters } if chapters == &[1, 2]
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        JobEvent::ChaptersAlreadyTranslated { chapters } if chapters == &[1, 2]
    )));
}

#[tokio::test]
async fn scouted_names_are_reviewed_then_applied_to_translation() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scout = scout_api().await;
    let scraper = two_chapters();

    let (handle, mut events) = job::spawn(
        config(root.path(), &translator, Some(&scout)),
        scraper.registry(),
        JobSpec::new(NOVEL_URL),
    );

    let mut names_file = None;
    let mut original = String::new();
    let mut rejected = false;
    let mut accepted = false;
    while let Some(event) = events.recv().await {
        match event {
            JobEvent::NameReviewRequested { names_file: file } => {
                // Submit a broken file first; the job must reject it and keep waiting.
                original = std::fs::read_to_string(&file).unwrap();
                std::fs::write(&file, "not json").unwrap();
                names_file = Some(file);
                handle.complete_name_review();
            }
            JobEvent::NameReviewRejected { .. } => {
                rejected = true;
                std::fs::write(names_file.as_ref().unwrap(), &original).unwrap();
                handle.complete_name_review();
            }
            JobEvent::NameReviewAccepted => accepted = true,
            _ => {}
        }
    }
    handle.wait().await.unwrap();

    assert!(rejected && accepted);
    let saved: serde_json::Value = serde_json::from_str(&original).unwrap();
    assert_eq!(saved["names"]["太郎"]["english"], "Taro");
    assert_eq!(saved["coverage"], serde_json::json!([1, 2]));

    let requests = translator.received_requests().await.unwrap();
    let bodies: Vec<String> = requests
        .iter()
        .map(|request| String::from_utf8_lossy(&request.body).into_owned())
        .collect();
    assert!(bodies.iter().any(|body| body.contains("Taroは走った")));
    assert!(!bodies.iter().any(|body| body.contains("太郎")));
}

#[tokio::test]
async fn pause_holds_new_work_until_resumed() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scraper = two_chapters();

    let (handle, mut events) = job::spawn(
        config(root.path(), &translator, None),
        scraper.registry(),
        spec_without_scout(),
    );
    // The single-threaded test runtime has not polled the job yet.
    handle.pause();

    let mut seen = Vec::new();
    while let Ok(Some(event)) =
        tokio::time::timeout(Duration::from_millis(300), events.recv()).await
    {
        seen.push(event);
    }
    assert!(
        seen.iter()
            .any(|event| matches!(event, JobEvent::StoryFolder { .. }))
    );
    assert!(
        !seen
            .iter()
            .any(|event| matches!(event, JobEvent::ChapterDownloading { .. }))
    );
    assert_eq!(scraper.downloads.load(Ordering::SeqCst), 0);

    handle.resume();
    drain(&mut events).await;
    assert_eq!(handle.wait().await.unwrap().chapters_translated, 2);
}

#[tokio::test]
async fn cancel_abandons_in_flight_work() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let mut scraper = two_chapters();
    scraper.hang_chapter = Some(1);

    let (handle, mut events) = job::spawn(
        config(root.path(), &translator, None),
        scraper.registry(),
        spec_without_scout(),
    );
    while let Some(event) = events.recv().await {
        if matches!(event, JobEvent::ChapterDownloading { number: 1, .. }) {
            break;
        }
    }
    handle.cancel();

    let result = tokio::time::timeout(Duration::from_secs(5), handle.wait())
        .await
        .expect("cancelled job should stop promptly");
    assert!(matches!(result, Err(JobError::Cancelled)));
}

#[tokio::test]
async fn download_failure_names_the_chapter() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let mut scraper = two_chapters();
    scraper.fail_chapter = Some(2);

    let (handle, mut events) = job::spawn(
        config(root.path(), &translator, None),
        scraper.registry(),
        spec_without_scout(),
    );
    drain(&mut events).await;

    let error = handle.wait().await.unwrap_err();
    assert!(matches!(error, JobError::Download { chapter: 2, .. }));
    assert_eq!(error.to_string(), "Failed to download chapter 2");
}

#[tokio::test]
async fn translation_failure_names_the_chapter() {
    let root = tempfile::tempdir().unwrap();
    let failing_api = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&failing_api)
        .await;
    // An existing folder means no folder-title translation is needed.
    std::fs::create_dir_all(story_dir(root.path())).unwrap();

    let (handle, mut events) = job::spawn(
        config(root.path(), &failing_api, None),
        two_chapters().registry(),
        spec_without_scout(),
    );
    drain(&mut events).await;

    assert!(matches!(
        handle.wait().await,
        Err(JobError::TranslateTitle { chapter: 1, .. })
    ));
}

#[tokio::test]
async fn invalid_requests_fail_before_any_work() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scraper = two_chapters();

    let mut unsupported = spec_without_scout();
    unsupported.url = "https://example.com/novel".to_string();
    let (handle, mut events) = job::spawn(
        config(root.path(), &translator, None),
        scraper.registry(),
        unsupported,
    );
    drain(&mut events).await;
    assert!(matches!(
        handle.wait().await,
        Err(JobError::UnsupportedUrl(_))
    ));

    let mut out_of_range = spec_without_scout();
    out_of_range.end = Some(3);
    let (handle, mut events) = job::spawn(
        config(root.path(), &translator, None),
        scraper.registry(),
        out_of_range,
    );
    drain(&mut events).await;
    assert!(matches!(
        handle.wait().await,
        Err(JobError::InvalidRange(_))
    ));

    // Scouting needs a scout API key.
    let (handle, mut events) = job::spawn(
        config(root.path(), &translator, None),
        scraper.registry(),
        JobSpec::new(NOVEL_URL),
    );
    drain(&mut events).await;
    assert!(matches!(handle.wait().await, Err(JobError::Config(_))));
    assert_eq!(scraper.downloads.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn oneshot_story_uses_single_files() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;

    let (handle, mut events) = job::spawn(
        config(root.path(), &translator, None),
        FakeScraper::default().registry(),
        spec_without_scout(),
    );
    let events = drain(&mut events).await;
    let outcome = handle.wait().await.unwrap();

    let story = story_dir(root.path());
    assert_eq!(outcome.chapters_translated, 1);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, JobEvent::ChapterListFetched { chapters: None }))
    );
    assert_eq!(
        std::fs::read_to_string(story.join("original.txt")).unwrap(),
        "一話完結の本文。"
    );
    assert_eq!(
        std::fs::read_to_string(story.join("oneshot.txt")).unwrap(),
        "Translated"
    );
}
