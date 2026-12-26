# Multi-OS Foundation and Security Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Gema passes lint and tests on Linux, Windows and macOS for every change, and its private files, secrets and path rules hold on all three.

**Architecture:** CI on three systems comes first, so later tasks are proven where they matter. A new crate `gema-fs` owns private files. `gema-storage` splits long secrets on Windows behind the unchanged `SecretStore` trait. Path rules become functions that take the system as a parameter, so every system's rules are tested everywhere.

**Tech Stack:** Rust 1.99.1, `windows-sys` 0.61, `windows-native-keyring-store` 1.1, `keyring-core` 1.1, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-26-multi-os-foundation-security-design.md`

## Global Constraints

- `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass on `ubuntu-24.04`, `windows-2025` and `macos-15` before the next task starts.
- Secrets live only in the OS keychain, in `Zeroizing` buffers, and never appear in logs or error messages.
- `unsafe` only in `crates/gema-fs`. No `allow` and no disabled test to get CI green.
- Private directories are `0700`, private files `0600`; on Windows, full control for the current user and SYSTEM only, with inheritance from the parent off.
- Existing Linux data and stored secrets keep working without migration.
- Code, comments and commits are in English. Commits name only the owner: no `Co-Authored-By`, no tool names.
- Work on branch `feat/multi-os-foundation` with a draft pull request, because `ci.yml` runs on pull requests.

## Review Focus

1. Typing `exit` in a local Windows shell: the session must report that it ended. The Windows console keeps the output pipe open after the program exits, so today's reader may wait forever (Task 1).
2. Replacing an RSA key with a short one on Windows: the old parts must be gone (Task 4).
3. Exporting over an existing file with open permissions: it must be private before new content is written (Task 3).
4. A long secret with emoji or accents at a split point must come back unchanged (Task 4).
5. Moving through folders in the SFTP local pane on Windows: returned paths must be accepted again and show no `\\?\` (Task 5).

## Files

| File | Responsibility |
| --- | --- |
| `crates/gema-fs/src/{lib,unix,windows}.rs` (new) | Private directories and files |
| `crates/gema-storage/src/split_secret.rs` (new) | Splitting, joining, write order |
| `crates/gema-app/src/ai_files.rs` (new) | Local reads and writes of the AI file tools |
| `crates/gema-storage/src/secrets.rs` | Windows entries with `Local` persistence |
| `crates/gema-sftp/src/{policy,local_fs}.rs` | Path rules and refusals |
| `crates/gema-protocols/src/lib.rs` | Local terminal on Windows |
| `crates/gema-app/src/input.rs` | Shortcut labels |
| `.github/workflows/ci.yml` | Three systems |

For quick local feedback on code without C dependencies, once:
`rustup target add x86_64-pc-windows-msvc aarch64-apple-darwin --toolchain 1.99.1`,
then `cargo check -p gema-fs --target x86_64-pc-windows-msvc`. This does not replace CI.

---

### Task 1: Three systems in CI, local terminal on Windows

**Files:**
- Modify: `.github/workflows/ci.yml`, `crates/gema-protocols/src/lib.rs`, `crates/gema-protocols/src/serial.rs:405`, `crates/gema-app/src/session_logger.rs:3`, `crates/gema-ai/src/hermes.rs:405-421`, `crates/gema-app/src/state.rs:21093-21098`

**Interfaces:**
- Produces: jobs `lint` and `test` with matrix `os: [ubuntu-24.04, windows-2025, macos-15]`; `LocalPtySession`'s public API is unchanged.

- [ ] **Step 1: Extend `ci.yml`.** Both jobs use the matrix with `fail-fast: false` and `defaults.run.shell: bash`. `cargo fmt` runs on Ubuntu only. On macOS, `lint` also runs `rustup target add x86_64-apple-darwin` and `cargo check --locked -p gema-app --target x86_64-apple-darwin`.
- [ ] **Step 2: Create the branch, push it, open a draft PR.** Expected: Windows and macOS fail with exactly the failures listed in the spec, Ubuntu passes. This is the failing test for the steps below.
- [ ] **Step 3: Fix the small ones.** Put `#[cfg(unix)]` on the `timeout` import in `serial.rs`. In `session_logger.rs`, import `std::fs` only where it is used. In the broadcast test, choose `Modifiers::LOGO | Modifiers::SHIFT` when `cfg!(target_os = "macos")`, otherwise `CTRL | SHIFT`. The Hermes test writes `hermes.cmd` with `@echo Hermes Agent v0.9.4` on Windows.
- [ ] **Step 4: Port the three terminal tests.** Add a test helper `fn shell(script: &str) -> LocalPtyConfig` (`/bin/sh -c` or `cmd.exe /D /C`) and a helper that feeds output to a `TerminalEngine` and answers `ESC[6n` with `ESC[1;1R`. Assertions stay: `hello-gema` with exit code 0, `ping-42` with exit code 0 after a resize to 100x32, and `15000` visible at the end. Windows scripts:

