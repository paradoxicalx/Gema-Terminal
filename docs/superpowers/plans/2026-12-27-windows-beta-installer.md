# Windows Beta Installer Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A person with Windows can install Gema from one file without administrator rights and update it in Settings → About.

**Architecture:** The app first becomes a proper Windows program. An Inno Setup script packs it, driven by one PowerShell build script that both CI and releases use. `gema-update` gets a Windows path that hands the verified installer over to setup and quits. The release workflow drafts both packages and the owner's computer signs one `update.json` for both.

**Tech Stack:** Rust 1.99.1, Iced 0.14, Inno Setup 6.7.1, PowerShell 7, GitHub Actions (`windows-2025`), Bash.

**Spec:** `docs/superpowers/specs/2026-12-27-windows-beta-installer-design.md`

## Global Constraints

- Installer file: `gema-terminal_X.Y.Z_x64-setup.exe`. Manifest key: `windows-x86_64`.
- Installs to `%LOCALAPPDATA%\Programs\Gema Terminal`, program file `gema-terminal.exe`, never elevated. Windows 10 1809 (`10.0.17763`) or newer, x64.
- Data folder on Windows: `%LOCALAPPDATA%\gema-terminal`. Uninstalling never touches it or Credential Manager.
- Setup never forces Gema to close.
- No `unsafe` outside `gema-fs`. No secret and no signing key in the repository, CI or GitHub.
- Behaviour on Linux and macOS stays the same unless a task says otherwise.
- Commits name only the owner as author and committer, without trailers.
- Every task ends with `cargo fmt --all -- --check`, `cargo clippy --locked --all-targets -- -D warnings` and `cargo test --locked` passing on Linux, then on all three systems in CI. Locally set `TMPDIR` to a folder on the disk, because `/tmp` is small.

## Review Focus

1. The user name has a space or a non-ASCII letter: installing, starting and updating work. (Task 4 test)
2. Two Gema windows or processes are open during an update: setup waits and asks, nothing is half replaced. (Task 4 test)
3. Setup cannot start, for example because Windows blocks it: Gema stays open and shows why. (Task 5 test)
4. The downloaded installer is changed between check and start: it is not started. (Task 5 test)
5. A manifest without a Windows entry, or an old Linux version reading the new one: a clear message, or no change. (Task 5 test)

---

### Task 1: Gema as a window program

**Files:**
- Create: `packaging/gema-terminal.svg`, `packaging/windows/make-icon.py`, `packaging/windows/gema-terminal.ico`, `crates/gema-app/build.rs`
- Modify: `crates/gema-app/src/main.rs`, `crates/gema-app/Cargo.toml`, `crates/gema-ai/src/hermes.rs`, `packaging/linux/build-deb.sh`, `.github/workflows/app-smoke.yml`

**Interfaces:**
- Produces: `fn background_command(program: impl AsRef<OsStr>) -> Command` in `hermes.rs`; `packaging/windows/gema-terminal.ico`, also used by Task 4.

- [ ] **Step 1: See the problem.** In `app-smoke.yml`, set `CARGO_PROFILE_DEV_DEBUG_ASSERTIONS: false` for the Windows job, so that the test program is built like a release in this respect. The walk already opens local terminals and waits for the output of a command, which proves that they still work without a console. Push; look at `desktop.png` of Windows.
  Expected: a console window beside Gema.
