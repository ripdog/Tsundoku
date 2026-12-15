# Tsundoku Development Guidelines

## Project Overview

Tsundoku is a Japanese web novel downloader and translator. It scrapes content from Syosetu, Kakuyomu, and Pixiv, extracts character names, and translates content using OpenAI-compatible APIs.

## CRITICAL: Rust Edition

**DO NOT CHANGE THE RUST EDITION IN Cargo.toml**

This project uses `edition = "2024"`. Do NOT change it to 2021 or any other edition. Rust 2024 edition is current and valid.

## Code Quality Principles

### Error Handling

- Use `thiserror` for defining custom error types in library code
- Use `anyhow` for application-level error handling in `main.rs`
- Prefer `Result<T, E>` over panics; reserve `unwrap()` for truly impossible cases
- Provide context with `.context()` or `.with_context()` from anyhow
- Create domain-specific error enums that map to user-friendly messages

```rust
// Good: Descriptive error with context
let content = fs::read_to_string(&path)
    .with_context(|| format!("Failed to read config file: {}", path.display()))?;

// Bad: Panic on error
let content = fs::read_to_string(&path).unwrap();
```

### Async Best Practices

- Use `tokio` as the async runtime
- Prefer `async fn` over manual `Future` implementations
- Use `tokio::time::sleep` for delays, never `std::thread::sleep` in async code
- Consider using `tokio::select!` for concurrent operations with cancellation
- Use `futures::stream` for processing items concurrently with backpressure

### Struct and Type Design

- Prefer strong typing over primitive obsession (e.g., `ChapterId(u32)` vs bare `u32`)
- Use the builder pattern for complex configuration structs
- Derive common traits: `Debug`, `Clone`, `PartialEq` where appropriate
- Use `#[non_exhaustive]` for public enums that may grow

```rust
// Good: Strong typing
pub struct NovelId(String);
pub struct ChapterNumber(u32);

// Bad: Stringly-typed
fn download(novel_id: String, chapter: u32) { }
```

### Module Organization

- Keep modules focused and cohesive
- Use `mod.rs` sparingly; prefer `module_name.rs` with `module_name/` subdirectory
- Public API should be minimal; use `pub(crate)` for internal visibility
- Re-export important types at crate root for convenience

