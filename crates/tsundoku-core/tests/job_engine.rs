//! End-to-end tests of the job engine against a fake scraper and a mock LLM API.

use async_trait::async_trait;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tsundoku_core::config::{ApiConfig, Config};
use tsundoku_core::error::ScraperError;
use tsundoku_core::job::{
    self, JobError, JobEvent, JobEvents, JobSpec, ScoutLimit, ScoutSkipReason,
};
use tsundoku_core::scrapers::{ChapterInfo, ChapterList, NovelInfo, Scraper, ScraperRegistry};
use tsundoku_store::{Library, NovelKey, SharedLibrary};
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
    translation_api_saying("Translated").await
}

/// Translation API answering every request with `text`.
async fn translation_api_saying(text: &str) -> MockServer {
    let server = MockServer::start().await;
    let chunk = serde_json::json!({ "choices": [{ "delta": { "content": text }, "index": 0 }] });
    let sse = format!("data: {chunk}\n\ndata: [DONE]\n\n");
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(sse, "text/event-stream"))
        .mount(&server)
        .await;
    server
}

/// Name scout API reporting 太郎 as Taro.
async fn scout_api() -> MockServer {
    translation_api_saying(r#"{"names":[{"original":"太郎","english":"Taro","part":"given"}]}"#)
        .await
}

/// The session each request to `server` was part of, in order, without repeats in a row.
async fn sessions(server: &MockServer) -> Vec<String> {
    let mut sessions: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| {
            let id = request.headers.get("X-NW-Conversation-ID").unwrap();
            id.to_str().unwrap().to_string()
        })
        .collect();
    sessions.dedup();
    sessions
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

fn library_path(root: &Path) -> PathBuf {
    root.join("library.sqlite3")
}

fn open_library(root: &Path) -> Library {
    Library::open(&library_path(root)).unwrap()
}

fn novel_key() -> NovelKey {
    NovelKey::new("fake", "n1")
}

/// Starts a job against the library in `root`.
fn start(
    root: &Path,
    config: Config,
    scraper: &FakeScraper,
    spec: JobSpec,
) -> (job::JobHandle, JobEvents) {
    let library = SharedLibrary::new(open_library(root));
    job::spawn(config, scraper.registry(), library, spec)
}

#[tokio::test]
async fn translates_every_chapter_into_story_files() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scraper = two_chapters();

    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &translator, None),
        &scraper,
        spec_without_scout(),
    );
    let events = drain(&mut events).await;
    let outcome = handle.wait().await.unwrap();

    let story = story_dir(root.path());
    assert_eq!(outcome.story_dir.as_deref(), Some(story.as_path()));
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

    let library = open_library(root.path());
    let novel = library.novel(&novel_key()).unwrap().unwrap();
    assert_eq!(novel.title.as_deref(), Some("偽の小説"));
    assert_eq!(novel.translated_title.as_deref(), Some("Translated"));
    assert_eq!(library.chapters(&novel_key()).unwrap().len(), 2);
    let translation = library
        .current_translation(&novel_key(), 2)
        .unwrap()
        .unwrap();
    assert_eq!(translation.paragraphs, vec!["Translated"]);
    assert_eq!(translation.summary.model, "test-model");
    assert_eq!(translation.alignment.len(), 1);
}

#[tokio::test]
async fn rerun_skips_work_in_the_library_and_restores_missing_files() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scraper = two_chapters();
    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &translator, None),
        &scraper,
        spec_without_scout(),
    );
    drain(&mut events).await;
    handle.wait().await.unwrap();
    assert_eq!(scraper.downloads.load(Ordering::SeqCst), 2);

    // A second run must make no API calls and no downloads, but puts back
    // text files that went missing.
    let story = story_dir(root.path());
    std::fs::remove_file(story.join("Original/2 - 第二章.txt")).unwrap();
    std::fs::remove_file(story.join("1 - Translated.txt")).unwrap();
    let idle_api = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&idle_api)
        .await;
    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &idle_api, None),
        &scraper,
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
    assert_eq!(
        std::fs::read_to_string(story.join("Original/2 - 第二章.txt")).unwrap(),
        "太郎は止まった。"
    );
    assert_eq!(
        std::fs::read_to_string(story.join("1 - Translated.txt")).unwrap(),
        "Translated"
    );
}

