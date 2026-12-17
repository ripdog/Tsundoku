# Tsundoku Roadmap: Synced Desktop + Android Reader/Translator

Status: Phases 0–6 done. Last revised 2026-12-12.

## Goals

- A desktop app (Qt Quick / QML) for comfortable reading of translated novels, plus full
  control of translation jobs: start, monitor, pause, resume, configure, review names.
- An Android app (phone + tablet) with the same functions.
- All novels, translations, reading progress, name mappings, config and secrets synchronised
  between devices, end-to-end encrypted so only the user's devices can read them.
- Post-quantum safe cryptography throughout.

## Decisions

| Topic | Decision |
|---|---|
| Who runs jobs | Every device runs its own jobs independently. Results sync; jobs themselves do not. |
| Sync transport | Self-hosted relay server that only ever sees ciphertext. Single user, one vault. |
| Desktop UI | Qt Quick/QML via cxx-qt, with Kirigami. Linux first. |
| Desktop jobs | A persistent queue on each device that runs one job at a time. |
| Android UI | Native Kotlin + Jetpack Compose, calling the Rust core through UniFFI. |
| Secrets | API keys and site cookies always sync (encrypted like everything else). |
| Original text | Always kept and viewable; reader can flip between translation and source at the same position. |
| Re-translation | Supported. All translations of a chapter are kept; newest shown by default, switchable in the reader. |
| CLI | Remains a first-class client that reads and writes the same store (and can sync). |
| Export (EPUB etc.) | Not planned. A one-time importer for the existing folder output is planned. |
| Cryptography | Post-quantum per the NSA's Dec 2026 advisory: ML-DSA-87 / ML-KEM-1024; no reliance on X25519, Ed25519 or P-256. |
| Rust edition | Stays `2024`. |

## Target architecture

```
crates/
  tsundoku-core     scrapers, translator, name scout, name mapping, job engine; no terminal I/O
  tsundoku-store    SQLite library + migrations; op log; importer for legacy folders
  tsundoku-sync     crypto, wire protocol, relay client, sync engine, pairing, key storage
  tsundoku-relay    relay (tokio + rustls + SQLite); stores/forwards ciphertext only
  tsundoku-cli      today's CLI, rebuilt on core + store
  tsundoku-desktop  cxx-qt bridge + QML UI
  tsundoku-ffi      UniFFI facade for Android (async -> Kotlin coroutines)
android/            Gradle project, Jetpack Compose
```

### Job engine (tsundoku-core)

- Replaces the orchestration currently in `src/main.rs` (`process_chapters`, `translate_chapters`,
  `run_name_scout`, `manual_name_review`) and removes `Console` from `translator.rs`/`name_scout.rs`.
- State machine: `Queued -> Scouting -> AwaitingNameReview -> Translating <-> Paused -> Done | Failed`.
- Emits typed progress events over a channel; CLI, QML and Kotlin each render them.
- Name review is a job state that UIs present as an editor screen (no `$EDITOR`/stdin in the core).
- Pause/resume at chapter granularity; job state persisted in the local store (device-local, not synced).
- Before translating, a job skips chapters that already have a synced translation for the requested
  model, unless re-translation was explicitly requested.
- A job snapshots the name map at start; merges arriving mid-job apply to the next job.
- Re-translation job type: same novel, new model/prompt, produces new translation revisions.

## Source/translation alignment (for language flipping)

Today the translator chunks by lines and joins outputs with `\n\n`, so paragraph structure is not
guaranteed to survive. To make "flip to the original at the same spot" work:

1. **Source is stored as an ordered list of paragraphs** with stable indices per chapter revision.
2. **Chunk alignment is always recorded.** Each translation stores which source paragraph range each
   chunk covered. This is guaranteed to be correct because we choose chunk boundaries.
3. **Paragraph alignment is attempted within chunks.** Source paragraphs are sent with lightweight
   markers, and the output is validated for a matching marker count. On success, paragraphs map 1:1.
   On failure (after the existing retry budget), fall back to chunk-level alignment for that chunk.