- [ ] **Step 2: Window program.** First line of `main.rs`: `#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]`.
- [ ] **Step 3: Quiet helpers.** `background_command` sets `CREATE_NO_WINDOW` (`0x0800_0000`) through `std::os::windows::process::CommandExt` on Windows and changes nothing elsewhere. Use it for all `Command::new` calls in `hermes.rs`. Chromium and setup are window programs and need nothing.
- [ ] **Step 4: Icon and version.** Move the SVG text out of `build-deb.sh` into `packaging/gema-terminal.svg` and install it from there. `make-icon.py` (standard library and `rsvg-convert`) writes an ICO with PNG entries of 16, 24, 32, 48, 64, 128 and 256 pixels; commit the result. `build.rs` embeds icon, `ProductName` "Gema Terminal" and the package version with `winresource = "0.1"`, a build dependency under `[target.'cfg(windows)'.build-dependencies]`. If Inno Setup or the resource compiler refuses small PNG entries, write those below 256 as bitmaps.
- [ ] **Step 5: Check.** `packaging/linux/build-deb.sh` still produces the same icon files (`dpkg-deb -c`, compare the PNG hashes with those of the 1.2.1 package). Push; look at the Windows pictures.
  Expected: no console window, the Gema icon in the taskbar, and the walk still reaches `SMOKE DONE`.
- [ ] **Step 6: Commit** `feat(app): run as a window program on Windows`

### Task 2: File dialogs on Windows

**Files:**
- Modify: `crates/gema-app/src/state.rs` (`ImportBrowseFile`, `BrowseKeyFile`, `run_native_picker`), `crates/gema-app/Cargo.toml`

**Interfaces:**
- Changes: `Message::ImportBrowseFilePicked(NativePickerOutcome)`, `Message::BrowseKeyFilePicked(NativePickerOutcome)`.
- Produces: `fn filter_extensions(filter: &str) -> (&str, Vec<&str>)`, from the zenity form to name and extensions.

- [ ] **Step 1: Failing tests**

```rust
#[test]
fn dialog_filters_are_understood() {
    assert_eq!(
        filter_extensions("Vault Backup (*.gema.json *.json) | *.gema.json *.json"),
        ("Vault Backup (*.gema.json *.json)", vec!["gema.json", "json"])
    );
    assert_eq!(filter_extensions("Anything"), ("Anything", vec![]));
}

#[test]
fn every_browse_button_says_when_there_is_no_dialog() {
    for message in [
        Message::ImportBrowseFilePicked(NativePickerOutcome::Unavailable),
        Message::BrowseKeyFilePicked(NativePickerOutcome::Unavailable),
    ] {
        let mut app = test_app();
        let before = app.toasts.len();
        let _ = app.update(message);
        assert_eq!(app.toasts.len(), before + 1);
    }
}

#[test]
fn cancelling_a_browse_dialog_changes_nothing() {
    for message in [
        Message::ImportBrowseFilePicked(NativePickerOutcome::Cancelled),
        Message::BrowseKeyFilePicked(NativePickerOutcome::Cancelled),
    ] {
        let mut app = test_app();
        let before = app.toasts.len();
        let _ = app.update(message);
        assert_eq!(app.toasts.len(), before);
    }
}
```

They go into the tests of `state.rs`, which has `test_app()`.

- [ ] **Step 2: Run** `cargo test -p gema-app dialog`. Expected: does not compile, `filter_extensions` is missing.
- [ ] **Step 3: One path for all dialogs.** Replace both hand-written `zenity`/`kdialog` blocks with `spawn_native_picker` (`OpenFile { filter: None }`, same titles; the key dialog starts in `key_import_dir`). Handle both results with `apply_native_picker_outcome`.
- [ ] **Step 4: Windows dialog.** `run_native_picker` gets a `#[cfg(windows)]` version with `rfd::FileDialog` (`rfd = { version = "0.18", default-features = false }` under `[target.'cfg(windows)'.dependencies]`): title, start folder and file name from `resolve_picker_initial_path`, filter from `filter_extensions` plus "All files". `None` is `Cancelled`. The current body becomes `#[cfg(not(windows))]`.
- [ ] **Step 5: Run** the tests. Expected: PASS. The dialog itself cannot be tested by a machine; it goes on the checklist in Task 7.
- [ ] **Step 6: Commit** `fix(app): open file dialogs on Windows`

### Task 3: Data folder that stays on the computer

**Files:**
- Modify: `crates/gema-app/src/paths.rs:9-55`