#[tokio::test]
async fn scouted_names_are_reviewed_then_applied_to_translation() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scout = scout_api().await;
    let scraper = two_chapters();

    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &translator, Some(&scout)),
        &scraper,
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
                let edited = original.replace("\"Taro\"", "\"Taroh\"");
                std::fs::write(names_file.as_ref().unwrap(), edited).unwrap();
                handle.complete_name_review();
            }
            JobEvent::NameReviewAccepted => accepted = true,
            _ => {}
        }
    }
    handle.wait().await.unwrap();

    assert!(rejected && accepted);
    let offered: serde_json::Value = serde_json::from_str(&original).unwrap();
    assert_eq!(offered["names"]["太郎"]["english"], "Taro");
    assert_eq!(offered["names"]["太郎"]["part"], "given");
    assert!(!names_file.unwrap().exists());

    let library = open_library(root.path());
    let names = library.name_mapping(&novel_key()).unwrap();
    assert_eq!(names["太郎"].english, "Taroh");
    assert!(names["太郎"].manual);
    assert_eq!(
        library
            .scout_coverage(&novel_key())
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [1, 2]
    );

    let requests = translator.received_requests().await.unwrap();
    let bodies: Vec<String> = requests
        .iter()
        .map(|request| String::from_utf8_lossy(&request.body).into_owned())
        .collect();
    assert!(bodies.iter().any(|body| body.contains("Tarohは走った")));
    assert!(!bodies.iter().any(|body| body.contains("太郎")));

    // Waiting for the review interrupted the job, so what follows is another session.
    let scouting = sessions(&scout).await;
    let translating = sessions(&translator).await;
    assert_eq!(scouting.len(), 1);
    assert_eq!(
        translating.len(),
        2,
        "the novel's title comes before the review"
    );
    assert_eq!(translating[0], scouting[0]);
    assert_ne!(translating[1], scouting[0]);
}

#[tokio::test]
async fn pause_holds_new_work_until_resumed() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scraper = two_chapters();

    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &translator, None),
        &scraper,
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
    let before = sessions(&translator).await;
    assert_eq!(before.len(), 1);

    handle.resume();
    drain(&mut events).await;
    assert_eq!(handle.wait().await.unwrap().chapters_translated, 2);

    // Work after the pause is a session of its own.
    let after = sessions(&translator).await;
    assert_eq!(after.len(), 2);
    assert_eq!(after[0], before[0]);
    assert_ne!(after[1], before[0]);
}

#[tokio::test]
async fn each_job_is_one_session_of_model_requests() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scout = scout_api().await;
    for retranslate in [false, true] {
        let mut spec = JobSpec::new(NOVEL_URL);
        spec.scout.review = false;
        spec.retranslate = retranslate;
        let (handle, mut events) = start(
            root.path(),
            config(root.path(), &translator, Some(&scout)),
            &two_chapters(),
            spec,
        );
        drain(&mut events).await;
        handle.wait().await.unwrap();
    }
    let translating = sessions(&translator).await;
    assert_eq!(translating.len(), 2);
    assert_ne!(translating[0], translating[1]);
    // The first job's scouting (the second had nothing to scout) is part of its session.
    assert_eq!(sessions(&scout).await, translating[..1]);
}

#[tokio::test]
async fn cancel_abandons_in_flight_work() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let mut scraper = two_chapters();
    scraper.hang_chapter = Some(1);

    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &translator, None),
        &scraper,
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

    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &translator, None),
        &scraper,
        spec_without_scout(),
    );
    drain(&mut events).await;

    let error = handle.wait().await.unwrap_err();
    assert!(matches!(error, JobError::Download { chapter: 2, .. }));
    assert_eq!(error.to_string(), "Failed to download chapter 2");
}