4. **Reading position is language-independent**: `(chapter, translation_rev, paragraph_index,
   fraction_within_paragraph)`. Flipping languages or devices resolves to the same paragraph (or the
   same chunk + proportional offset under fallback), independent of font size or screen width.
5. Reader shows a paragraph-level "show original" tap as well as a whole-chapter flip.

The marker format and its interaction with existing prompts need prototyping in Phase 2; models vary
in how reliably they preserve markers.

## Data model and merge rules

Every local change is written to an append-only op log from Phase 2 onward, so the store is
sync-ready before sync exists. Ordering uses a hybrid logical clock (HLC) per device.

| Data | Identity | Merge rule |
|---|---|---|
| Novel | Deterministic from site + source id | Metadata fields LWW by HLC |
| Source chapter | Novel + chapter key + revision; content-addressed | Immutable; site edits create a new revision |
| Translation | Chapter revision + translation id | Append-only; tagged with device, model, prompt hash, time |
| Alignment | Per translation | Immutable, travels with its translation |
| Preferred translation | Per chapter (optionally per novel) | LWW |
| Name mapping votes | Novel + name + device | Per-device counters, merge = sum |
| Name overrides | Novel + name | LWW |
| Reading progress | Novel | LWW (position as defined above) |
| Synced config | Key | LWW per key |
| Device-local config | - | Never synced (paths, worker counts, cookie file locations) |
| Secrets | Key | LWW per key; at rest in the OS keystore where available |
| Jobs | - | Device-local, not synced |

## Cryptography (post-quantum)

Context: the NSA's December 2026 advisory urges an immediate move to post-quantum cryptography,
following cryptanalysis results disclosed by AI companies. CNSA 2.0 allows only ML-KEM and ML-DSA
as general-purpose public-key algorithms. The advisory's list of algorithms to inventory includes
EdDSA and elliptic curves other than P-384/P-521. Practitioners (e.g. Filippo Valsorda,
words.filippo.io/nsa-advisory, 2026-12-02) read this as X25519, Ed25519 and P-256 being weakened
by a classical attack. The NSA still accepts X25519MLKEM768 hybrid TLS key exchange, and P-384 or
RSA-3072 as interim classical choices. Symmetric crypto and hashes are not affected.

Principles:

- **No security may rest on X25519, Ed25519 or P-256.** These appear nowhere in this design.
  (TLS was going to use the NSA-accepted X25519MLKEM768 hybrid; as built it uses pure
  ML-KEM-1024, so X25519 is gone entirely.)
- **ML-DSA-87 and ML-KEM-1024 (CNSA 2.0 levels) for all application-level public-key crypto.**
  Where a hybrid is used as a hedge against flaws in young PQ implementations, the classical half
  is P-384, and both halves must verify.
- **Keep public-key crypto to a minimum.** All stored and transmitted content is under symmetric
  keys, so "harvest now, decrypt later" yields nothing.
- **Crypto agility.** Every envelope, signature and handshake carries a suite id and key id, so
  algorithms and keys can be rotated without a format break.
- **Standardised primitives from established libraries only.** Nothing hand-rolled.

