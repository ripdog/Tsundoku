//! Reading on translates the next chapter, driven through the facade. In its own file
//! because the app's folders can only be set once per process.

use tsundoku_ffi::{AppListener, KeyWrapper, Tsundoku, TsundokuError};
use tsundoku_store::{Library, NewTranslation, NovelKey};

struct Quiet;

impl AppListener for Quiet {
    fn queue_changed(&self) {}
    fn library_changed(&self) {}
    fn sync_changed(&self) {}
    fn settings_changed(&self) {}
}

struct Plain;

impl KeyWrapper for Plain {
    fn wrap(&self, secret: Vec<u8>) -> Result<Vec<u8>, TsundokuError> {
        Ok(secret)
    }
    fn unwrap(&self, wrapped: Vec<u8>) -> Result<Vec<u8>, TsundokuError> {
        Ok(wrapped)
    }
}

fn value(response: String) -> serde_json::Value {
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    assert_eq!(response["ok"], true, "{response}");
    response["value"].clone()
}

#[test]
fn opening_the_last_translated_chapter_queues_the_next() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    // Three chapters, the first translated. No scraper takes the address, so jobs
    // fail at once instead of reaching the network.
    {
        let mut library = Library::open(&data.join("library.sqlite3")).unwrap();
        let novel = NovelKey::new("test", "n1");
        library
            .set_novel_info(&novel, Some("題"), None, Some("test://n1"), None)
            .unwrap();
        for number in 1..=3 {
            let source = library
                .add_source_chapter(&novel, number, "話", None, &format!("本文{number}"))
                .unwrap();
            if number == 1 {
                library
                    .add_translation(NewTranslation {
                        novel: novel.clone(),
                        number,
                        source,
                        title: "One".to_string(),
                        paragraphs: vec!["Text".to_string()],
                        alignment: Vec::new(),
                        model: "m".to_string(),
                        prompt_hash: String::new(),
                        paragraph_markers: true,
                    })
                    .unwrap();
            }
        }
    }
    let app = Tsundoku::new(
        home.path().join("config").display().to_string(),
        data.display().to_string(),
        "Test phone".to_string(),
        Box::new(Quiet),
        Box::new(Plain),
    )
    .unwrap();
    let opened = |number| value(app.chapter_opened("test:n1".into(), number)) == true;
    let set = |path: &str, to: serde_json::Value| {
        let mut config = value(app.settings())["config"].clone();
        *config.pointer_mut(path).unwrap() = to;
        value(app.save_settings(config.to_string()));
    };

    // Just in time is the default, but without an API key a job could only fail.
    assert_eq!(
        value(app.settings())["config"]["translation"]["mode"],
        "jit"
    );
    assert!(!opened(1));
    set("/api/key", "key".into());

    set("/translation/mode", "all".into());
    assert!(!opened(1));
    set("/translation/mode", "jit".into());

    // An untranslated chapter starts nothing; the last translated one does.
    assert!(!opened(2));
    assert_eq!(value(app.jobs()), serde_json::json!([]));
    assert!(opened(1));
    let jobs = value(app.jobs());
    assert_eq!(jobs.as_array().unwrap().len(), 1);
    let spec = &jobs[0]["spec"];
    assert_eq!((&spec["start"], &spec["end"]), (&2.into(), &2.into()));
    assert_eq!(spec["url"], "test://n1");
    assert_eq!(spec["scout"]["review"], false);

    let reader = value(app.reader("test:n1".into(), 1, None, false));
    assert_eq!(
        reader["coming"],
        serde_json::Value::Null,
        "it has one already"
    );
}