#[tokio::test]
async fn an_end_past_the_last_chapter_translates_up_to_it() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let mut spec = spec_without_scout();
    spec.end = Some(50);
    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &translator, None),
        &two_chapters(),
        spec,
    );
    let events = drain(&mut events).await;
    assert_eq!(handle.wait().await.unwrap().chapters_translated, 2);
    assert!(events.iter().any(|event| matches!(
        event,
        JobEvent::RangeSelected {
            start: 1,
            end: 2,
            total: 2
        }
    )));
}

#[tokio::test]
async fn translation_failure_names_the_chapter() {
    let root = tempfile::tempdir().unwrap();
    let failing_api = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&failing_api)
        .await;
    // A known English title means the novel title needs no translation.
    open_library(root.path())
        .set_novel_info(&novel_key(), None, Some("Translated"), None, None)
        .unwrap();

    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &failing_api, None),
        &two_chapters(),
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
    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &translator, None),
        &scraper,
        unsupported,
    );
    drain(&mut events).await;
    assert!(matches!(
        handle.wait().await,
        Err(JobError::UnsupportedUrl(_))
    ));

    // Nothing to do: the story has two chapters.
    let mut out_of_range = spec_without_scout();
    out_of_range.start = Some(3);
    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &translator, None),
        &scraper,
        out_of_range,
    );
    drain(&mut events).await;
    assert!(matches!(
        handle.wait().await,
        Err(JobError::InvalidRange(_))
    ));

    // Scouting needs a scout API key.
    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &translator, None),
        &scraper,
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

    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &translator, None),
        &FakeScraper::default(),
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
    let library = open_library(root.path());
    assert_eq!(
        library.novel(&novel_key()).unwrap().unwrap().oneshot,
        Some(true)
    );
    assert!(
        library
            .current_translation(&novel_key(), 1)
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn story_folder_not_in_library_must_be_imported_first() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scraper = two_chapters();
    std::fs::create_dir_all(story_dir(root.path())).unwrap();

    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &translator, None),
        &scraper,
        spec_without_scout(),
    );
    drain(&mut events).await;

    let error = handle.wait().await.unwrap_err();
    assert!(matches!(&error, JobError::NotImported { folder } if folder == STORY_FOLDER));
    assert!(error.to_string().contains("tsundoku import"));
    assert_eq!(scraper.downloads.load(Ordering::SeqCst), 0);
    assert!(translator.received_requests().await.unwrap().is_empty());
}

/// Runs a job without a name review; returns its events and the chapters scouted so far.
async fn scouted_after(
    root: &Path,
    config: &Config,
    scraper: &FakeScraper,
    limit: ScoutLimit,
) -> (Vec<JobEvent>, Vec<u32>) {
    let mut spec = JobSpec::new(NOVEL_URL);
    spec.scout.review = false;
    spec.scout.limit = limit;
    let (handle, mut events) = start(root, config.clone(), scraper, spec);
    let events = drain(&mut events).await;
    handle.wait().await.unwrap();
    let covered = open_library(root).scout_coverage(&novel_key()).unwrap();
    (events, covered.into_iter().collect())
}