| Purpose | Primitive | Notes |
|---|---|---|
| Content encryption | XChaCha20-Poly1305, 256-bit vault key | Symmetric, unaffected by the advisory. 192-bit random nonces are safe for many independent writers. AAD binds suite id, key id, device id and sequence number. |
| Key derivation | HKDF-SHA-512 | Separate subkeys for content, blob ids, recovery and relay auth. |
| Blob ids | HMAC-SHA-512 truncated to 256 bits (or keyed BLAKE3) | Stops the server testing whether you have known chapters. |
| Device identity | ML-DSA-87, composite with ECDSA P-384 | Per-device keys, so one device can be revoked. Both signatures must verify. |
| Relay identity | ML-DSA-87, composite with ECDSA P-384 | The relay's public-key fingerprint is pinned at pairing (it travels in the setup or pairing code). |
| Relay session auth | Mutual challenge-response with those keys, bound to the TLS session via the TLS 1.3 exporter | Authenticity doesn't depend on the TLS certificate or WebPKI, which stay classical. A MITM holding a forged certificate can't relay the handshake. No bearer tokens. |
| Vault membership | HMAC-SHA-512 under the relay auth subkey, over the TLS exporter value and the device fingerprint | Enrolling with a ticket only makes a device *pending*. It becomes a member by proving it holds the vault key (or by creating the vault, which hands the relay the auth subkey). Pending devices may only claim an empty relay, prove membership or fetch the recovery blob, and expire after an hour, so a leaked setup code gives no access to data, devices or recovery settings. The relay holds the auth subkey, a one-way derivative that opens nothing. |
| Transport | TLS 1.3 (rustls), key exchange **restricted to ML-KEM-1024** | We control client and server, so there is no fallback to classical or hybrid key exchange. The relay terminates TLS itself with a fresh self-signed P-384 certificate; trust comes from the session auth above, not the certificate. Content is end-to-end encrypted anyway, so a transport break exposes only metadata. |
| Pairing (in person) | Pairing code (later a QR code) with vault key, relay address, relay fingerprint and a one-time ticket | No key exchange at all. |
| Pairing (remote, later) | ML-KEM-1024, optionally combined with P-384 ECDH, confirmed with a short code | Only if remote pairing is ever needed. |
| Recovery | Argon2id(passphrase) wraps the vault key; wrapped copy stored on relay | Symmetric only. Optional. Whoever holds the relay's data, or an unused setup code, can guess offline, so passphrases zxcvbn estimates at under 10^14 guesses are refused, and the apps offer a generated 120-bit one. Setup codes expire after an hour by default. |
| Secrets at rest | OS keystore (Android Keystore, Secret Service / KWallet, Keychain, DPAPI) | On desktop, the `keyring` crate; without a keyring, a 0600 file in the config folder. |

Implementation: `aws-lc-rs` is the primary choice. It is already in `Cargo.lock` as rustls's crypto
provider, and covers ML-DSA, ML-KEM, ECDSA P-384, SHA-2 and HKDF in one library. Use RustCrypto
`chacha20poly1305` for XChaCha20-Poly1305 and `argon2` for Argon2id. Confirm `aws-lc-rs` builds for
Android targets early in Phase 4. If it doesn't, Cryspen's `libcrux` is the fallback for ML-DSA/ML-KEM.
(Checked: `cargo ndk -t arm64-v8a build -p tsundoku-sync` builds; nothing has run on a device yet.)

Known limitations, accepted for v1:

- The relay sees sizes, counts, timing and device count.
- Device revocation requires vault key rotation and re-encryption. The format supports key ids from
  day one, but the rotation tooling is deferred past v1.
- Any paired device can write ops on behalf of the vault (single user, so per-op signatures are omitted).
- The relay can withhold, reorder or roll back ops, or show devices different histories. Ops it
  cannot have written (they fail authentication) are skipped and counted, not fatal; an op that
  authenticates but can't be read stops sync until Tsundoku is updated.

## Relay server

- Single binary (`tsundoku-relay`); single user, one vault, registry of device public keys.
  Docker image in Phase 6.
- As built, not HTTP: one long-lived TLS connection per device carrying length-delimited CBOR
  frames (requests, responses, and a pushed "head" notice when new ops arrive). Requests: claim
  the vault, prove membership, push ops, pull ops after a global position, find missing blobs,
  put/get blobs, create an invite (a one-time ticket, so only a member can add a device),
  list/remove devices, set/get the recovery blob. All but claim, prove and get-recovery need
  membership.
- Before a device authenticates, frames are capped at 16 KiB; at most 64 handshakes run at once
  (16 per address), and at most 256 authenticated sessions.
- The relay hands out setup codes itself (`tsundoku-relay invite`) for the first device, or for
  recovery after every device is lost.
- Storage: one SQLite database, blobs included. No plaintext, no keys.

## Phases

