//! Devices syncing through a real relay over TLS, all in one process.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tsundoku_relay::Relay;
use tsundoku_store::{Library, NewTranslation, NovelKey, ReadingPosition, Segment, SharedLibrary};
use tsundoku_sync::client::{Auth, Connection};
use tsundoku_sync::protocol::SealedOp;
use tsundoku_sync::setup;
use tsundoku_sync::{
    Fingerprint, Identity, JoinCode, JoinKind, Joining, SettingsBridge, SyncError, SyncEvent,
    Syncer, Vault, VaultKey, sync_once,
};

/// A distinctive original text, to check the relay never stores it in the clear.
const SECRET_TEXT: &str = "誰にも読まれてはいけない本文";
/// A recovery passphrase strong enough to be accepted.
const STRONG_PASSPHRASE: &str = "vellum otter quarry nimbus fjord saffron";

struct TestRelay {
    relay: Arc<Relay>,
    address: String,
    dir: tempfile::TempDir,
}

async fn start_relay() -> TestRelay {
    let dir = tempfile::tempdir().unwrap();
    let relay = Arc::new(Relay::open(dir.path()).unwrap());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let log: tsundoku_relay::Log = Arc::new(|_| {});
    tokio::spawn(Arc::clone(&relay).serve(listener, log));
    TestRelay {
        relay,
        address,
        dir,
    }
}

impl TestRelay {
    fn setup_code(&self) -> JoinCode {
        self.relay
            .invite(&self.address, Duration::from_secs(600))
            .unwrap()
    }
}

/// Settings held in memory, standing in for a config file.
#[derive(Default)]
struct MemorySettings(Mutex<BTreeMap<String, Value>>);

impl MemorySettings {
    fn with(pairs: &[(&str, Value)]) -> Arc<Self> {
        Arc::new(Self(Mutex::new(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )))
    }
    fn get(&self, key: &str) -> Value {
        self.0
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .unwrap_or(Value::Null)
    }
    fn set(&self, key: &str, value: Value) {
        self.0.lock().unwrap().insert(key.to_string(), value);
    }
}

impl SettingsBridge for MemorySettings {
    fn local(&self) -> Result<BTreeMap<String, Value>, String> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn apply(&self, merged: &BTreeMap<String, Value>) -> Result<bool, String> {
        let mut mine = self.0.lock().unwrap();
        let mut changed = false;
        for (key, value) in merged {
            if mine.get(key) != Some(value) {
                mine.insert(key.clone(), value.clone());
                changed = true;
            }
        }
        Ok(changed)
    }
}

struct Device {
    vault: Arc<Vault>,
    library: SharedLibrary,
    settings: Arc<MemorySettings>,
}

impl Device {
    async fn sync(&self) -> tsundoku_sync::SyncReport {
        let mut connection = Connection::connect(
            &self.vault.membership.relay,
            &self.vault.membership.relay_fingerprint,
            Auth::Device(&self.vault.identity),
        )
        .await
        .unwrap();
        sync_once(
            &mut connection,
            &self.vault.key,
            &self.library,
            Some(self.settings.as_ref() as &dyn SettingsBridge),
        )
        .await
        .unwrap()
    }
}

async fn join(code: &JoinCode, name: &str, settings: Arc<MemorySettings>) -> Device {
    let mut joining = Joining::start(code, name).await.unwrap();
    let vault = joining.finish(None).await.unwrap();
    Device {
        vault: Arc::new(vault),
        library: SharedLibrary::new(Library::open_in_memory().unwrap()),
        settings,
    }
}

fn novel() -> NovelKey {
    NovelKey::new("syosetu", "n1")
}