#[tokio::test]
async fn new_chapters_keep_to_the_scout_limit_the_novel_was_added_with() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scout = scout_api().await;
    let config = config(root.path(), &translator, Some(&scout));
    let mut scraper = two_chapters();

    let (_, scouted) = scouted_after(root.path(), &config, &scraper, ScoutLimit::Through(1)).await;
    assert_eq!(scouted, [1]);

    // A later job says nothing about a limit: the new chapter is translated, not scouted.
    scraper.chapters.push(("第三章", "太郎は寝た。"));
    let (events, scouted) =
        scouted_after(root.path(), &config, &scraper, ScoutLimit::Remembered).await;
    assert_eq!(scouted, [1]);
    assert!(events.iter().any(|event| matches!(
        event,
        JobEvent::ScoutSkipped(ScoutSkipReason::PastLimit { limit: 1 })
    )));
    let library = open_library(root.path());
    assert_eq!(library.translations(&novel_key(), 3).unwrap().len(), 1);
    assert_eq!(library.scout_limit(&novel_key()).unwrap(), Some(1));

    // A job that looks for no names leaves the limit alone.
    let mut spec = spec_without_scout();
    spec.scout.limit = ScoutLimit::Lifted;
    let (handle, mut events) = start(root.path(), config.clone(), &scraper, spec);
    drain(&mut events).await;
    handle.wait().await.unwrap();
    assert_eq!(library.scout_limit(&novel_key()).unwrap(), Some(1));

    let (_, scouted) = scouted_after(root.path(), &config, &scraper, ScoutLimit::Lifted).await;
    assert_eq!(scouted, [1, 2, 3]);
    assert_eq!(library.scout_limit(&novel_key()).unwrap(), None);
}

#[tokio::test]
async fn retranslating_keeps_old_translations_and_replaces_the_file() {
    let root = tempfile::tempdir().unwrap();
    let scraper = two_chapters();
    let first = translation_api().await;
    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &first, None),
        &scraper,
        spec_without_scout(),
    );
    drain(&mut events).await;
    handle.wait().await.unwrap();

    let better = translation_api_saying("Better").await;
    let mut spec = spec_without_scout();
    spec.start = Some(1);
    spec.end = Some(1);
    spec.retranslate = true;
    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &better, None),
        &scraper,
        spec,
    );
    drain(&mut events).await;
    assert_eq!(handle.wait().await.unwrap().chapters_translated, 1);
    assert_eq!(scraper.downloads.load(Ordering::SeqCst), 2);

    let story = story_dir(root.path());
    assert!(!story.join("1 - Translated.txt").exists());
    assert_eq!(
        std::fs::read_to_string(story.join("1 - Better.txt")).unwrap(),
        "Better"
    );
    assert!(story.join("2 - Translated.txt").exists());

    let library = open_library(root.path());
    assert_eq!(library.translations(&novel_key(), 1).unwrap().len(), 2);
    let current = library
        .current_translation(&novel_key(), 1)
        .unwrap()
        .unwrap();
    assert_eq!(current.summary.title, "Better");
}

#[tokio::test]
async fn text_files_can_be_turned_off() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let mut config = config(root.path(), &translator, None);
    config.paths.write_text_files = false;

    let (handle, mut events) = start(root.path(), config, &two_chapters(), spec_without_scout());
    let events = drain(&mut events).await;
    let outcome = handle.wait().await.unwrap();

    assert_eq!(outcome.story_dir, None);
    assert_eq!(outcome.chapters_translated, 2);
    assert!(!root.path().join("out").exists());
    assert!(
        events
            .iter()
            .any(|event| matches!(event, JobEvent::ChapterTranslated { file: None, .. }))
    );
    assert_eq!(
        open_library(root.path())
            .chapters(&novel_key())
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn imported_novel_continues_without_redoing_work() {
    let root = tempfile::tempdir().unwrap();
    let story = story_dir(root.path());
    std::fs::create_dir_all(story.join("Original")).unwrap();
    std::fs::write(story.join("Original/1 - 第一章.txt"), "太郎は走った。").unwrap();
    std::fs::write(story.join("Original/2 - 第二章.txt"), "太郎は止まった。").unwrap();
    std::fs::write(story.join("1 - Old One.txt"), "Old one").unwrap();
    std::fs::write(story.join("2 - Old Two.txt"), "Old two").unwrap();

    let library = SharedLibrary::new(open_library(root.path()));
    let report = tsundoku_core::import::import_folders(
        &library,
        root.path().join("out"),
        root.path().join("names"),
        None,
    )
    .await
    .unwrap();
    assert_eq!(report.imported.len(), 1);
    drop(library);

    let idle_api = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&idle_api)
        .await;
    let scraper = two_chapters();
    let (handle, mut events) = start(
        root.path(),
        config(root.path(), &idle_api, None),
        &scraper,
        spec_without_scout(),
    );
    drain(&mut events).await;
    let outcome = handle.wait().await.unwrap();

    assert_eq!(outcome.chapters_translated, 0);
    assert_eq!(scraper.downloads.load(Ordering::SeqCst), 0);
    // The job fills in what the import could not know.
    let novel = open_library(root.path())
        .novel(&novel_key())
        .unwrap()
        .unwrap();
    assert_eq!(novel.title.as_deref(), Some("偽の小説"));
    assert_eq!(novel.translated_title.as_deref(), Some("Translated"));
}