### Phase 0: Housekeeping (done)
- Commit the current uncommitted work (agent CLI, work queue, Novelpia scraper).
- Convert to a Cargo workspace with no behaviour change; CI/release builds still produce the CLI.

### Phase 1: Core extraction (done)
- Remove `Console` from library code; progress via events.
- Move orchestration from `main.rs` into the job engine with pause/resume/cancel and the name-review state.
- CLI becomes a thin consumer that renders events.
- Engine tests with `wiremock` for scrapers and the LLM API.
- Left for later: Pixiv's `--debug` diagnostics still `eprintln!` from core; move them to
  `tracing` when the desktop app needs a log view.

### Phase 2: Store (done)
- SQLite schema per the data model, migrations, HLC, op log.
- Paragraph-structured source storage; translation alignment (prototype marker format here).
- Importer for existing output folders and name-mapping JSON.
- CLI reads/writes the store; re-translation supported.
- As built: `crates/tsundoku-store` holds the library. Every change is an op applied
  through one path for local and remote changes; a two-device convergence test covers
  the merge rules. Paragraphs are source lines; markers are `⟪n⟫` (n = line index + 1),
  on by default (`translation.paragraph_markers`), with chunk-level fallback.
- Text files are still written as a mirror (`paths.write_text_files`, default on) and
  rewritten from the library when missing. `tsundoku import` is the only way old folders
  enter the library; a job for an unimported novel that has a folder stops with
  `NotImported` rather than paying to translate it again.
- Name review edits a `{site}: {id}.review.json` snapshot; only changed names become
  overrides, so unedited names keep following votes.
- Left for later: agent-driven translation (`tsundoku agent`) still writes only to its
  own workspace; one-shot chapter titles imported from old folders use the English
  folder title; alignment JSON is verbose (~13 KB per chapter) and could be compacted
  before sync.

### Phase 3: Desktop app (cxx-qt + QML) (done)
- Library view; reader (themes, fonts, line spacing, paged/scroll, glossary, translation picker,
  paragraph "show original", whole-chapter language flip with position preserved).
- Job manager (start/monitor/pause/resume/cancel), name-review editor, settings.
- As built: `crates/tsundoku-desktop` (Kirigami, Linux only so far). It is left out of the
  workspace's default members, so `cargo build` needs no Qt; build it with
  `cargo build -p tsundoku-desktop`. The bridge is thin: views are plain Rust in
  `views.rs`, tested without Qt, and reach QML as JSON.
- Jobs go through `tsundoku_core::queue::JobQueue`: one job runs at a time, and the queue
  is saved to `queue.json` in the device's data directory, so it survives restarts (a running job
  starts again; a paused one comes back on hold). The queue is device-local and never syncs.
- Just-in-time translation (`translation.mode = "jit"`, the default, shared by sync): a job
  downloads every chapter but scouts and translates only the first, with no name review.
  The readers report each chapter they open (`App::chapter_opened`); if it is translated and
  the next is not, a job for that one chapter is queued, unless an unfinished job covers it
  or the user cancelled it. A reader on an untranslated chapter watches the queue and shows
  the translation when it arrives.
- The reader scrolls (no paged mode yet). Flipping languages maps the top visible row
  through the translation's alignment; the position saved is in source-paragraph
  coordinates, so it carries across translations and devices. Each paragraph can show its
  original inline. Reader preferences (theme, font, size, spacing, width) are per device.
- The glossary is the novel's name list, editable in place; edits apply to later
  translations. Name review happens in the app, editing the same review file the CLI uses.
- Settings edit the shared config file; prompts are still edited in the file.
- `TSUNDOKU_SNAPSHOT=<png>` (with `TSUNDOKU_SNAPSHOT_PAGE`) renders a page offscreen and
  quits, for checking the UI without a display.
- Left for later: a paged reader mode; Windows and macOS builds; building the desktop app
  in the release workflow and packaging it (Phase 6).

