//! Installs a dictionary made of a few real JMdict entries, and looks words up in it.

use std::path::Path;
use tsundoku_dict::{DictError, Dictionary, Found, Language, Progress, install};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

const SAMPLE: &[u8] = include_bytes!("data/jmdict.xml");

async fn serve(body: &[u8]) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
        .mount(&server)
        .await;
    server
}

async fn installed(dir: &Path) -> Dictionary {
    let server = serve(SAMPLE).await;
    let path = dir.join("dictionaries/ja.sqlite3");
    install(Language::Japanese, &server.uri(), &path, |_| {})
        .await
        .unwrap();
    Dictionary::open(&path, Language::Japanese).unwrap()
}

/// What is found at the `|` in `text`: the matched text and the entries.
fn at(dictionary: &Dictionary, text: &str) -> Option<(String, Vec<Found>)> {
    let (before, after) = text.split_once('|').unwrap();
    let text = format!("{before}{after}");
    let offset = before.encode_utf16().count();
    let lookup = dictionary.lookup(&text, offset).unwrap()?;
    let units: Vec<u16> = text.encode_utf16().collect();
    let matched = String::from_utf16(&units[lookup.start..lookup.start + lookup.length]).unwrap();
    Some((matched, lookup.found))
}

#[tokio::test]
async fn finds_the_longest_word_and_undoes_inflection() {
    let dir = tempfile::tempdir().unwrap();
    let dictionary = installed(dir.path()).await;
    assert_eq!(dictionary.info().source, "JMdict");
    assert_eq!(dictionary.info().date.as_deref(), Some("2026-12-04"));

    let (matched, found) = at(&dictionary, "「|大地、もう帰る支度は出来た？").unwrap();
    assert_eq!(matched, "大地");
    assert_eq!(found[0].headword, "大地");
    assert_eq!(found[0].ruby[0].reading.as_deref(), Some("だいち"));
    assert!(found[0].common);
    assert_eq!(found[0].rank, Some(4500));
    assert_eq!(found[0].meanings[0].parts_of_speech, ["noun"]);
    assert_eq!(found[0].meanings[0].glosses[0], "earth");
    assert!(found[0].meanings[0].example.is_some());

    let (matched, found) = at(&dictionary, "何も|食べなかった。").unwrap();
    assert_eq!(matched, "食べなかった");
    assert_eq!(found[0].headword, "食べる");
    assert_eq!(found[0].inflection.as_deref(), Some("negative · past"));

    // A noun with する, and a verb normally written in kana.
    let (matched, found) = at(&dictionary, "|勉強しました").unwrap();
    assert_eq!(
        (matched.as_str(), found[0].headword.as_str()),
        ("勉強しました", "勉強")
    );
    let (_, found) = at(&dictionary, "支度は|できた").unwrap();
    assert_eq!(found[0].headword, "できる");
    assert_eq!(found[0].also.as_deref(), Some("出来る"));
    let (_, found) = at(&dictionary, "支度は|出来た").unwrap();
    assert_eq!(found[0].headword, "出来る");
}

#[tokio::test]
async fn copes_with_awkward_places() {
    let dir = tempfile::tempdir().unwrap();
    let dictionary = installed(dir.path()).await;
    // The particle comes before the leaf, which is read the same.
    let (_, found) = at(&dictionary, "支度|は出来た").unwrap();
    assert_eq!(found[0].headword, "は");
    assert_eq!(found[0].meanings[0].parts_of_speech, ["particle"]);
    // A person, not the ending of "American".
    let (_, found) = at(&dictionary, "夫となる|人を見た").unwrap();
    assert_eq!(found[0].meanings[0].glosses[0], "person");
    // Pointing at the small ょ means きょう.
    let (matched, found) = at(&dictionary, "き|ょう").unwrap();
    assert_eq!(
        (matched.as_str(), found[0].headword.as_str()),
        ("きょう", "今日")
    );
    // Offsets count UTF-16 units, of which 𠮷 and 😀 have two.
    let (matched, _) = at(&dictionary, "😀𠮷の|テレビ").unwrap();
    assert_eq!(matched, "テレビ");
    for nothing in ["|「大地", "a|bc", "大地|", "|한국어", "|"] {
        assert!(at(&dictionary, nothing).is_none(), "{nothing}");
    }
    assert_eq!(dictionary.lookup("大地", 99).unwrap(), None);
}

#[tokio::test]
async fn a_failed_install_keeps_the_old_dictionary() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dictionaries/ja.sqlite3");
    installed(dir.path()).await;

    for (body, what) in [(&SAMPLE[..5000], "cut short"), (b"oops", "not XML")] {
        let server = serve(body).await;
        let mut steps = Vec::new();
        let result = install(Language::Japanese, &server.uri(), &path, |step| {
            steps.push(step)
        })
        .await;
        assert!(
            matches!(result, Err(DictError::BadData(_))),
            "{what}: {result:?}"
        );
        assert_eq!(steps.last(), Some(&Progress::Building));
    }
    let missing = MockServer::start().await;
    let result = install(Language::Japanese, &missing.uri(), &path, |_| {}).await;
    assert!(matches!(result, Err(DictError::Download(_))));

    Dictionary::open(&path, Language::Japanese).unwrap();
    let left = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
    assert_eq!(left, 1, "only the dictionary");
}