```text
echo hello-gema
echo ping-42\r\nexit\r\n            (typed into an interactive cmd.exe)
for /L %i in (1,1,15000) do @echo %i
```

- [ ] **Step 5: Push.** If the Windows tests time out waiting for `Exited`, that is Review Focus 1: fix it in Step 6. If they pass, skip Step 6.
- [ ] **Step 6: Report exit on Windows.** Hold the master as `Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>`. On Windows a second thread waits for the child and then takes and drops the master, which closes the console and ends the reader. `Exited(code)` is still sent once, after all output. The Windows reader keeps draining after the receiver is gone, so closing cannot block. `resize` after exit returns `GemaError::ChannelClosed`. Unix behaviour stays as it is.
- [ ] **Step 7: Push.** Expected: `lint` and `test` pass on all three systems.
- [ ] **Step 8: Commit** as `ci: test on Windows and macOS` and `fix(protocols): report the end of local sessions on Windows` (only if Step 6 was needed).

### Task 2: Shortcut labels per system

**Files:**
- Modify: `crates/gema-app/src/input.rs`, `crates/gema-app/src/state.rs:12823-12825`, `crates/gema-app/src/views/terminal.rs:1075-1078`, `crates/gema-app/src/views/sftp.rs:2720-2724`

**Interfaces:**
- Produces: `pub enum ShortcutHint { Broadcast, SplitRight, SplitDown, EditorSave, EditorFind, EditorFormat }` and `pub fn shortcut_hint(hint: ShortcutHint, is_macos: bool) -> &'static str`

- [ ] **Step 1: Write the failing test** `shortcut_hints_match_the_platform` in `input.rs`, asserting every row for both systems:

| Hint | macOS | Others |
| --- | --- | --- |
| Broadcast | `⌘⇧B` | `Ctrl+Shift+B` |
| SplitRight | `⌘D` | `Ctrl+Shift+D` |
| SplitDown | `⌘⇧D` | `Ctrl+Shift+E` |
| EditorSave | `⌘S` | `Ctrl+S` |
| EditorFind | `⌘F` | `Ctrl+F` |
| EditorFormat | `⌥⇧F` | `Shift+Alt+F` |

- [ ] **Step 2: Run** `cargo test -p gema-app shortcut_hints`. Expected: does not compile, `shortcut_hint` not found.
- [ ] **Step 3: Implement it** and use it in the three views in place of the fixed text.
- [ ] **Step 4: Run it again.** Expected: PASS. `grep -rn '"[^"]*Ctrl+Shift+[BDE]' crates/gema-app/src` finds only `input.rs` and `views/settings.rs`.
- [ ] **Step 5: Commit** as `fix(app): show macOS shortcuts on macOS`.

### Task 3: Private files on every system

**Files:**
- Create: `crates/gema-fs/Cargo.toml`, `crates/gema-fs/src/lib.rs`, `unix.rs`, `windows.rs`
- Modify: root `Cargo.toml` (member, default member, workspace dependency); `crates/gema-app/src/paths.rs`, `crates/gema-app/src/session_logger.rs:213`, `crates/gema-ai/src/audit.rs:93`, `crates/gema-storage/src/migrations.rs:279-385`, `crates/gema-browser/src/cdp.rs:1180`, `crates/gema-update/src/lib.rs:212`

**Interfaces:**
- Produces, all returning `std::io::Result`:

```rust
pub enum CreateMode { Truncate, Append, CreateNew }
pub fn ensure_private_dir(path: &Path) -> io::Result<()>;
pub fn create_private_file(path: &Path, mode: CreateMode) -> io::Result<File>;
pub fn restrict_file(path: &Path) -> io::Result<()>;
#[cfg(any(test, feature = "test-utils"))]
pub fn assert_private(path: &Path); // panics with what it found
```