**Interfaces:**
- Changes: the fourth parameter of `resolve_data_dir_from` becomes `local_app_data`, read from `LOCALAPPDATA`.

- [ ] **Step 1: Failing test**

```rust
#[cfg(windows)]
#[test]
fn data_does_not_roam_on_windows() {
    let path = |local, profile| resolve_data_dir_from(None, None, None, local, profile);
    assert_eq!(
        path(Some(r"D:\Local"), Some(r"C:\Users\u")),
        PathBuf::from(r"D:\Local\gema-terminal")
    );
    assert_eq!(
        path(None, Some(r"C:\Users\u")),
        PathBuf::from(r"C:\Users\u\AppData\Local\gema-terminal")
    );
}
```

- [ ] **Step 2: Run in CI on Windows.** Expected: FAIL, the second path contains `Roaming`.
- [ ] **Step 3: Implement:** `LOCALAPPDATA`, else `USERPROFILE\AppData\Local`. No move of old data: no Windows version was released.
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit** `fix(app): keep Windows data on this computer`

### Task 4: The installer

**Files:**
- Create: `packaging/windows/gema.iss`, `packaging/windows/build-installer.ps1`, `packaging/windows/test-installer.ps1`, `.github/workflows/windows-installer.yml`

**Interfaces:**
- Produces: `build-installer.ps1 [-Version X.Y.Z] [-SkipBuild]` writes `dist/gema-terminal_X.Y.Z_x64-setup.exe`. Setup accepts `/SILENT /UPDATE=1`: wait for Gema, install, start it again. The workflow supports `workflow_call`, `workflow_dispatch` and pull requests that touch `packaging/windows/**`, `crates/gema-update/**` or itself, and uploads the artifact `windows-installer`.

- [ ] **Step 1: Write `test-installer.ps1` first.** It takes the installer and an older one made with `-SkipBuild -Version 0.0.1`, sets `GEMA_DATA_DIR` to a new folder named `Gema tést`, and fails at the first of these that is not true:
  1. `/VERYSILENT` exits with 0 without elevation; `gema-terminal.exe`, `unins000.exe` and both `*-OFL.txt` exist in the program folder.
  2. The file version is the workspace version. The file does not contain the text `vcruntime140` in ASCII.
  3. The program still runs 10 seconds after the start and `vault.db` exists.
  4. With two Gema processes running, setup with `/SILENT /UPDATE=1` is still waiting after 5 seconds and the version registered for uninstalling is still `0.0.1`. After ending one it still waits. After ending both it finishes, the version is the new one, and Gema runs again.
  5. The hash of `vault.db`, taken while Gema is closed, is the same before and after installing over it.
  6. After uninstalling silently, the program folder and the Start menu entry are gone and `vault.db` is there.
  7. All of this also works with a program folder whose path has a space and `é` (`/DIR=`).
- [ ] **Step 2: Workflow and build script.** `build-installer.ps1` reads the version from `Cargo.toml`, sets `RUSTFLAGS=-C target-feature=+crt-static`, runs `cargo build --release --locked -p gema-app`, then `ISCC.exe /DAppVersion=…`. Run it with an empty `gema.iss`.
  Expected: the workflow fails at building the installer.
- [ ] **Step 3: `gema.iss`.** Fixed `AppId`, `PrivilegesRequired=lowest`, `DefaultDirName={localappdata}\Programs\Gema Terminal`, `DisableDirPage=yes`, `MinVersion=10.0.17763`, `ArchitecturesAllowed=x64compatible`, `ArchitecturesInstallIn64BitMode=x64compatible`, `CloseApplications=no`, Start menu entry, desktop icon as an unticked task, license texts, icon from Task 1.
  Waiting, in `[Code]`: Gema counts as running while the installed program file cannot be opened for writing. `PrepareToInstall` checks this; with `/UPDATE=1` it first waits up to 30 seconds without a message. Then a Retry/Cancel message "Gema is still running. Close it to continue." Cancel ends setup and changes nothing. `InitializeUninstall` asks the same way.
  Start afterwards: for `/UPDATE=1` always, otherwise a ticked box on the last page. After an uninstall that is not silent, a message says that hosts, settings and saved passwords were kept, names the data folder and says that saved passwords are in Credential Manager.