### Phase 4: Sync (done)
- Crypto layer (suite-tagged envelopes), op replication, blob transfer, relay server, pairing, optional recovery passphrase.
- As built: `crates/tsundoku-sync` (library: crypto, codes, protocol, client, engine, setup,
  key storage) and `crates/tsundoku-relay` (relay library and binary). Both are default members.
- A round pulls first, records local settings changes, pushes, then writes merged settings
  back to `config.toml`. Pulled ops are checked against their envelope (device and sequence)
  and blobs against their hash before anything is applied.
- Shared settings: API endpoints, models and keys, prompts, translation and name-scout options,
  scraping delay, and Pixiv/Novelpia cookies (each the newest matching file; other devices get
  it in `synced-cookies/`). Paths, worker counts, the text-file mirror and reader preferences stay
  per device. Settings are `Setting` ops, last writer wins per key.
- The desktop app keeps a background syncer connected (Settings → Sync page). The CLI syncs
  before and after each job and import, and `tsundoku sync` runs a round or manages the vault.
- Tests: in-process relay tests cover pairing, settings adoption, two-way changes, recovery,
  impostor relays, device removal, background delivery, and a scan of the relay database for
  plaintext. Checked by hand with two CLI profiles and a relay, and the desktop Sync page.
- Left for later: QR codes (done in Phase 5); vault key rotation after removing a device; Docker image.

### Phase 4 decisions that changed the plan
- TLS key exchange is ML-KEM-1024 only, not X25519MLKEM768.
- A custom framed protocol over TLS instead of axum + websockets: one connection gives
  requests, responses and push notices, and the TLS exporter binding stays in one place.
- The relay stores blobs in SQLite rather than a blob directory (single user; easy backup).
- The relay terminates TLS itself; no reverse proxy is needed or expected.

### Phase 5: Android (done)
- UniFFI facade; Compose UI with the same screens as desktop, adaptive for phone/tablet.
- Jobs run in a foreground service with notifications.
- WebView login to capture Pixiv/Novelpia cookies (replacing cookie files on disk).
- QR scan pairing; keystore-backed secret storage.
- All networking via rustls (no OpenSSL on Android).
- As built: `crates/tsundoku-app` holds everything the frontends share (`App`: library,
  queue, sync, settings, and the views as serializable Rust), so the desktop bridge and
  `crates/tsundoku-ffi` are both thin. The FFI crate is a default member; its
  `uniffi-bindgen` binary (feature `bindgen`) generates the Kotlin bindings.
- `android/` is a Gradle project (AGP 9, built-in Kotlin, Compose, Material 3). Gradle runs
  cargo-ndk for each ABI (`-PrustAbis=…`, default arm64-v8a and x86_64) with the `android`
  cargo profile, and generates the bindings from the host build, so `./gradlew
  assembleDebug` builds everything. minSdk 33 (Android 13), targetSdk 36, compileSdk 37.2.
- Screens: library, novel, reader (flip, inline originals, other translations, per-device
  font settings), names, jobs with name review, settings, site logins, sync. A navigation
  bar on phones and a rail on tablets (`NavigationSuiteScaffold`).
- `Config::use_dirs` points the core at the app's private folders. The library lives in
  `filesDir/data`; the text-file mirror is off by default.
- Sync secrets are sealed with an AES-256-GCM key in the Android Keystore
  (`KeyStore::with_wrapper`, `sync-secrets.wrapped`). Backups are off, so a restored phone
  joins again rather than reusing another device's identity.
- Jobs run in a `specialUse` foreground service (no daily limit, unlike `dataSync`), with a
  progress notification; it stops when no job is active.
- Logins: a WebView signs in, and its cookies are saved as `<site>-cookies.txt`, where the
  scrapers and sync already look.
- Pairing: the desktop shows the pairing code as a QR code (rendered in Rust as SVG); the
  Android app scans it with zxing-android-embedded, and shows its own QR under Add Device.