- [ ] **Step 1: Write the failing tests** in `gema-fs`, run on every system:
  - `new_directory_and_its_children_are_private`: after `ensure_private_dir`, the directory passes `assert_private`. On Windows, a file made inside it with `std::fs::write` passes too.
  - `new_file_is_private`: for each `CreateMode`.
  - `existing_open_file_is_private_before_it_is_written`: make a file with `std::fs::write` (`0644` on Unix), open it with `Truncate`, and check `assert_private` and length 0 before writing anything.
  - `append_keeps_content` and `create_new_refuses_an_existing_file` (`ErrorKind::AlreadyExists`, content untouched).
  - `restrict_file_reports_a_missing_file`: `ErrorKind::NotFound`.
- [ ] **Step 2: Run** `cargo test -p gema-fs`. Expected: does not compile.
- [ ] **Step 3: Implement Unix.** Open with mode `0600` and without `truncate`, set permissions on the open file, then `set_len(0)` for `Truncate`. If restricting fails on a file this call created, remove it. `assert_private` checks `0700` or `0600`.
- [ ] **Step 4: Implement Windows** with `windows-sys` features `Win32_Foundation`, `Win32_Security`, `Win32_Security_Authorization`, `Win32_Storage_FileSystem`, `Win32_System_Threading`.
  - Access list from this text, with the process user's SID; leave out `OICI` for files: `D:P(A;OICI;FA;;;<SID>)(A;OICI;FA;;;SY)`
  - Before creating anything, read the volume's flags. Without `FILE_PERSISTENT_ACLS`, return `ErrorKind::Unsupported` with: `this drive cannot restrict who reads the file; choose a folder on an NTFS drive`
  - Files: `CreateFileW` with that descriptor and `WRITE_DAC`, then `SetSecurityInfo` on the handle, then truncate. `Append` asks for `FILE_APPEND_DATA` instead of write access.
  - Directories: create, then `SetNamedSecurityInfoW` with `PROTECTED_DACL_SECURITY_INFORMATION`.
  - Free every buffer through a small guard type. Each `unsafe` block has a `// SAFETY:` line.
  - `assert_private` reads the list back: exactly the user and SYSTEM; the item itself is protected, or its entries are inherited from a private directory.
- [ ] **Step 5: Move the callers over.** Delete their `#[cfg(unix)]` permission code and `set_unix_mode`. `write_private_file` keeps its signature and does not change its parent folder. The updater wraps the file with `tokio::fs::File::from_std`. Error messages keep the path.
- [ ] **Step 6: Replace the `#[cfg(unix)]` mode checks in tests** with `gema_fs::assert_private` (dev-dependency with `test-utils`): `paths.rs:198`, `session_logger.rs:321`, `state.rs:20964`, `20996`, `21513`, `audit.rs:214`, `storage_integration.rs:23`, `gema-update/src/tests.rs:76`. Add `export_over_an_open_file_becomes_private` in `paths.rs`.
- [ ] **Step 7: Run** the full local checks, then push. Expected: green on three systems. `grep -rn "from_mode" crates` finds only `gema-fs`, `gema-server`, `local_chmod`, and tests that set up a program or a remote file.
- [ ] **Step 8: Commit** as `feat(fs): keep private files owner-only on Windows`.

### Task 4: Long secrets and real keychains

**Files:**
- Create: `crates/gema-storage/src/split_secret.rs`, `crates/gema-storage/tests/os_keychain.rs`
- Modify: `crates/gema-storage/src/{lib,secrets}.rs`, `crates/gema-storage/Cargo.toml`, `.github/workflows/ci.yml`

**Interfaces:**
- Produces (crate-private):

```rust
pub(crate) const MAX_UNITS: usize = 1280; // UTF-16 units per entry
pub(crate) const MAX_PARTS: usize = 64;
pub(crate) trait RawEntries {
    fn set(&self, name: &str, value: &str) -> Result<(), GemaError>;
    fn get(&self, name: &str) -> Result<Option<Zeroizing<String>>, GemaError>;
    fn delete(&self, name: &str) -> Result<(), GemaError>; // missing is Ok
}
pub(crate) fn set_split(raw: &dyn RawEntries, key: &str, value: &str) -> Result<(), GemaError>;
pub(crate) fn get_split(raw: &dyn RawEntries, key: &str) -> Result<Option<Zeroizing<String>>, GemaError>;
pub(crate) fn delete_split(raw: &dyn RawEntries, key: &str) -> Result<(), GemaError>;
```