```
Cargo.toml                  # Workspace root: shared version, edition, dependency versions
crates/
├── tsundoku-core/          # Library: no CLI concerns
│   └── src/
│       ├── lib.rs          # Library root, re-exports
│       ├── config.rs       # Configuration types and loading
│       ├── error.rs        # Error types
│       ├── job.rs          # Job engine: spawn, JobHandle (pause/resume/cancel), JobEvent
│       ├── job/            # Pipeline runner, events, pause gate, output naming
│       ├── progress.rs     # Reporter callback for progress events
│       ├── translator.rs   # Translation logic
│       ├── name_mapping.rs # Name extraction and mapping
│       ├── name_scout.rs   # LLM name extraction
│       ├── import.rs       # `tsundoku import`: old story folders into the library
│       ├── queue.rs        # Persistent job queue: one job at a time (desktop app)
│       ├── sync.rs         # Shared settings bridge, sync for frontends
│       ├── work_queue.rs   # Durable SQLite task queue
│       └── scrapers/
│           ├── mod.rs      # Scraper trait and registry
│           ├── syosetu.rs
│           ├── kakuyomu.rs
│           ├── pixiv.rs
│           └── novelpia.rs
├── tsundoku-store/         # Library: SQLite op log, HLC, merge rules
├── tsundoku-dict/          # Library: offline dictionaries for the reader (Japanese so far)
│   └── src/
│       ├── lookup.rs       # The word at a place in a text; ranking, furigana
│       ├── install.rs      # Downloads the data and builds the file; store.rs: its schema
│       └── japanese/       # Undoing inflection, JMdict import
├── tsundoku-sync/          # Library: E2E crypto, wire protocol, relay client, sync engine, keys
│   └── src/
│       ├── crypto.rs       # Vault key envelopes, ML-DSA-87 + P-384 identities, recovery
│       ├── code.rs         # Setup and pairing codes
│       ├── protocol.rs     # CBOR messages; transport.rs: TLS (ML-KEM-1024 only), framing
│       ├── client.rs       # Connection to the relay
│       ├── engine.rs       # One sync round; background Syncer
│       ├── setup.rs        # Joining, pairing, devices, recovery passphrase
│       └── keys.rs         # Membership and secrets (keyring, file fallback)
├── tsundoku-relay/         # `tsundoku-relay` binary: stores ciphertext only (SQLite)
│   └── tests/sync.rs       # End-to-end: relay plus devices in-process
├── tsundoku-cli/           # `tsundoku` binary
│   ├── src/
│   │   ├── main.rs         # Entry point, CLI handling
│   │   ├── render.rs       # Prints job events, runs the name review prompt
│   │   ├── console.rs      # Terminal output utilities
│   │   ├── sync_cli.rs     # `sync` subcommands, automatic sync around jobs
│   │   └── agent_cli.rs    # `agent` subcommands
│   └── tests/              # Integration tests that run the binary
├── tsundoku-app/           # Library: what both apps share (no UI toolkit)
│   └── src/
│       ├── lib.rs          # `App`: runtime, library, job queue, settings; `respond()` JSON envelopes
│       ├── views.rs        # What the screens show, as plain serializable Rust (tested)
│       └── sync.rs         # Background syncer, the Sync screen's actions, pairing QR codes
├── tsundoku-ffi/           # UniFFI facade over tsundoku-app for Android (cdylib)
│   ├── src/lib.rs          # `Tsundoku` object; methods return JSON envelopes
│   ├── src/android.rs      # JNI: hands rustls-platform-verifier the app Context
│   ├── src/bin/            # `uniffi-bindgen` (feature `bindgen`)
│   └── tests/facade.rs     # The facade against an in-process relay
└── tsundoku-desktop/       # Desktop app (cxx-qt + Kirigami); not a default member
    ├── src/
    │   ├── main.rs         # Starts Qt and the app
    │   ├── app.rs          # The process-wide `App`
    │   └── bridge.rs       # `Backend` QML singleton: invokables return JSON
    ├── qml/                # Pages and dialogs
    └── cpp/                # Small C++ helpers (window snapshot)
packaging/
├── aur/PKGBUILD            # Split package (CLI, desktop, relay) from a release tag; ./PKGBUILD reuses it
├── linux/                  # Desktop entry, icon, metainfo; relay systemd unit and sysusers
└── docker/                 # Relay image and compose file
android/                    # Android app (Gradle, Kotlin, Compose); builds tsundoku-ffi with cargo-ndk
└── app/src/main/kotlin/nz/tsundoku/app/
    ├── Backend.kt          # Starts the core, decodes JSON envelopes, change events
    ├── Models.kt           # Kotlin mirrors of the views
    ├── JobService.kt       # Foreground service and notification while jobs run
    ├── KeystoreWrapper.kt  # Seals sync secrets with an Android Keystore key
    └── *Screen(s).kt       # Screens
```

The desktop crate needs Qt 6 and Kirigami, so `cargo build`/`cargo test` skip it; use
`-p tsundoku-desktop`. The Android app builds with `./gradlew assembleDebug` in `android/`
(needs the Android SDK, an NDK and cargo-ndk). Keep logic in `tsundoku-app` (or core),
where it is tested without Qt or Android, and keep the bridge, the FFI, QML and Kotlin thin.

Don't leave an Android emulator (qemu) running. When you finish testing on one, ask
the user whether to shut it down or keep it for more work in the session. Stop it
with `adb -s emulator-NNNN emu kill`, or stop the background task that started it.

Tests must never touch the real keyring: run them with `TSUNDOKU_KEYRING=0`.

Library code never prints: it reports progress through `progress::Reporter` and
`job::JobEvent`, and each frontend renders them.

New dependencies go in `[workspace.dependencies]` in the root `Cargo.toml`, and crates
opt in with `name.workspace = true`.

### Testing Strategy

- Write unit tests in `#[cfg(test)]` modules within source files
- Place integration tests in `tests/` directory
- Use `mockito` or `wiremock` for HTTP mocking
- Use `tempfile` for filesystem tests
- Test error paths, not just happy paths

```rust
#[cfg(test)]
mod tests {
    use super::*;
    
    #[tokio::test]
    async fn test_fetches_chapter_list() {
        // Arrange
        let server = MockServer::start().await;
        // ...
        
        // Act
        let result = scraper.get_chapters(&url).await;
        
        // Assert
        assert!(result.is_ok());
    }
}
```