// ----- Job queue -----

use tsundoku_core::llm::ProblemKind;
use tsundoku_core::progress::Reporter;
use tsundoku_core::queue::{EntryState, JobQueue, QueueEntry, QueueEvent, QueueSetup};

struct QueueHarness {
    queue: JobQueue,
    changes: tokio::sync::mpsc::UnboundedReceiver<QueueEvent>,
}

impl QueueHarness {
    fn open(root: &Path, config: Config, scraper: &FakeScraper) -> Self {
        let (tx, changes) = tokio::sync::mpsc::unbounded_channel();
        let scraper = scraper.clone();
        let setup = QueueSetup {
            path: Some(root.join("queue.json")),
            library: SharedLibrary::new(open_library(root)),
            load_config: Arc::new(move || Ok(config.clone())),
            registry: Arc::new(move |_: &Config| scraper.registry()),
            events: Reporter::from(tx),
        };
        Self {
            queue: JobQueue::open(setup).unwrap(),
            changes,
        }
    }

    /// Waits until the entries satisfy `ready`.
    async fn until(&mut self, ready: impl Fn(&[QueueEntry]) -> bool) -> Vec<QueueEntry> {
        loop {
            let entries = self.queue.entries();
            if ready(&entries) {
                return entries;
            }
            tokio::time::timeout(Duration::from_secs(5), self.changes.recv())
                .await
                .unwrap_or_else(|_| panic!("queue never got there: {entries:#?}"));
        }
    }
}

fn state(entries: &[QueueEntry], index: usize) -> EntryState {
    entries[index].state
}

#[tokio::test]
async fn queue_runs_jobs_one_after_another_and_saves_them() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let mut harness = QueueHarness::open(
        root.path(),
        config(root.path(), &translator, None),
        &two_chapters(),
    );
    harness.queue.enqueue(spec_without_scout());
    harness.queue.enqueue(spec_without_scout());

    let entries = harness
        .until(|entries| entries.iter().all(|entry| entry.state == EntryState::Done))
        .await;
    assert_eq!(entries[0].chapters_translated, 2);
    // The second job found everything already done.
    assert_eq!(entries[1].chapters_translated, 0);
    assert_eq!(entries[0].title.as_deref(), Some("偽の小説"));

    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.path().join("queue.json")).unwrap())
            .unwrap();
    assert_eq!(saved["entries"][1]["state"], "done");
}

#[tokio::test]
async fn held_entries_wait_and_cancel_moves_on() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let mut scraper = two_chapters();
    scraper.hang_chapter = Some(1);
    let mut harness = QueueHarness::open(
        root.path(),
        config(root.path(), &translator, None),
        &scraper,
    );

    let hanging = harness.queue.enqueue(spec_without_scout());
    let mut second_only = spec_without_scout();
    second_only.start = Some(2);
    let held = harness.queue.enqueue(second_only);
    harness.queue.pause(held);

    harness
        .until(|entries| entries[0].status.activity == "Downloading chapter 1")
        .await;
    harness.queue.cancel(hanging);
    let entries = harness
        .until(|entries| state(entries, 0) == EntryState::Cancelled)
        .await;
    assert_eq!(state(&entries, 1), EntryState::Held);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(state(&harness.queue.entries(), 1), EntryState::Held);

    harness.queue.resume(held);
    let entries = harness
        .until(|entries| state(entries, 1) == EntryState::Done)
        .await;
    assert_eq!(entries[1].chapters_translated, 1);

    harness.queue.clear_finished();
    assert!(harness.queue.entries().is_empty());
}