Marker: `gema-split:v1:<generation>:<count>:<sha256 hex>`. Part name: `<key>#<generation>#<index>`, with a random UUID as generation.

- [ ] **Step 1: Write the failing tests** against a fake `RawEntries` that refuses values over 1280 units and can fail at the Nth write:
  - `short_values_use_one_entry`: 1280 units give one entry holding the value itself.
  - `long_values_round_trip`: 1281 units, 3369 ASCII characters, and 2000 emoji (`"🔑"`) return unchanged.
  - `interrupted_write_keeps_the_old_value`: fail at every write position in turn; `get_split` returns the old value.
  - `replacing_removes_old_parts`: long to short leaves exactly one entry; long to long leaves only the new generation.
  - `damage_is_an_error`: a missing part, a changed part, and a marker with an unknown version return `Err`, never `Ok(None)`.
  - `delete_can_be_repeated`: fail halfway, delete again, no entries left.
  - `marker_lookalikes_are_values`: `"gema-split:v1:x:1:y"` round-trips.
  - `too_long_is_refused`: more than 64 parts returns `GemaError::Validation` and writes nothing.
- [ ] **Step 2: Run** `cargo test -p gema-storage split_secret`. Expected: does not compile.
- [ ] **Step 3: Implement** in the order the spec gives. Never cut a surrogate pair. If removing old parts fails after the new value is saved, log a warning without the key's value and return `Ok`. Errors name no part of the secret.
- [ ] **Step 4: Run it again.** Expected: PASS.
- [ ] **Step 5: Connect it on Windows.** Under `cfg(windows)`, `OsKeyringStore` implements `RawEntries` using `keyring_core::Entry::new_in_store_with_modifiers` with `{"persistence": "Local"}` and calls the three functions. On other systems compile the module for tests only. Add the two crates as Windows-only dependencies.
- [ ] **Step 6: Write `os_keychain.rs`.** Test `saves_reads_replaces_and_deletes_real_secrets`, `#[ignore = "touches the real OS keychain; run in CI"]`: under `gema-ci-test:<uuid>`, save and read a short password, replace it with a 3369-character value, read it, delete it, read `None`. Delete in a `Drop` guard. On Windows also check that persistence is `Local`.
- [ ] **Step 7: Run it in CI** on Windows and macOS: `cargo test --locked -p gema-storage --test os_keychain -- --ignored`. On macOS first create, unlock and select a temporary keychain with `security`, and delete it in an `always()` step.
- [ ] **Step 8: Push.** Expected: green, and the logs show `1 passed` for this test on both systems.
- [ ] **Step 9: Commit** as `feat(storage): store long secrets in Windows Credential Manager`.

### Task 5: Path rules per system

**Files:**
- Modify: `crates/gema-sftp/src/policy.rs`, `crates/gema-sftp/src/local_fs.rs:63-117`, `crates/gema-app/src/state.rs:17455`

**Interfaces:**
- Produces:

```rust
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Os { Linux, MacOs, Windows }                       // Os::current()
pub(crate) fn rule_form(path: &str, os: Os) -> String;             // `/`, no `\\?\`, folded case
pub(crate) fn windows_refusal(raw: &str, home: &str) -> Option<&'static str>;
pub fn list_local_dir(path: &Path, home: &Path) -> Result<(String, Vec<FileEntry>), GemaError>;
```

`assert_local_{read,write,open}_allowed` keep their signatures.