### Configuration

- Use `serde` for config deserialization
- Provide sensible defaults with `#[serde(default)]`
- Validate configuration at load time, not at use time
- Store config in platform-appropriate directories via `dirs` crate

### Performance Considerations

- Respect rate limits; make delays configurable
- Use streaming where possible (don't load entire responses into memory)
- Compile regex patterns once with `once_cell::Lazy` or `std::sync::LazyLock`
- Consider connection pooling (reqwest does this automatically)

### Documentation

- Document public APIs with `///` doc comments
- Include examples in doc comments where helpful
- Use `#![warn(missing_docs)]` to catch undocumented items
- Keep README.md updated with usage instructions

### Git Practices

- Commit your own work when a task is finished; don't wait to be asked, and don't leave
  it in the working tree for the next session to untangle. Commit each logical change as
  it is done and tested, rather than everything at the end
- Split unrelated changes into separate commits, each of which builds and passes its tests
- If you are on `master`, make a branch first. Don't push unless asked
- Before starting, check `git status`: leave changes you didn't make out of your commits,
  and mention them
- Write clear, concise commit messages
- Keep commits atomic and focused
- Don't commit secrets or API keys
- Use `.gitignore` appropriately

## Dependencies Policy

### Preferred Crates

| Purpose | Crate | Notes |
|---------|-------|-------|
| HTTP client | `reqwest` | With `cookies`, `json` features |
| HTML parsing | `scraper` | CSS selector support |
| Async runtime | `tokio` | Full features for CLI |
| Serialization | `serde`, `serde_json` | With derive |
| CLI parsing | `clap` | With derive feature |
| Regex | `regex` | Standard choice |
| Config dirs | `dirs` | Cross-platform |
| Error handling | `thiserror`, `anyhow` | Library/app split |
| Terminal colors | `console` or `crossterm` | TTY detection |
| Lazy statics | `once_cell` | Or std LazyLock when stable |

### Adding Dependencies

- Use `cargo add` to add dependencies
- Prefer well-maintained crates with recent updates
- Check license compatibility (MIT/Apache-2.0 preferred)
- Enable only needed features to reduce compile time

```bash
# Good: Specific features
cargo add tokio --features rt-multi-thread,macros,time

# Bad: Kitchen sink
cargo add tokio --features full
```

## Code Review Checklist

Before submitting code, verify:

- [ ] No `unwrap()` or `expect()` on fallible operations without justification
- [ ] Errors provide useful context for debugging
- [ ] Async code doesn't block the runtime
- [ ] Tests cover the new functionality
- [ ] Public APIs are documented
- [ ] No hardcoded secrets or paths
- [ ] Rate limiting is respected for network requests
- [ ] Resources (files, connections) are properly cleaned up

## Architecture Decisions

### Scraper Trait Design

Scrapers implement a common trait for polymorphism:

```rust
#[async_trait]
pub trait Scraper: Send + Sync {
    fn name(&self) -> &'static str;
    fn can_handle(&self, url: &str) -> bool;
    async fn get_novel_info(&self, url: &str) -> Result<NovelInfo>;
    async fn get_chapter_list(&self, base_url: &str) -> Result<ChapterList>;
    async fn download_chapter(&self, chapter_url: &str) -> Result<String>;
}
```

### Configuration Layering

Configuration follows this precedence (highest to lowest):
1. Command-line arguments
2. Environment variables (for secrets)
3. Config file
4. Built-in defaults

### State Management

- Novels, chapters, translations, names and reading positions live in the library
  (`tsundoku-store`). Every change is an `Op`; local and remote ops go through the
  same apply path, so new state must have a commutative, idempotent merge rule
- Chapter progress is tracked in the library; text files are only a mirror
- No global mutable state; pass dependencies explicitly

## Common Pitfalls

1. **Blocking in async**: Don't use `std::fs` in async code; use `tokio::fs` or `spawn_blocking`
2. **Unbounded retries**: Always have a maximum retry count
3. **Silent failures**: Log warnings for recoverable errors
4. **Hardcoded delays**: Make rate-limiting configurable
5. **Platform assumptions**: Use `dirs` and `Path` for cross-platform compatibility
