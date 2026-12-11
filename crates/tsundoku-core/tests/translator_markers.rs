//! Paragraph-marker translation against a mock streaming API.

use tsundoku_core::config::{ApiConfig, TranslationConfig};
use tsundoku_core::translator::{TranslationEvent, Translator};
use tsundoku_core::{ProgressInfo, progress::Reporter};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// Answers with a streamed rewrite of the last user message, line by line.
struct Rewriter(fn(&str) -> String);

impl Respond for Rewriter {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        let user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|message| message["role"] == "user")
            .unwrap()["content"]
            .as_str()
            .unwrap();
        let reply = (self.0)(user);
        let chunk =
            serde_json::json!({ "choices": [{ "delta": { "content": reply }, "index": 0 }] });
        ResponseTemplate::new(200).set_body_raw(
            format!("data: {chunk}\n\ndata: [DONE]\n\n"),
            "text/event-stream",
        )
    }
}

/// Keeps markers, replacing each line's text with "EN".
fn keep_markers(user: &str) -> String {
    user.lines()
        .map(|line| {
            let marker_end = line.find('⟫').map_or(0, |i| i + '⟫'.len_utf8());
            format!("{} EN", &line[..marker_end])
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Drops every marker, merging the chunk into one paragraph.
fn drop_markers(user: &str) -> String {
    format!("{} lines merged", user.lines().count())
}

async fn translator(
    rewrite: fn(&str) -> String,
    markers: bool,
    chunk_size: usize,
) -> (Translator, MockServer) {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::method("POST"))
        .respond_with(Rewriter(rewrite))
        .mount(&server)
        .await;
    let translator = Translator::new(
        ApiConfig {
            key: "test".into(),
            base_url: server.uri(),
            model: "test-model".into(),
        },
        TranslationConfig {
            chunk_size_chars: chunk_size,
            retries: 1,
            delay_between_requests_sec: 0.0,
            paragraph_markers: markers,
            ..TranslationConfig::default()
        },
        "title prompt".into(),
        "content prompt".into(),
    );
    (translator, server)
}

const SOURCE: [&str; 5] = ["一行目", "", "三行目", "四行目", ""];

#[tokio::test]
async fn kept_markers_align_each_paragraph_to_its_line() {
    let (translator, server) = translator(keep_markers, true, 4000).await;
    let translated = translator.translate_content(&SOURCE, None).await.unwrap();

    assert_eq!(translated.paragraphs, vec!["EN", "EN", "EN"]);
    let sources: Vec<_> = translated
        .alignment
        .iter()
        .map(|s| s.source.clone())
        .collect();
    assert_eq!(sources, vec![0..1, 2..3, 3..4]);

    let request: serde_json::Value =
        serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
    assert!(
        request["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("⟪12⟫")
    );
    assert_eq!(
        request["messages"][1]["content"],
        "⟪1⟫ 一行目\n⟪3⟫ 三行目\n⟪4⟫ 四行目"
    );
}

#[tokio::test]
async fn dropped_markers_fall_back_to_chunk_alignment_with_a_notice() {
    // Each marked line is 17-18 bytes, so chunks are [line 0, line 2] and [line 3].
    let (translator, _server) = translator(drop_markers, true, 36).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let progress = ProgressInfo {
        chapter: 1,
        worker: 1,
        reporter: Reporter::from(tx),
    };
    let translated = translator
        .translate_content(&SOURCE, Some(&progress))
        .await
        .unwrap();

    assert_eq!(
        translated.paragraphs,
        vec!["2 lines merged", "1 lines merged"]
    );
    let sources: Vec<_> = translated
        .alignment
        .iter()
        .map(|s| s.source.clone())
        .collect();
    assert_eq!(sources, vec![0..3, 3..4]);

    let mut notices = 0;
    while let Ok(event) = rx.try_recv() {
        if let TranslationEvent::Notice(notice) = event {
            assert!(notice.message.contains("paragraph markers"));
            notices += 1;
        }
    }
    assert_eq!(notices, 2);
}

#[tokio::test]
async fn markers_off_sends_plain_lines_and_aligns_chunks() {
    let (translator, server) = translator(drop_markers, false, 4000).await;
    let translated = translator.translate_content(&SOURCE, None).await.unwrap();

    assert_eq!(translated.paragraphs, vec!["3 lines merged"]);
    assert_eq!(translated.alignment[0].source, 0..4);
    let request: serde_json::Value =
        serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
    assert_eq!(request["messages"][0]["content"], "content prompt");
    assert_eq!(request["messages"][1]["content"], "一行目\n三行目\n四行目");
    assert_ne!(translator.prompt_hash(), {
        let (marked, _server) = self::translator(drop_markers, true, 4000).await;
        marked.prompt_hash()
    });
}