- [ ] **Step 1: Write the failing table tests**, run on every system through the `os` parameter:
  - macOS: `/private/etc/sudoers` not readable; `/private/etc/hosts`, `/Library/LaunchDaemons/x.plist` and `~/.ZSHRC` not writable; `~/Library/Keychains/login.keychain-db` neither.
  - Windows, neither readable nor writable: `C:\Users\u\AppData\Roaming\Microsoft\Credentials\X`, the same under `Local`, `...\Microsoft\Protect\X`, `...\Roaming\gcloud\x`, `...\Roaming\GitHub CLI\hosts.yml`, `C:\Windows\System32\config\SAM`.
  - Windows, readable but not writable: `C:\Windows\x.txt`, `C:\Program Files\x`, `C:\Program Files (x86)\x`, `C:\ProgramData\x`, a file in a `Start Menu\Programs\Startup` folder, `...\Documents\PowerShell\Microsoft.PowerShell_profile.ps1`, and `...\WindowsPowerShell\profile.ps1`.
  - Windows, allowed: `C:\Users\u\Documents\notes.txt`, `D:\work\a.txt`.
  - `windows_refusal` refuses `\\server\share\x`, `//server/share`, `\\?\C:\x`, `\\.\COM1`, `C:file`, `C:\a\id_rsa::$DATA`, `C:\a\.bashrc.`, `C:\a \b`, `C:\a\NUL`, `C:\a\com1.txt`. It accepts `C:\a\b.txt`, `C:/a/../b`, `Z:\x`, `~\x`, and `\\srv\home\u\x` when home is `\\srv\home\u`.
- [ ] **Step 2: Run** `cargo test -p gema-sftp policy`. Expected: does not compile.
- [ ] **Step 3: Implement.** Match Windows system folders on any drive letter. Match the `AppData` and PowerShell rules by folder names, so redirected folders are covered. `windows_refusal` runs on the raw text before any file system call.
- [ ] **Step 4: Remove `\\?\` from returned paths.** When a drive-letter path resolves to a network path (a mapped drive), check the rules on both forms and return the drive-letter form.
- [ ] **Step 5: Add `listing_returns_paths_that_can_be_opened_again`** in `local_fs.rs`: list a temporary folder, list its subfolder through the returned path, then its parent; no path starts with `\\?\`. On Windows also list `C:\`.
- [ ] **Step 6: Run** `cargo test -p gema-sftp`, then push. Expected: green on three systems.
- [ ] **Step 7: Commit** as `fix(sftp): apply the path policy to Windows and macOS locations`.

### Task 6: AI file tools use the checked path

**Files:**
- Create: `crates/gema-app/src/ai_files.rs`
- Modify: `crates/gema-app/src/state.rs:15333-15375`, `15453-15510`, `18956-18962`

**Interfaces:**
- Consumes: `assert_local_read_allowed`, `assert_local_write_allowed`
- Produces:

```rust
pub fn read_local(path: &str, policy: &PathPolicyContext) -> Result<String, GemaError>;
pub struct LocalWrite { pub path: PathBuf, pub diff: String }
pub fn write_local(path: &str, content: &str, policy: &PathPolicyContext) -> Result<LocalWrite, GemaError>;
```

- [ ] **Step 1: Write the failing tests:** with home in a temporary folder and a different working directory, `write_local("notes/a.txt", ...)` creates `<home>/notes/a.txt` and nothing in the working directory; `read_local("~/notes/a.txt")` returns it; a second write leaves the first content in `<home>/notes/a.txt.gema.bak`; `read_local(".ssh/id_ed25519")` is refused. Do not change the process's working directory: the test's current one already differs from home.
- [ ] **Step 2: Run** `cargo test -p gema-app ai_files`. Expected: does not compile.
- [ ] **Step 3: Implement,** and use it in all three places in `state.rs`. The tool output names the path that was really written. Keep the `Path blocked: ` prefix for refusals.
- [ ] **Step 4: Run** the full local checks. Expected: PASS.
- [ ] **Step 5: Commit** as `fix(ai): open the path that the policy checked`.

### Task 7: Documentation and final check

**Files:**
- Modify: `AGENTS.md`, `README.md:53`

- [ ] **Step 1: Update `AGENTS.md`:** `gema-fs` and its rule (all private files go through it), what rule 3.2.4 means on Windows, split secrets in rule 3.2.1, CI on three systems, and that Windows and macOS builds are tested in CI but not released.
  In `README.md`, the Windows and macOS row says they are built and tested automatically, but have no release yet.
- [ ] **Step 2: Compare with the spec,** section by section, and list anything missing in the pull request.
- [ ] **Step 3: Check the last run:** `lint` and `test` green on three systems, and the keychain test ran on Windows and macOS instead of being skipped.
- [ ] **Step 4: Commit** as `docs: describe the multi-OS rules`, then mark the pull request ready. The owner merges. Ask before deleting `spike/multi-os-ci`.
