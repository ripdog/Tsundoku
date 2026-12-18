# Tsundoku

A Japanese and Korean web novel downloader and translator supporting Syosetu, Kakuyomu, Pixiv, and Novelpia.

## Features

- Downloads web novels from Japanese and Korean platforms:
  - Syosetu (ncode.syosetu.com, novel18.syosetu.com)
  - Kakuyomu (kakuyomu.jp)
  - Pixiv (pixiv.net/novel)
  - Novelpia (novelpia.com, Korean)
- Automatic character name extraction and mapping using LLM
- Translation using OpenAI-compatible APIs
- Just-in-time translation: the first chapter at first, then each next one as you read
- Persistent name mapping with vote-based consensus
- Incremental progress saving and resume capability
- Streaming translation and name scouting with real-time progress: what the model is doing,
  characters received and how fast, and a count of problems met (network errors, refusals and so on)
- Desktop app (Linux, Qt/Kirigami): a home page with the five novels read last, one
  click from where you left off; a library sorted by last translated, date added, last
  read or title; a reader that flips between the translation and the original at the same
  place, with scrolling keys and middle-click autoscroll; a job queue with in-app name review; and settings
- Offline Japanese dictionary in the desktop reader: point at a word in original text to see
  what it means, however it is inflected
- Android app (Android 13+, phone and tablet) with the same library, reader, jobs, name
  review and settings; jobs run in the background with a notification
- Sync between devices through your own relay, end-to-end encrypted with post-quantum
  cryptography: library, reading places, names and shared settings

## Installation

### Pre-built Binaries

