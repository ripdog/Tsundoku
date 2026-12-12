//! Drives the facade the way the Android app does: from plain threads, with JSON.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tsundoku_ffi::{AppListener, KeyWrapper, Tsundoku, TsundokuError};
use tsundoku_relay::Relay;

#[derive(Default)]
struct Counts {
    sync: AtomicUsize,
}

struct Listener(Arc<Counts>);

impl AppListener for Listener {
    fn queue_changed(&self) {}
    fn library_changed(&self) {}
    fn sync_changed(&self) {
        self.0.sync.fetch_add(1, Ordering::Relaxed);
    }
    fn settings_changed(&self) {}
}

/// Stands in for the Android Keystore.
struct Xor;

impl KeyWrapper for Xor {
    fn wrap(&self, secret: Vec<u8>) -> Result<Vec<u8>, TsundokuError> {
        Ok(secret.into_iter().map(|byte| byte ^ 0xa5).collect())
    }
    fn unwrap(&self, wrapped: Vec<u8>) -> Result<Vec<u8>, TsundokuError> {
        self.wrap(wrapped)
    }
}

fn value(response: String) -> serde_json::Value {
    let response: serde_json::Value = serde_json::from_str(&response).unwrap();
    assert_eq!(response["ok"], true, "{response}");
    response["value"].clone()
}

#[test]
fn the_facade_starts_in_its_own_folders_and_joins_a_vault() {
    let home = tempfile::tempdir().unwrap();
    let relay_dir = tempfile::tempdir().unwrap();

    // A relay on its own runtime, as a separate machine would be.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let relay = Arc::new(Relay::open(relay_dir.path()).unwrap());
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let address = listener.local_addr().unwrap().to_string();
    runtime.spawn(Arc::clone(&relay).serve(listener, Arc::new(|_| {})));
    let code = relay.invite(&address, Duration::from_secs(600)).unwrap();

    let counts = Arc::new(Counts::default());
    let app = Tsundoku::new(
        home.path().join("config").display().to_string(),
        home.path().join("data").display().to_string(),
        "Test phone".to_string(),
        Box::new(Listener(Arc::clone(&counts))),
        Box::new(Xor),
    )
    .unwrap();

    // A phone starts with no text-file mirror, and an empty library.
    let settings = value(app.settings());
    assert_eq!(settings["config"]["paths"]["write_text_files"], false);
    assert_eq!(value(app.novels("added".into())), serde_json::json!([]));
    assert_eq!(value(app.sync_status())["configured"], false);

    // Bad input comes back as an error envelope, not a crash.
    let bad: serde_json::Value =
        serde_json::from_str(&app.job_action("explode".into(), 1)).unwrap();
    assert_eq!(bad["ok"], false);

    let joined = value(app.sync_join(code.encode().unwrap().to_string(), String::new()));
    assert_eq!(joined["kind"], "new_vault");
    assert_eq!(joined["done"], true);
    let status = value(app.sync_status());
    assert_eq!(status["keys"], "wrapped");
    assert_eq!(status["device_name"], "Test phone");
    assert!(home.path().join("config/sync-secrets.wrapped").exists());
    assert!(!home.path().join("config/sync-secrets.cbor").exists());

    let devices = value(app.sync_devices());
    assert_eq!(devices.as_array().unwrap().len(), 1);
    let pairing = value(app.sync_pairing_code());
    assert!(pairing["code"].as_str().unwrap().starts_with("tsundoku1-"));

    // Cookies from a WebView login land where the scrapers look.
    value(app.save_login_cookies("pixiv".into(), "pixiv.net".into(), "PHPSESSID=1_a".into()));
    assert!(home.path().join("config/pixiv-cookies.txt").exists());

    value(app.sync_leave());
    assert_eq!(value(app.sync_status())["configured"], false);
    assert!(counts.sync.load(Ordering::Relaxed) > 0);
}