#[tokio::test]
async fn reopened_queue_restarts_running_jobs_and_keeps_paused_ones_held() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    std::fs::write(
        root.path().join("queue.json"),
        format!(
            r#"{{"next_id": 2, "entries": [
                {{"id": 1, "spec": {{"url": "{NOVEL_URL}", "scout": {{"enabled": false}}}}, "state": "running"}},
                {{"id": 2, "spec": {{"url": "{NOVEL_URL}"}}, "state": "paused"}}
            ]}}"#
        ),
    )
    .unwrap();

    let mut harness = QueueHarness::open(
        root.path(),
        config(root.path(), &translator, None),
        &two_chapters(),
    );
    let entries = harness
        .until(|entries| state(entries, 0) == EntryState::Done)
        .await;
    assert_eq!(state(&entries, 1), EntryState::Held);
    let id = harness.queue.enqueue(spec_without_scout());
    assert_eq!(id.0, 3);
}

#[tokio::test]
async fn queue_reports_failures_and_retries() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let mut scraper = two_chapters();
    scraper.fail_chapter = Some(2);
    let mut harness = QueueHarness::open(
        root.path(),
        config(root.path(), &translator, None),
        &scraper,
    );

    let id = harness.queue.enqueue(spec_without_scout());
    let entries = harness
        .until(|entries| state(entries, 0) == EntryState::Failed)
        .await;
    let error = entries[0].error.as_deref().unwrap();
    assert!(
        error.starts_with("Failed to download chapter 2: "),
        "{error}"
    );

    harness.queue.retry(id);
    harness
        .until(|entries| state(entries, 0) == EntryState::Failed)
        .await;
    assert_eq!(scraper.downloads.load(Ordering::SeqCst), 3);
}

/// Streams `text` as a chat completion.
fn streamed(text: &str) -> ResponseTemplate {
    let chunk = serde_json::json!({ "choices": [{ "delta": { "content": text }, "index": 0 }] });
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

/// Answers "Translated", except that it refuses the first request for chapter 2's text.
struct RefusesOnce(std::sync::atomic::AtomicBool);

impl wiremock::Respond for RefusesOnce {
    fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
        let body = String::from_utf8_lossy(&request.body);
        if body.contains("止まった") && !self.0.swap(true, Ordering::SeqCst) {
            streamed("I'm sorry, I can't help with that.")
        } else {
            streamed("Translated")
        }
    }
}

#[tokio::test]
async fn queue_counts_problems_and_keeps_the_translated_title() {
    let root = tempfile::tempdir().unwrap();
    let translator = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(RefusesOnce(Default::default()))
        .mount(&translator)
        .await;
    let mut harness = QueueHarness::open(
        root.path(),
        config(root.path(), &translator, None),
        &two_chapters(),
    );
    let id = harness.queue.enqueue(spec_without_scout());

    let entries = harness
        .until(|entries| state(entries, 0) == EntryState::Done)
        .await;
    assert_eq!(entries[0].translated_title.as_deref(), Some("Translated"));
    assert_eq!(
        entries[0].problems,
        // Chapter 2 was refused; chapter 1's reply lost its paragraph markers.
        [(ProblemKind::Refusal, 1), (ProblemKind::LostMarkers, 1)]
            .into_iter()
            .collect()
    );
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.path().join("queue.json")).unwrap())
            .unwrap();
    assert_eq!(saved["entries"][0]["problems"]["refusal"], 1);
    assert_eq!(saved["entries"][0]["translated_title"], "Translated");

    // Retrying starts the count again.
    harness.queue.retry(id);
    let entries = harness
        .until(|entries| state(entries, 0) == EntryState::Done)
        .await;
    assert!(entries[0].problems.is_empty());
}