fn write_chapter(library: &mut Library) {
    library
        .set_novel_info(
            &novel(),
            Some("無職転生"),
            Some("Jobless"),
            Some("https://x/n1"),
            None,
        )
        .unwrap();
    let source = library
        .add_source_chapter(&novel(), 1, "第一話", None, SECRET_TEXT)
        .unwrap();
    library
        .add_translation(NewTranslation {
            novel: novel(),
            number: 1,
            source,
            title: "Chapter One".to_string(),
            paragraphs: vec!["A text nobody may read".to_string()],
            alignment: vec![Segment {
                source: 0..1,
                target: 0..1,
            }],
            model: "model-a".to_string(),
            prompt_hash: "p".to_string(),
            paragraph_markers: true,
        })
        .unwrap();
}

#[tokio::test]
async fn devices_sync_through_the_relay() {
    let relay = start_relay().await;

    // The first device creates the vault from the relay's setup code.
    let setup_code = relay.setup_code();
    let mut joining = Joining::start(&setup_code, "laptop").await.unwrap();
    assert_eq!(joining.kind(), JoinKind::NewVault);
    let a = Device {
        vault: Arc::new(joining.finish(None).await.unwrap()),
        library: SharedLibrary::new(Library::open_in_memory().unwrap()),
        settings: MemorySettings::with(&[
            ("api.model", json!("model-a")),
            ("api.key", json!("sk-a")),
        ]),
    };
    a.library.blocking(write_chapter);
    a.library.blocking(|library| {
        library
            .set_reading_position(
                &novel(),
                ReadingPosition {
                    number: 1,
                    paragraph: 0,
                    fraction: 0.5,
                },
            )
            .unwrap()
    });
    let report = a.sync().await;
    assert!(report.pushed > 0);
    assert_eq!(
        report.blobs_sent, 2,
        "the source text and the translated paragraphs"
    );

    // A setup code works once.
    let reused = Joining::start(&setup_code, "again").await;
    assert!(
        matches!(reused, Err(SyncError::Refused(_))),
        "{:?}",
        reused.err()
    );

    // A second device pairs from the first, and adopts the vault's settings.
    let (pairing, _expires) = setup::pairing_code(&a.vault).await.unwrap();
    let pairing = JoinCode::decode(&pairing.encode().unwrap()).unwrap();
    let b = join(
        &pairing,
        "phone",
        MemorySettings::with(&[
            ("api.model", json!("default-model")),
            ("api.key", Value::Null),
        ]),
    )
    .await;
    assert_eq!(b.vault.key.id(), a.vault.key.id());
    let report = b.sync().await;
    assert!(report.applied > 0);
    assert!(report.settings_changed);
    assert_eq!(b.settings.get("api.model"), json!("model-a"));
    assert_eq!(b.settings.get("api.key"), json!("sk-a"));
    b.library.blocking(|library| {
        let stored = library.novel(&novel()).unwrap().unwrap();
        assert_eq!(stored.translated_title.as_deref(), Some("Jobless"));
        let translation = library.current_translation(&novel(), 1).unwrap().unwrap();
        assert_eq!(translation.paragraphs, vec!["A text nobody may read"]);
        let source = library.source_chapter(&novel(), 1).unwrap().unwrap();
        assert_eq!(source.text, SECRET_TEXT);
        assert_eq!(
            library
                .reading_position(&novel())
                .unwrap()
                .unwrap()
                .fraction,
            0.5
        );
    });

    // Changes flow back: reading position and a settings edit on the second device.
    b.library.blocking(|library| {
        library
            .set_reading_position(
                &novel(),
                ReadingPosition {
                    number: 1,
                    paragraph: 0,
                    fraction: 0.9,
                },
            )
            .unwrap()
    });
    b.settings.set("api.model", json!("model-b"));
    b.sync().await;
    let report = a.sync().await;
    assert!(report.applied > 0 && report.settings_changed);
    assert_eq!(a.settings.get("api.model"), json!("model-b"));
    a.library.blocking(|library| {
        assert_eq!(
            library
                .reading_position(&novel())
                .unwrap()
                .unwrap()
                .fraction,
            0.9
        );
    });

    // Nothing more to do: a quiet round changes nothing.
    let quiet = a.sync().await;
    assert_eq!(quiet.applied, 0);
    assert!(!quiet.settings_changed);

    // The relay holds only ciphertext.
    let database = std::fs::read(relay.dir.path().join("relay.sqlite3")).unwrap();
    let wal = std::fs::read(relay.dir.path().join("relay.sqlite3-wal")).unwrap_or_default();
    for haystack in [&database, &wal] {
        for needle in [
            SECRET_TEXT.as_bytes(),
            b"nobody may read",
            b"sk-a",
            b"model-b",
            b"syosetu",
        ] {
            assert!(
                !haystack
                    .windows(needle.len())
                    .any(|window| window == needle),
                "relay stored plaintext {:?}",
                String::from_utf8_lossy(needle)
            );
        }
    }

    // Removing a device locks it out.
    setup::remove_device(&a.vault, b.vault.membership.device)
        .await
        .unwrap();
    let removed = Connection::connect(
        &relay.address,
        &b.vault.membership.relay_fingerprint,
        Auth::Device(&b.vault.identity),
    )
    .await;
    assert!(matches!(removed, Err(SyncError::Refused(_))));
    let names: Vec<String> = setup::devices(&a.vault)
        .await
        .unwrap()
        .into_iter()
        .map(|device| device.name)
        .collect();
    assert_eq!(names, vec!["laptop"]);
}