- [ ] **Step 4: Run the workflow.** Expected: all checks of Step 1 pass. Keep a picture of the wizard and look at it.
- [ ] **Step 5: Commit** `feat(packaging): add a Windows installer`

After this task the artifact `windows-installer` can go to testers.

### Task 5: Updates on Windows

**Files:**
- Create: `crates/gema-update/src/install/linux.rs` (moved code), `crates/gema-update/src/install/windows.rs`
- Modify: `crates/gema-update/src/install.rs`, `crates/gema-update/src/tests.rs`, `crates/gema-app/src/updates.rs`

**Interfaces:**
- Keeps: `can_install() -> bool`, `async fn install(&Release, &Path) -> Result<(), UpdateError>`.
- Produces: `pub const REPLACES_RUNNING_APP: bool` (true on Windows: `install` only starts setup, and the app has to quit), `UpdateStatus::Ready(Release, PathBuf)`, `UpdateMsg::InstallReady`, field `UpdateState::quits_to_install: bool` set from the constant so that tests can set it on any system.
- `windows.rs`: `fn open_verified(path: &Path, installer: &Installer) -> Result<File, UpdateError>`, opened with `share_mode(FILE_SHARE_READ)` (value 1).

- [ ] **Step 1: Failing tests of the app, on every system**

```rust
#[test]
fn on_windows_installing_is_a_second_click_and_then_the_app_quits() {
    let mut app = app();
    app.updates.quits_to_install = true;
    checked(&mut app, false, Ok(Some(release())));
    send(&mut app, UpdateMsg::Install);
    send(&mut app, UpdateMsg::Downloaded(Ok(PathBuf::from("x"))));
    assert!(matches!(app.updates.status, UpdateStatus::Ready(..)));
    send(&mut app, UpdateMsg::InstallReady);
    assert!(matches!(app.updates.status, UpdateStatus::Installing(_)));
    // Setup did not start: Gema stays open and says why.
    send(&mut app, UpdateMsg::Installed(Err(UpdateError::Install("blocked".into()))));
    assert!(matches!(app.updates.status, UpdateStatus::Failed(..)));
}

#[test]
fn installing_without_a_finished_download_does_nothing() {
    let mut app = app();
    checked(&mut app, false, Ok(Some(release())));
    send(&mut app, UpdateMsg::InstallReady);
    assert!(matches!(app.updates.status, UpdateStatus::Available(_)));
}
```

  `UpdateStatus::can_check` must be false for `Ready`.
- [ ] **Step 2: Failing tests of `gema-update`.** In `tests.rs`: one signed manifest with a Linux and a Windows entry gives each platform its own file, and a manifest with only the Linux entry gives `installer: None` for `windows-x86_64`. In `windows.rs`, only on Windows, with a copy of `%SystemRoot%\System32\hostname.exe` as the installer: a right hash starts it; one changed byte or a wrong size gives `BadFile` and starts nothing; while the file from `open_verified` lives, opening it for writing and renaming it both fail; a text file with a right hash gives `UpdateError::Install`.
- [ ] **Step 3: Run.** Expected: does not compile, then FAIL.
- [ ] **Step 4: Implement `gema-update`.** Windows `can_install`: the program is called `gema-terminal.exe` and `unins000.exe` is next to it. `install`: `open_verified`, start the installer with `/SILENT /UPDATE=1` while the file is open, do not wait for it. On an error, delete the package. macOS keeps `can_install() == false`.
- [ ] **Step 5: Implement the app.** With `quits_to_install`: `Downloaded(Ok)` gives `Ready` with the button "Install and restart" and the text "Gema closes to install the update. All open sessions end."; `Installed(Ok)` calls `app.quit()`. The text for `Available` mentions the administrator password only without `quits_to_install`. Remove old files from the `updates` folder before a download, since setup cannot delete itself.
- [ ] **Step 6: Run on all systems.** Expected: PASS; the four existing update tests are unchanged.
- [ ] **Step 7: Commit** `feat(update): install updates on Windows`