#[tokio::test]
async fn queue_waits_for_name_review() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scout = scout_api().await;
    let mut harness = QueueHarness::open(
        root.path(),
        config(root.path(), &translator, Some(&scout)),
        &two_chapters(),
    );
    let id = harness.queue.enqueue(JobSpec::new(NOVEL_URL));

    let entries = harness
        .until(|entries| state(entries, 0) == EntryState::NeedsReview)
        .await;
    let file = entries[0].status.review_file.clone().unwrap();
    let review =
        job::review::ReviewFile::from_json(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(review.names["太郎"].english.as_deref(), Some("Taro"));

    harness.queue.complete_review(id);
    harness
        .until(|entries| state(entries, 0) == EntryState::Done)
        .await;
}

#[tokio::test]
async fn an_unfinished_review_is_asked_for_again_when_the_job_runs_again() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scout = scout_api().await;
    let config = config(root.path(), &translator, Some(&scout));
    let mut harness = QueueHarness::open(root.path(), config.clone(), &two_chapters());
    let id = harness.queue.enqueue(JobSpec::new(NOVEL_URL));
    harness
        .until(|entries| state(entries, 0) == EntryState::NeedsReview)
        .await;

    // Stopped mid-review, then run again: every chapter is scouted by now.
    harness.queue.cancel(id);
    harness
        .until(|entries| state(entries, 0) == EntryState::Cancelled)
        .await;
    harness.queue.retry(id);
    harness
        .until(|entries| state(entries, 0) == EntryState::NeedsReview)
        .await;
    assert_eq!(harness.queue.entries()[0].chapters_translated, 0);

    // The same after the app is closed while waiting: the reopened queue runs it again.
    drop(harness);
    let mut harness = QueueHarness::open(root.path(), config, &two_chapters());
    harness
        .until(|entries| state(entries, 0) == EntryState::NeedsReview)
        .await;

    harness.queue.complete_review(id);
    let entries = harness
        .until(|entries| state(entries, 0) == EntryState::Done)
        .await;
    assert_eq!(entries[0].chapters_translated, 2);

    // Once accepted, a later run with nothing new to scout goes straight on.
    harness.queue.retry(id);
    harness
        .until(|entries| state(entries, 0) == EntryState::Done)
        .await;
}

// ----- Just-in-time translation -----

use tsundoku_core::config::TranslationMode;

fn three_chapters() -> FakeScraper {
    FakeScraper::with_chapters(vec![
        ("第一章", "太郎は走った。"),
        ("第二章", "太郎は止まった。"),
        ("第三章", "太郎は寝た。"),
    ])
}

fn jit_spec() -> JobSpec {
    let mut spec = JobSpec::new(NOVEL_URL);
    spec.mode = TranslationMode::Jit;
    spec
}

/// Chapters with a translation, and chapters scouted for names.
fn progress(root: &Path) -> (Vec<u32>, Vec<u32>) {
    let library = open_library(root);
    let translated = library
        .chapters(&novel_key())
        .unwrap()
        .into_iter()
        .filter(|chapter| chapter.translations > 0)
        .map(|chapter| chapter.number)
        .collect();
    let scouted = library.scout_coverage(&novel_key()).unwrap();
    (translated, scouted.into_iter().collect())
}

#[tokio::test]
async fn jit_downloads_everything_but_scouts_and_translates_only_the_first_chapter() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scout = scout_api().await;
    let scraper = three_chapters();
    let config = config(root.path(), &translator, Some(&scout));

    // The spec still asks for a review; just in time never stops for one.
    let spec = jit_spec();
    assert!(spec.scout.review);
    let (handle, mut events) = start(root.path(), config.clone(), &scraper, spec);
    let events = tokio::time::timeout(Duration::from_secs(10), drain(&mut events))
        .await
        .expect("the job must not wait for a name review");
    let outcome = handle.wait().await.unwrap();

    assert_eq!(
        (outcome.chapters_downloaded, outcome.chapters_translated),
        (3, 1)
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, JobEvent::NameReviewRequested { .. }))
    );
    assert!(events.iter().any(|event| matches!(
        event,
        JobEvent::ChaptersLeftForLater { chapters } if chapters == &[2, 3]
    )));
    assert_eq!(progress(root.path()), (vec![1], vec![1]));
    let names = open_library(root.path())
        .name_mapping(&novel_key())
        .unwrap();
    assert_eq!(names["太郎"].english, "Taro");

    // Running it again, to get new chapters say, translates nothing more.
    let (handle, mut events) = start(root.path(), config, &scraper, jit_spec());
    drain(&mut events).await;
    assert_eq!(handle.wait().await.unwrap().chapters_translated, 0);
    assert_eq!(scraper.downloads.load(Ordering::SeqCst), 3);
    assert_eq!(progress(root.path()), (vec![1], vec![1]));
}