#[tokio::test]
async fn a_lost_vault_is_recovered_with_the_passphrase() {
    let relay = start_relay().await;
    let a = join(&relay.setup_code(), "laptop", MemorySettings::with(&[])).await;
    a.library.blocking(write_chapter);
    a.sync().await;
    for weak in ["short", "a long recovery passphrase"] {
        assert!(
            setup::set_recovery_passphrase(&a.vault, weak)
                .await
                .is_err(),
            "{weak} is refused"
        );
    }
    setup::set_recovery_passphrase(&a.vault, STRONG_PASSPHRASE)
        .await
        .unwrap();

    // Every device lost: a new setup code from the relay, plus the passphrase.
    let mut joining = Joining::start(&relay.setup_code(), "new laptop")
        .await
        .unwrap();
    assert_eq!(joining.kind(), JoinKind::NeedsRecovery);
    assert!(matches!(
        joining.finish(Some("the wrong passphrase")).await,
        Err(SyncError::WrongPassphrase)
    ));
    let vault = joining.finish(Some(STRONG_PASSPHRASE)).await.unwrap();
    assert_eq!(vault.key.id(), a.vault.key.id());
    let c = Device {
        vault: Arc::new(vault),
        library: SharedLibrary::new(Library::open_in_memory().unwrap()),
        settings: MemorySettings::with(&[]),
    };
    c.sync().await;
    c.library.blocking(|library| {
        assert_eq!(
            library.source_chapter(&novel(), 1).unwrap().unwrap().text,
            SECRET_TEXT
        );
    });
}