### Task 6: One release for both systems

**Files:**
- Create: `packaging/release/test-release-scripts.sh`
- Modify: `.github/workflows/release.yml`, `.github/workflows/ci.yml`, `packaging/release/prepare-release.sh`, `packaging/release/publish-release.sh`

**Interfaces:**
- Changes: `prepare-release.sh NOTES.txt [--deb FILE] [--windows FILE]`.

- [ ] **Step 1: Failing test.** `test-release-scripts.sh` makes a throwaway key pair (`GEMA_SIGNING_KEY`, `GEMA_UPDATE_PUBKEY`), a tiny `.deb` with `dpkg-deb` and a fake `gema-terminal_9.9.9_x64-setup.exe`. It checks that `update.json` has both entries with the right name, size and SHA-256, that the signature is valid, that `--windows` with a file for `9.9.8` is refused and signs nothing, and that without `--windows` there is only the Linux entry. Run by the Linux test job in `ci.yml`.
- [ ] **Step 2: Run.** Expected: FAIL, unknown option.
- [ ] **Step 3: `prepare-release.sh`.** Add `--windows`. The name must be exactly `gema-terminal_${VERSION}_x64-setup.exe`, with the version of the `.deb`. Copy it to the output folder too.
- [ ] **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: `release.yml`.** Job `windows` calls `windows-installer.yml` after `checks`. The job that creates the draft needs it, downloads the artifact with `actions/download-artifact` (pinned to `9000827ccba6bdab643e8b6fd33ac0654aef8333`, v8.0.2), checks its name against the version, attests both files and puts both into the draft. The attestation stays in this workflow, because `publish-release.sh` accepts only `release.yml` as the signer.
- [ ] **Step 6: `publish-release.sh`.** Download both files, require both, run the existing attestation check for each, pass both to `prepare-release.sh`.
- [ ] **Step 7: Prove it without a release.** Run `shellcheck` on the scripts. The first real run is the draft of 1.3.0, which stays invisible until the owner signs it.
- [ ] **Step 8: Commit** `ci: release the Windows installer with the Linux package`

### Task 7: Tell people, and final check

**Files:**
- Create: `docs/windows-beta-checklist.md`
- Modify: `README.md`, `AGENTS.md`, `crates/gema-app/src/views/settings.rs:1352`

- [ ] **Step 1: About.** On Windows the line reads `Version X.Y.Z (Windows beta)`.
- [ ] **Step 2: README.** Platform table: Windows is "Beta". Install section for Windows: download, compare the SHA-256 (`Get-FileHash`), the SmartScreen warning with *More info → Run anyway*, and that computers with Smart App Control cannot run the beta. Never suggest switching a protection off. Data folder for Windows. "Updating" for both systems.
- [ ] **Step 3: Checklist** for testers without technical knowledge, each point as "do this, you should see that": install, start, local terminal, SSH with password and with key, saved password after a restart, SFTP, every Browse button, copy and paste, keyboard layout and input method, scaling of 125–200% and two monitors, serial port, security key, update, uninstall. It says what to send with a report and to leave out passwords, addresses and vault files.
- [ ] **Step 4: AGENTS.md.** Commands for the installer; rule 3.2.9 describes both ways: on Linux the check of root's own copy, on Windows the check of the file that is held open until setup has started, without elevation. Phase 9 status.
- [ ] **Step 5: Full check** on all three systems, installer workflow included, then one review by a fresh reviewer over the whole branch.
- [ ] **Step 6: Commit** `docs: describe the Windows beta`

The version bump to 1.3.0, the merge, the tag and the publishing each wait for the owner.