- HTTPS certificates are checked by Android itself through rustls-platform-verifier. Its
  Kotlin half comes from the crate's bundled Maven folder (found with `cargo metadata`), and
  `Tls.init` hands it the app's `Context` over JNI at start-up. The app carries upstream's
  network security config, which allows plain HTTP to CA revocation-list hosts only:
  without it Android blocks the CRL downloads and every HTTPS request fails as "Revoked".
- Tested on a throwaway emulator: joined a scratch relay with a pairing code, the library
  and shared settings arrived, the reader resumed and flipped, the new reading position
  reached the CLI profile, and a job downloaded a chapter from Syosetu and translated it
  against a mock LLM; tablet layout checked by resizing the display.
- Left for later: release signing and a release build in CI (Phase 6); paged reader mode;
  editing prompts in the app.

### Phase 5 decisions that changed the plan
- A shared `tsundoku-app` crate rather than a facade written only for UniFFI: the desktop
  moved onto it, so both apps run the same code paths.
- The FFI passes views as JSON strings (the same envelopes the desktop bridge uses) rather
  than UniFFI records, keeping one serialization of each view; Kotlin mirrors them with
  kotlinx.serialization.
- Android 13 minimum instead of an older floor: notification permission, modern foreground
  service rules and the Keystore features all exist, and few devices are older.

### Phase 6: Packaging (done)
- Desktop: AUR, Flatpak. Server: Docker image. Android: APK (possibly F-Droid).
- As built: `packaging/aur/PKGBUILD` is one build from the release tag making three packages:
  `tsundoku` (CLI with bash, fish and zsh completions), `tsundoku-desktop` (with a desktop
  entry, icon and AppStream metainfo under the id `nz.tsundoku.Tsundoku`) and
  `tsundoku-relay` (with a hardened systemd service and a sysusers entry; data in
  `/var/lib/tsundoku-relay`). The PKGBUILD at the top of the repository sources it and
  builds from the working tree, so `makepkg` there tests the same packaging.
- The relay image (`packaging/docker/Dockerfile`) runs as an unprivileged user on Debian slim
  with its data in a `/data` volume; `TSUNDOKU_RELAY_DATA` is set, so `docker exec … invite`
  needs no flags. A compose file sits beside it.
- Android release APKs are signed from a keystore given by environment variables or Gradle
  properties (CI secrets in the release workflow); without one the APK is unsigned. The app's
  version and version code come from `Cargo.toml`.
- The release workflow checks that the tag, `Cargo.toml`, the AUR PKGBUILD and the metainfo
  agree; builds CLI and relay archives for Linux (glibc, musl, aarch64), macOS and Windows,
  the signed APK, and the relay image for amd64 and arm64 on native runners (pushed to GHCR
  as `<version>` and `latest`); then publishes everything with `SHA256SUMS`.
- Tested here: `makepkg` from the working tree (with the tests), the packages' contents, the
  desktop entry and metainfo validators, the relay image (setup code through `docker exec`, a
  device joining and syncing, identity kept across restarts), and a signed release APK built
  with a throwaway key. Not run yet: the release workflow itself, so the macOS and Windows
  relay builds are untested.
- Dropped: Flatpak (not wanted; the AUR covers the desktop app). F-Droid is not planned:
  F-Droid signs with its own key, so its builds could not update the GitHub APK or vice versa.
- Left for publishing by hand: pushing the PKGBUILD to the AUR (none exists there yet).

## Risks

- **Duplicate spend**: independent devices can translate the same chapter at the same time; the
  pre-job skip check only covers translations already synced.
- **Marker preservation**: some models may drop or merge paragraph markers; fallback alignment
  keeps flipping usable but less precise.
- **cxx-qt** is less widely used than mainstream Qt bindings; Qt LGPL is satisfied by dynamic linking.
- **Mobile scraping**: rate limits, mobile IPs, and Android killing background work.
- **PQ crate maturity**: ML-DSA/ML-KEM Rust implementations are young; P-384 composites limit
  the impact of an implementation flaw.
- **Evolving cryptanalysis**: details of the advisory's attack are not public yet. Suite ids and key
  ids keep algorithms swappable; revisit when details are published.