#[tokio::test]
async fn devices_refuse_an_impostor_relay() {
    let relay = start_relay().await;
    let mut code = relay.setup_code();
    code.relay_fingerprint = Fingerprint([0; 32]);
    assert!(matches!(
        Joining::start(&code, "laptop").await,
        Err(SyncError::WrongRelay)
    ));

    // An identity that never enrolled is refused.
    let stranger = Identity::generate().unwrap();
    let result = Connection::connect(
        &relay.address,
        &relay.relay.fingerprint(),
        Auth::Device(&stranger),
    )
    .await;
    assert!(matches!(result, Err(SyncError::Refused(_))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn background_syncers_deliver_changes_within_seconds() {
    let relay = start_relay().await;
    let a = join(&relay.setup_code(), "laptop", MemorySettings::with(&[])).await;
    let (pairing, _) = setup::pairing_code(&a.vault).await.unwrap();
    let b = join(&pairing, "phone", MemorySettings::with(&[])).await;

    let (sender, mut received) = tokio::sync::mpsc::unbounded_channel();
    let listener: tsundoku_sync::engine::SyncListener = Arc::new(move |event| {
        if let SyncEvent::Changed(report) = event {
            let _ = sender.send(report);
        }
    });
    let _a_syncer = Syncer::start(
        Arc::clone(&a.vault),
        a.library.clone(),
        None,
        Arc::new(|_| {}),
    );
    let _b_syncer = Syncer::start(Arc::clone(&b.vault), b.library.clone(), None, listener);
    tokio::time::sleep(Duration::from_millis(500)).await;

    // A change on one device reaches the other without anyone asking.
    a.library.blocking(write_chapter);
    let report = tokio::time::timeout(Duration::from_secs(15), received.recv())
        .await
        .expect("the change arrived in time")
        .unwrap();
    assert!(report.applied > 0);
    b.library.blocking(|library| {
        assert!(library.novel(&novel()).unwrap().is_some());
    });
}

/// Enrols a fresh identity with `code`'s ticket, as someone holding only a setup code.
async fn enrol_with(code: &JoinCode, identity: &Identity) -> Connection {
    Connection::connect(
        &code.relay,
        &code.relay_fingerprint,
        Auth::Enrol {
            identity,
            name: "stranger",
            ticket: code.ticket,
        },
    )
    .await
    .unwrap()
}

fn refused<T: std::fmt::Debug>(result: Result<T, SyncError>) -> bool {
    matches!(result, Err(SyncError::Refused(_)))
}

#[tokio::test]
async fn a_setup_code_without_the_vault_key_grants_no_access() {
    let relay = start_relay().await;
    let a = join(&relay.setup_code(), "laptop", MemorySettings::with(&[])).await;
    a.library.blocking(write_chapter);
    a.sync().await;
    setup::set_recovery_passphrase(&a.vault, STRONG_PASSPHRASE)
        .await
        .unwrap();

    // Someone with a leaked setup code enrols, but cannot show they hold the vault key.
    let stranger = Identity::generate().unwrap();
    let mut connection = enrol_with(&relay.setup_code(), &stranger).await;
    assert!(!connection.welcome().member);
    assert!(refused(connection.pull_ops(0, 10).await));
    assert!(refused(
        connection
            .push_ops(vec![SealedOp {
                device: "victim".to_string(),
                seq: 1,
                data: vec![0; 64],
            }])
            .await
    ));
    assert!(refused(connection.get_blobs(vec![]).await));
    assert!(refused(connection.missing_blobs(vec![]).await));
    assert!(refused(connection.put_blobs(vec![]).await));
    assert!(refused(connection.devices().await));
    assert!(refused(connection.create_invite().await));
    assert!(refused(connection.set_recovery(vec![1, 2, 3]).await));
    assert!(refused(
        connection.remove_device(a.vault.membership.device).await
    ));
    // Claiming the relay for another vault, or proving with another key, fails too.
    let other = VaultKey::generate().unwrap();
    assert!(refused(connection.claim_vault(&other).await));
    assert!(refused(connection.prove_vault(&other).await));
    // What it may do is fetch the recovery data, which only the passphrase opens.
    assert!(connection.recovery().await.unwrap().is_some());
    assert!(!connection.welcome().member);

    // The stranger never shows up as a device, and the vault still syncs.
    let names: Vec<String> = setup::devices(&a.vault)
        .await
        .unwrap()
        .into_iter()
        .map(|device| device.name)
        .collect();
    assert_eq!(names, vec!["laptop"]);
    let (pairing, _) = setup::pairing_code(&a.vault).await.unwrap();
    let b = join(&pairing, "phone", MemorySettings::with(&[])).await;
    let report = b.sync().await;
    assert!(report.applied > 0);
    assert_eq!(report.rejected, 0);
}

#[tokio::test]
async fn a_device_with_the_vault_key_becomes_a_member_by_proving_it() {
    let relay = start_relay().await;
    let a = join(&relay.setup_code(), "laptop", MemorySettings::with(&[])).await;

    // A setup code plus the vault key (as recovery would give it) is enough.
    let newcomer = Identity::generate().unwrap();
    let mut connection = enrol_with(&relay.setup_code(), &newcomer).await;
    assert!(!connection.welcome().member);
    connection.join_vault(&a.vault.key).await.unwrap();
    assert!(connection.welcome().member);
    connection.pull_ops(0, 10).await.unwrap();

    // Membership lasts: the next session starts as a member.
    let again = Connection::connect(
        &relay.address,
        &relay.relay.fingerprint(),
        Auth::Device(&newcomer),
    )
    .await
    .unwrap();
    assert!(again.welcome().member);
}

#[tokio::test]
async fn ops_that_fail_authentication_are_skipped_not_fatal() {
    let relay = start_relay().await;
    let a = join(&relay.setup_code(), "laptop", MemorySettings::with(&[])).await;
    a.library.blocking(write_chapter);
    a.sync().await;

    // Something other than a vault device puts ops on the relay (here, straight into
    // its database): one sealed with another key, one that is plain junk.
    let other = VaultKey::generate().unwrap();
    {
        let mut store =
            tsundoku_relay::store::Store::open(&relay.dir.path().join("relay.sqlite3")).unwrap();
        store
            .push_ops(&[
                SealedOp {
                    device: "intruder".to_string(),
                    seq: 1,
                    data: other.seal(b"op", b"{}").unwrap(),
                },
                SealedOp {
                    device: "intruder".to_string(),
                    seq: 2,
                    data: vec![1; 80],
                },
            ])
            .unwrap();
    }

    let (pairing, _) = setup::pairing_code(&a.vault).await.unwrap();
    let b = join(&pairing, "phone", MemorySettings::with(&[])).await;
    let report = b.sync().await;
    assert_eq!(report.rejected, 2);
    assert!(report.applied > 0);
    assert!(report.rejected_warning().is_some());
    b.library.blocking(|library| {
        assert!(library.novel(&novel()).unwrap().is_some());
    });

    // Later changes still arrive; the skipped ops are not read again.
    a.library.blocking(|library| {
        library
            .set_novel_info(
                &novel(),
                Some("無職転生"),
                Some("Jobless Reincarnation"),
                None,
                None,
            )
            .unwrap();
    });
    a.sync().await;
    let report = b.sync().await;
    assert_eq!(report.rejected, 0);
    assert!(report.applied > 0);
}

#[tokio::test]
async fn oversized_frames_before_authentication_are_refused() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let relay = start_relay().await;
    let tcp = tokio::net::TcpStream::connect(&relay.address)
        .await
        .unwrap();
    let name = rustls::pki_types::ServerName::try_from("127.0.0.1").unwrap();
    let mut tls =
        tokio_rustls::TlsConnector::from(tsundoku_sync::transport::client_config().unwrap())
            .connect(name, tcp)
            .await
            .unwrap();
    // A frame header announcing 1 MiB, far over the handshake limit: the relay hangs up
    // without waiting for (or reserving room for) the rest.
    tls.write_all(&(1024u32 * 1024).to_be_bytes())
        .await
        .unwrap();
    tls.flush().await.unwrap();
    let mut buffer = [0u8; 16];
    let read = tokio::time::timeout(Duration::from_secs(5), tls.read(&mut buffer))
        .await
        .expect("the relay closed the connection");
    assert!(matches!(read, Ok(0) | Err(_)));

    // And it still serves devices.
    let a = join(&relay.setup_code(), "laptop", MemorySettings::with(&[])).await;
    a.sync().await;
}