Download the latest release for your platform from the [Releases page](https://github.com/ripdog/Tsundoku/releases).
Each archive holds the CLI (`tsundoku`) and the sync relay (`tsundoku-relay`):

- **Linux**: `tsundoku-linux-x86_64.tar.gz` (glibc), `tsundoku-linux-x86_64-musl.tar.gz`
  (musl) or `tsundoku-linux-aarch64.tar.gz`
- **macOS**: `tsundoku-macos-x86_64.tar.gz` (Intel) or `tsundoku-macos-aarch64.tar.gz` (Apple Silicon)
- **Windows**: `tsundoku-windows-x86_64.zip`
- **Android**: `tsundoku-X.Y.Z.apk`

Extract and run the binary, or move it to a directory in your PATH. `SHA256SUMS` lists
each file's checksum.

### From AUR (Arch Linux)

Three packages come from one build: `tsundoku` (the CLI), `tsundoku-desktop` (the desktop
app) and `tsundoku-relay` (the sync relay, with a systemd service).

```bash
paru -S tsundoku tsundoku-desktop
```

To build the same packages from a checkout instead, run `makepkg -si` at the top of the
repository. It builds the working tree in place, into `./target`, uncommitted changes
included.

### From Source

Requires Rust 1.92+ (edition 2024 support)

```bash
git clone https://github.com/ripdog/Tsundoku.git
cd Tsundoku
cargo build --release
cargo install --path crates/tsundoku-cli
```

### Android App

Install the APK from the Releases page (Android 13 or newer; allow installing from your
browser or file manager when asked). Updates install over it. To build it yourself, see
[Building](#building). Join it to your other devices
under Sync (see [Syncing Between Devices](#syncing-between-devices)). Sign in to Pixiv or
Novelpia under Settings → Site logins.

Settings → App lock sets a password the app asks for when it is opened, or comes back after
being away longer than the time you choose (immediately up to an hour); a fingerprint or face
can unlock it too. It is kept on that device only and has nothing to do with sync's keys.

## Configuration

On first run, Tsundoku will create a default configuration file:

- Linux: `~/.config/Tsundoku/config.toml`
- macOS: `~/Library/Application Support/Tsundoku/config.toml`
- Windows: `%APPDATA%\Tsundoku\config.toml`

Edit the configuration file to add your OpenAI-compatible API key and customize settings.

### Required Configuration

At minimum, you must set your API key:

```toml
[api]
key = "your_api_key_here"
base_url = "https://api.openai.com/v1"
model = "gpt-4o-mini"
```

### Optional Configuration

#### Separate Scout API

You can use a different (cheaper) model for character name extraction:

```toml
[scout_api]
key = "your_scout_api_key"
base_url = "https://api.openai.com/v1"
model = "gpt-4o-mini"
```

#### Usage Sessions

Every model request carries a random session id in an `X-NW-Conversation-ID` header, which
[Neuralwatt](https://docs.neuralwatt.com/api/sessions) uses to group usage; other services
ignore it. Each run of a job is one session, and going on after a pause or a name review
starts another.

#### Editor for Name Review

Specify which editor to use when reviewing name mappings:

```toml
[paths]
editor_command = "kate"  # or "vim", "nano", "code", "notepad", etc.
```

If not specified, Tsundoku will auto-detect a suitable editor based on your platform.

#### What Gets Translated

By default, translation is just in time (`jit`): a job downloads every chapter, but
scouts and translates only the first one, without stopping for a name review. From then
on, opening the last translated chapter in the desktop or Android app starts a job for
the next one, so there is always a chapter ready ahead of you. To have jobs translate
every chapter at once instead, with a name review, set:

```toml
[translation]
mode = "all"  # default: "jit"
```

The apps have this under Settings, and "Translate every chapter now" when adding a novel.
It is shared between synced devices. A job for particular chapters (`--end`), or one that
translates again, always translates all the chapters it names.

The CLI can't tell what you have read. There, use `--start N --end N` for the next
chapter, or `--mode all`.

#### Library and Text Files

Everything Tsundoku downloads and translates is kept in a library database. Each
story is also written out as text files in `output_directory` unless you turn
that off:

```toml
[paths]
output_directory = "~/Novels"
write_text_files = true
```

The library is `library.sqlite3` in `output_directory`, beside the stories, so it goes
wherever they go. (While `output_directory` is a relative path, such as the default `.`,
it is in `~/.local/share/Tsundoku` instead, or wherever `paths.library_path` says.)

Tsundoku never starts an empty library on its own, since a missing library may only
mean that the stories' drive isn't connected. The desktop app then offers to search
again, choose another stories folder, move the library this computer used before
(versions up to 2.1 kept it in `~/.local/share/Tsundoku`), or start a new library. The
command line says what is wrong and how to fix it:

```bash
tsundoku library          # where the library is
tsundoku library move     # move the library this computer used before beside the stories
tsundoku library new      # start an empty library there
```

A moved library leaves its old file behind as `library.sqlite3.moved`, to delete once
you're happy. The job queue and dictionaries stay in `~/.local/share/Tsundoku`.

#### Reading in the Desktop App

The app opens on Home, which lists the five novels you read last: click one to go on
where you left off. It also has Add Novel, the library and how the job queue is doing.
Continue Reading (Ctrl+R on Home or in the library) opens the chapter you were in, with
the story's chapter list beside it. For more room, hide the chapter list with the button by the
reader's title or F9, and shrink the navigation sidebar to icons with Close Sidebar or
Shift+F9. The app remembers both, and the size of its window.

#### Dictionary

In the desktop app's reader, rest the pointer on a Japanese word, in a chapter shown in
the original or in a paragraph opened with 原, and a popup shows its reading and meanings.
It starts from the character under the pointer and finds the longest word there, undoing
inflection (食べなかった → 食べる).

The dictionary is JMdict, downloaded (13 MB) the first time, from the popup or from
Settings → Dictionary, where it can also be updated or removed. After that it works
offline. It is kept beside the library, in `dictionaries/`, and isn't synced. Text
Settings in the reader turns the popup off.

#### Paragraph Alignment

Tsundoku numbers each source paragraph (`⟪12⟫ ...`) and asks the model to keep
the numbers, so every translated paragraph can be matched to its original. This
is what lets a reader jump between the translation and the original at the same
place. If a model mangles the markers, that chunk is matched as a whole instead.
Turn the markers off for models that handle them badly:

```toml
[translation]
paragraph_markers = false
```

## Usage

Download and translate a novel:

```bash
tsundoku https://ncode.syosetu.com/n1234ab/
```

### Options

- `--start N`: Start downloading from chapter N (1-based)
- `--end N`: Stop downloading at chapter N (1-based, inclusive); past the last chapter, it stops at the last one
- `--mode jit|all`: Translate only the first chapter (`jit`) or every chapter (`all`);
  see [What Gets Translated](#what-gets-translated)
- `--no-name-pause`: Skip manual name mapping review pause
- `--no-name-scout`: Skip name extraction (no scout API key required)
- `--name-scout-limit N`: Only look for names up to chapter N. Remembered for the novel
  (and shared between synced devices), so later jobs, including "Get New Chapters" in the
  apps, keep to it; `0` lifts the limit
- `--retranslate`: Translate chapters again even if already translated. Earlier
  translations are kept in the library; the newest is shown and written to the text files
- `--debug`: Enable scraper debug logging

### Examples

Download chapters 5-10 only:

```bash
tsundoku --start 5 --end 10 https://ncode.syosetu.com/n1234ab/
```

Translate a whole novel at once, without pausing for name review:

```bash
tsundoku --mode all --no-name-pause https://kakuyomu.jp/works/1234567890
```

Re-translate chapters 1-3 with a newly configured model:

```bash
tsundoku --retranslate --start 1 --end 3 https://ncode.syosetu.com/n1234ab/
```

### Upgrading From Text-File Versions

Versions before the library kept everything in story folders. Import them once:

```bash
tsundoku import
```

This reads every `[site: id] Title` folder in `output_directory` (or a folder you
name: `tsundoku import ~/Novels`) along with its name mapping file, and adds them
to the library. Imported translations are recorded with the model
`unknown (imported)`. Folders named only `[id] Title`, from very old versions,
are skipped with a warning; rename them to `[site: id] Title` to import them.
Importing again skips novels already in the library.

Until a novel is imported, running a job for it stops with a reminder instead of
downloading and paying to translate its chapters again.

### Pixiv Login Cookies

Some Pixiv novels require login to access content. Tsundoku can load browser-exported
Netscape cookie files automatically.

1. Export cookies as a Netscape `*.txt` file (many browser extensions support this).
2. Place the file in your Tsundoku config directory:
   - Linux: `~/.config/Tsundoku/`
   - macOS: `~/Library/Application Support/Tsundoku/`
   - Windows: `%APPDATA%\Tsundoku\`
3. Ensure the filename contains `pixiv` (case-insensitive).

Tsundoku scans the config directory recursively, picks the most recently modified
matching file, and sends those cookies to Pixiv requests.

### Syncing Between Devices

Tsundoku can keep the library, reading places, names and settings the same on several
devices. Each device runs its own jobs, and their results sync. Everything goes through a
relay that you host. The relay stores only data it can't read: the key exists only on
your devices.

Shared settings are API endpoints, models and keys, prompts, the translation and
name-scout options, the scraping delay, and the Pixiv and Novelpia cookie files.
Paths, worker counts and the text-file mirror stay per device.

**1. Run a relay** on a machine every device can reach:

```bash
tsundoku-relay serve --listen 0.0.0.0:7443
```

Or with Docker, using [packaging/docker/compose.yaml](packaging/docker/compose.yaml)
(or `docker run -d -p 7443:7443 -v relay-data:/data ghcr.io/ripdog/tsundoku-relay`).
Run the relay's other commands inside the container, for example
`docker compose exec relay tsundoku-relay invite --address relay.example.net:7443`.

Or, with the `tsundoku-relay` Arch package, as a systemd service; it keeps its data in
`/var/lib/tsundoku-relay`:

```bash
sudo systemctl enable --now tsundoku-relay
sudo -u tsundoku-relay tsundoku-relay --data /var/lib/tsundoku-relay invite --address relay.example.net:7443
```

The relay keeps its identity and database in its data folder (`--data`, or
`TSUNDOKU_RELAY_DATA`; by default the platform data folder). It does its own TLS, with
post-quantum key exchange, so put no HTTPS proxy in front of it: forward the TCP port
directly. Devices recognise the relay by its fingerprint (`tsundoku-relay info`), not by a
certificate.

**2. Join the first device** with a setup code from the relay:

```bash
tsundoku-relay invite --address relay.example.net:7443
tsundoku sync join
```

Paste the code when asked (in the desktop app: Sync → Code; on Android: Sync). A setup
code works once and expires after an hour (`--hours` changes that). Then set a recovery
passphrase, in case every device is lost (leave it empty to have a strong one generated;
weak passphrases are refused, because whoever holds the relay's data can try to guess it):

```bash
tsundoku sync recovery
```

**3. Add more devices** with a pairing code from a device already in sync:

```bash
tsundoku sync add-device
```

Enter the code on the new device with `tsundoku sync join`, or under Sync in the app.
The desktop and Android apps also show it as a QR code, which the Android app scans
with the button beside the code field. A
pairing code contains the vault key, so enter it only on your own devices. It works once,
within 15 minutes.

The desktop and Android apps sync in the background while they run. The CLI syncs before and after
each job, and when you run `tsundoku sync`. Other commands: `tsundoku sync status`,
`devices`, `remove <name or fingerprint>` and `leave`.

Sync keys are kept in the system keyring (Secret Service or KWallet). Without a keyring
they go in `sync-secrets.cbor` in the config folder, readable only by you. Set
`TSUNDOKU_KEYRING=0` to always use the file. On Android they are sealed with a key in the
Android Keystore.

If every device is lost, make a new setup code on the relay and join with it: Tsundoku
asks for the recovery passphrase and restores the vault.

### Novelpia and Korean Novels

```bash
# Try the first chapter with direct Korean-to-English translation:
tsundoku --end 1 --no-name-scout https://novelpia.com/novel/12345

# Enable scouting for consistent character names across chapters:
tsundoku https://novelpia.com/novel/12345
```

Novelpia automatically selects Korean translation and name-scout instructions,
including when your existing config contains the default Japanese prompts.
Japanese platforms retain their existing prompts. Korean name scouting is optional:
it helps consistency and recognition of established fictional names, rather than
resolving ambiguous Japanese kanji readings.

For login-restricted, age-restricted, or paid chapters, first verify that you can
read them in your browser using your own account. Export Novelpia cookies in
Netscape format to `novelpia-cookies.txt` in the same Tsundoku config directory
listed above. The newest `*.txt` file containing `novelpia` in its filename is
loaded automatically. Treat cookie files as secrets; do not share or commit them.
Tsundoku does not bypass account, age-verification, or subscription requirements.
An inaccessible or unrecognized reader response produces an error instead of
saving a login page as chapter text. Novelpia's private endpoints may change.

## Agent-Driven Translation (No LLM API Calls)

The `agent` subcommands let an external agent do the translation. Tsundoku downloads
originals, prepares tasks, records assignments/results, and assembles complete
chapters. **No translation or scouting API keys are required**, and neither the
translator nor name scout is invoked. Novel and chapter titles are agent tasks too.

### Prepare a Workspace

```bash
tsundoku agent prepare https://novelpia.com/novel/12345 \
  --project ./novel-agent --end 3 --chunk-size 4000
```

`--start` and `--end` select chapters. `--chunk-size` is a hard Unicode character
limit; if omitted, it uses `translation.chunk_size_chars` from the config. Login
cookies and scraper rate limits still apply. A new workspace must be empty.
Rerun the same command to resume interrupted preparation: committed chapters are
not downloaded again. The original chapter list, range, chunk size, and prompts
are immutable snapshots; use another workspace to change them or add chapters.
Workers cannot claim tasks until preparation is complete.

### Claim, Translate, Submit

```bash
tsundoku agent claim --project ./novel-agent --worker agent-1 > claim.json
```

Successful commands emit one JSON object on stdout. Progress/errors go to stderr;
errors exit nonzero. A claim response contains:

```json
{
  "assignment": {
    "task": {
      "id": "chapter-1-chunk-2",
      "kind": "translation.content",
      "payload": {
        "source": "Korean or Japanese text to translate",
        "instructions": "Translation instructions...",
        "chapter": 1,
        "chunk": 2,
        "total_chunks": 4,
        "previous_source": "Previous source chunk..."
      },
      "predecessor": "chapter-1-chunk-1"
    },
    "token": "unique-claim-token",
    "worker": "agent-1",
    "predecessor_result": "Previously translated chunk..."
  },
  "status": { "sealed": true, "total": 20, "pending": 16, "ready": 2, "assigned": 1, "completed": 3 }
}
```

The example abbreviates the payload; use the instructions in the actual response.
Translate only `task.payload.source`, using context for consistency. For the first
content chunk, `predecessor_result` is the translated chapter title. Later chunks
receive the previous translated chunk and previous source text. Chapter-title
assignments receive the translated novel title. Write only the translation to a
UTF-8 file, then submit the task ID and token from the claim:

```bash
tsundoku agent submit --project ./novel-agent \
  --task chapter-1-chunk-2 --token unique-claim-token --file translated.txt
# Or pipe the translation with --file -.
```

Repeat claim/translate/submit. Content chunks are sequential within each chapter;
multiple agents can work on different chapters concurrently. Claims never expire.
`"assignment": null` means no tasks are currently eligible: check `status` to
distinguish blocked/outstanding work from completion (`completed == total`).
Identical repeated submissions with the same token are safe; changed results,
empty translations, and stale tokens are rejected. Title results must be a single
line of at most 500 characters. Agent mode does not automatically scout names or
apply the API workflow's name-mapping cache.

### Inspect, Recover, Export

```bash
tsundoku agent status --project ./novel-agent
tsundoku agent inspect --project ./novel-agent --task chapter-1-chunk-2

# Abandoned claim: explicitly release it, invalidating its old token.
tsundoku agent release --project ./novel-agent \
  --task chapter-1-chunk-2 --token unique-claim-token

# Export completed chapters; this can be rerun safely.
tsundoku agent export --project ./novel-agent
```

`status` lists outstanding task IDs, workers, and tokens, so claims can be recovered
if a process exits before saving its JSON response. Accepted results remain in
`work.sqlite3`. Originals are in `Original/`; exported text is in
`translations/novel-title.txt` and `translations/chapter-N.txt`, including translated
chapter titles. Incomplete chapters are not exported. Each exported file is
replaced atomically. Use a local filesystem for the workspace, not a network share;
back it up while no commands are modifying it. Do not edit the database by hand.
Only one process may prepare a workspace at a time; claims/submissions support
concurrent processes through SQLite transactions.

### Architecture

- `crates/tsundoku-core/src/work_queue.rs`: generic durable tasks with JSON payloads/results, dependencies,
  explicit claims, claim tokens, and transactional state changes. It contains no
  translation or LLM logic and can support name-scout tasks later.
- `crates/tsundoku-core/src/agent_translation.rs`: translation task generation, validation, sequential
  context, and assembly of completed chapters.
- `crates/tsundoku-cli/src/agent_cli.rs`: JSON command adapter, scraping/preparation, and file export.

Agent-driven translation uses its own workspace and does not write to the library yet.

The existing URL-based API translation mode is unchanged. Agent-driven name
scouting is not implemented yet.

## How It Works

1. **Download**: Scrapes the novel chapters from the source website
2. **Name Scout**: Extracts character names using LLM and builds a mapping
3. **Review** (optional; not with just-in-time translation): Pause to let you manually review/edit name mappings
4. **Translate**: Applies name mappings and translates content using LLM

   With just-in-time translation, steps 2 and 4 cover one chapter at a time, as you read
5. **Save**: Stores chapters and translations in the library, and as text files

### Resume Capability

Tsundoku is fully resumable at every stage:

- **Already downloaded chapters are skipped** - Chapters already in the library are not downloaded again
- **Already translated chapters are skipped** - Chapters with a translation in the library are not translated again
- **Name scouting tracks coverage** - Chapters that have been scanned for names won't be scanned again
- **A name scouting limit is remembered** - New chapters after it are translated without looking for names
- **Progress is saved incrementally** - Each chapter and its names are saved as soon as they are done
- **Missing text files are restored** - Deleted text files are rewritten from the library without any API calls

This means you can:
- Stop and restart the program at any time
- Re-run the same command to continue where you left off
- Add new chapters to an existing series by running with a wider `--end` range
- Retry failed translations without redoing successful ones

Simply run the same command again, and Tsundoku will intelligently skip completed work.

### Output Structure

Multi-chapter novels:
```
[syosetu: n1234ab] Novel Title/
├── Original/
│   ├── 001 - Chapter 1 Title.txt
│   ├── 002 - Chapter 2 Title.txt
│   └── ...
├── 001 - Chapter 1 Title.txt
├── 002 - Chapter 2 Title.txt
└── ...
```

One-shot stories:
```
[pixiv: 12345678] Story Title/
├── original.txt
└── oneshot.txt
```

## Name Mapping System

Tsundoku automatically extracts character names and keeps them in the library.
Each time a chapter is scouted, every name found counts as a vote for its English
rendering; the rendering with the most votes is used.

When the review pause opens your editor, it shows a file like this:

```json
{
  "names": {
    "太郎": { "english": "Taro", "part": "given" },
    "田中": { "english": "Tanaka", "part": "family" }
  }
}
```

Change an `english` value to fix a name, set it to `""` or delete the entry to
stop replacing that name, or add entries. Only the names you change are pinned;
the rest keep following the votes. The file is deleted once the review is done.

## Development

### Building

```bash
cargo build
```

The desktop app is not built by default, because it needs Qt. To build it you need
Qt 6 (Base and Declarative) and Kirigami 6 (on Arch: `qt6-declarative kirigami`):

```bash
cargo build -p tsundoku-desktop
```

The relay is built with the workspace: `cargo build -p tsundoku-relay`.

The Android app needs the Android SDK (with an NDK), JDK 17 or newer, the Rust Android
targets and [cargo-ndk](https://github.com/bbqsrc/cargo-ndk):

```bash
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk
cd android
ANDROID_NDK_HOME=$HOME/Android/Sdk/ndk/<version> ./gradlew assembleDebug
```

Gradle builds the Rust library for each ABI and generates the Kotlin bindings. By default
it builds arm64-v8a (phones) and x86_64 (emulators); `-PrustAbis=x86_64` builds one, which
is quicker while developing.

### Testing

```bash
TSUNDOKU_KEYRING=0 cargo test
cargo test -p tsundoku-desktop   # needs Qt, as above
```

`TSUNDOKU_KEYRING=0` keeps tests away from your system keyring. The sync tests in
`crates/tsundoku-relay/tests/sync.rs` run a relay and several devices in-process.

### Running

```bash
cargo run -- https://ncode.syosetu.com/n1234ab/
cargo run -p tsundoku-desktop
```

`TSUNDOKU_SNAPSHOT=page.png` makes the desktop app save an image of its window and quit
(with `QT_QPA_PLATFORM=offscreen` it needs no display). `TSUNDOKU_SNAPSHOT_PAGE` picks
what to show: `library`, `novel`, `reader`, `original`, `names`, `jobs`, `working` (a job partway
through a chapter), `review`, `add`, `settings`, `prompts` (settings, scrolled to them),
`sync`, or the menus `library-menu` and `chapter-menu`. Qt sends its messages (QML errors
included) to the journal unless `QT_FORCE_STDERR_LOGGING=1` is set.

The app icon is drawn by `packaging/icon/draw.py`: edit it, then run
`python3 packaging/icon/draw.py .` to write the desktop SVG and the Android drawables.

### Creating a Release

From `master` (or a branch that fast-forwards it), with `gh` logged in:

```bash
packaging/release.sh X.Y.Z
```

It runs the tests, then sets the version in `Cargo.toml`, `Cargo.lock`,
`packaging/aur/PKGBUILD` and the metainfo (the Android app takes its version from
`Cargo.toml`), commits, tags `vX.Y.Z`, pushes `master` and the tag, waits for the release
workflow and checks the published release. `--dry-run` makes the commit and tag, shows
them and undoes them, pushing nothing.

The release workflow checks that the versions agree, then builds the CLI and relay
archives, the signed Android APK and the relay's Docker image
(`ghcr.io/ripdog/tsundoku-relay`, tagged with the version and `latest`, for amd64 and
arm64), and publishes the release. Obtainium, given the repository's URL, installs and
updates the Android app from these releases.

Then update the AUR: in `packaging/aur`, run `updpkgsums` and
`makepkg --printsrcinfo > .SRCINFO`, and push `PKGBUILD` and `.SRCINFO` to the AUR
repository.

**Android signing.** Release APKs must always be signed with the same key, or they won't
install over earlier versions. Make the key once, and store it as GitHub secrets, with:

```bash
packaging/android/setup-signing.sh
```

It asks for a password, makes `~/.android/tsundoku-release.jks` (or reuses it) and sets the
`ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and
`ANDROID_KEY_PASSWORD` secrets. Back up the keystore and its password outside the repository.

With the secrets in place, every push to `master` builds a signed APK (the *Android release
APK* workflow; download it from the run's artifacts), as does *Run workflow* on that page, and
each tagged release attaches one. To sign a local build, set `TSUNDOKU_KEYSTORE` (the file's
path), `TSUNDOKU_KEYSTORE_PASSWORD`, `TSUNDOKU_KEY_ALIAS` and `TSUNDOKU_KEY_PASSWORD`, in the
environment or `~/.gradle/gradle.properties`, and run `./gradlew assembleRelease`; without them
the release APK is unsigned.

## License

Licensed under the GNU General Public License v3.0 or later. See [LICENSE](LICENSE) for details.

The reader's dictionary uses the [JMdict](https://www.edrdg.org/wiki/JMdict-EDICT_Dictionary_Project.html)
dictionary file, the property of the
[Electronic Dictionary Research and Development Group](https://www.edrdg.org/), used in
conformance with the Group's [licence](https://www.edrdg.org/edrdg/licence.html) (CC BY-SA 4.0).
It is downloaded on request and not included, apart from a few entries used as test data.

## Contributing

Contributions are welcome! Please feel free to submit a Pull Request.

## Acknowledgments

Inspired by the original Python-based syosetu_grabber project.