#[tokio::test]
async fn the_next_chapter_is_queued_once_and_translated_without_review() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let scout = scout_api().await;
    let mut harness = QueueHarness::open(
        root.path(),
        config(root.path(), &translator, Some(&scout)),
        &three_chapters(),
    );
    harness.queue.enqueue(jit_spec());
    // The first job covers chapter 1 and no other.
    let first = &harness.queue.entries()[0];
    assert!(first.is_for("fake://novel/n1/") && !first.is_for("fake://novel/n2"));
    assert!(first.spec.may_translate(1) && !first.spec.may_translate(2));
    harness
        .until(|entries| state(entries, 0) == EntryState::Done)
        .await;

    let next = || JobSpec::next_chapter(NOVEL_URL, 2);
    assert!(harness.queue.ensure_chapter(NOVEL_URL, 2, next()));
    assert!(!harness.queue.ensure_chapter(NOVEL_URL, 2, next()));
    let entries = harness
        .until(|entries| state(entries, 1) == EntryState::Done)
        .await;
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].chapters_translated, 1);
    assert_eq!(progress(root.path()), (vec![1, 2], vec![1, 2]));
}

#[tokio::test]
async fn the_next_chapter_is_tried_again_after_failing_but_not_after_a_cancel() {
    let root = tempfile::tempdir().unwrap();
    let translator = translation_api().await;
    let mut scraper = three_chapters();
    scraper.fail_chapter = Some(2);
    let mut harness = QueueHarness::open(
        root.path(),
        config(root.path(), &translator, None),
        &scraper,
    );
    let next = || {
        let mut spec = JobSpec::next_chapter(NOVEL_URL, 2);
        spec.scout.enabled = false;
        spec
    };
    assert!(harness.queue.ensure_chapter(NOVEL_URL, 2, next()));
    harness
        .until(|entries| state(entries, 0) == EntryState::Failed)
        .await;

    // A failed try runs again in place, rather than piling up.
    assert!(harness.queue.ensure_chapter(NOVEL_URL, 2, next()));
    let entries = harness
        .until(|entries| state(entries, 0) == EntryState::Failed)
        .await;
    assert_eq!(entries.len(), 1);
    assert_eq!(scraper.downloads.load(Ordering::SeqCst), 2);

    // The user put this chapter on hold, then cancelled it: leave it alone both times.
    let mut third = next();
    (third.start, third.end) = (Some(3), Some(3));
    // Nothing is awaited between these, so the queue cannot start the job yet.
    let id = harness.queue.enqueue(third.clone());
    harness.queue.pause(id);
    assert!(!harness.queue.ensure_chapter(NOVEL_URL, 3, third.clone()));
    assert!(!harness.queue.entries()[1].is_under_way());
    harness.queue.cancel(id);
    assert!(!harness.queue.ensure_chapter(NOVEL_URL, 3, third));
    assert_eq!(harness.queue.entries().len(), 2);
}

#[tokio::test]
async fn jobs_queued_before_jit_existed_still_translate_everything() {
    let spec: JobSpec = serde_json::from_str(&format!(r#"{{"url": "{NOVEL_URL}"}}"#)).unwrap();
    assert_eq!(spec.mode, TranslationMode::All);
    assert!(spec.may_translate(40));
}
