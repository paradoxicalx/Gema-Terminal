# AGENTS.md — Gema Terminal

Entry point for any AI agent working in this repository.
Read this file before making changes.

## 1. Project Overview

**Gema** is a cross-platform, **Full Native Rust** desktop SSH and multi-protocol terminal client. It is the native Rust successor to **Lintas** (`/home/dhedhy/Project/Lintas-Terminal`), preserving Lintas's Termius-inspired layout, ergonomic workflow, data compatibility (`.lintas.json`, Go Team Sync wire protocol), and strict security guarantees without Electron/Chromium overhead.

- **Owner Communication Language:** Indonesian (always reply to the product owner in Indonesian).
- **Repository Language:** English for all code, comments, commit messages, UI strings, and technical documentation.

### Current Status (Phases 0–6 Done)

| Phase | Scope | State |
| --- | --- | --- |
| **0** Architecture Spike & Bootstrap | Cargo workspace, headless core (`gema-core`, `gema-term`, `gema-protocols`, `gema-ssh`), **Iced `0.14.0` (`wgpu`) + `alacritty_terminal 0.26.0`** spike (`gema-spike-iced`) | **Done** |
| **1** Foundation & Core SSH / Local Terminal | Vault UI, Hosts/Groups, Keychain, Known Hosts, Tabbed SSH/PTY, Settings, `.lintas.json` & `~/.ssh` Import/Export | **Done** |
| **2** Productivity | Dual-pane SFTP & editor, Split Panes, Snippets (`{{var}}`), Port Forwarding (`-L`/`-R`/`-D`), ProxyJump, SSH Agent, Themes | **Done** |
| **3** Additional Protocols & Networking | Mosh, Telnet, Serial Console, HTTP CONNECT & SOCKS5 Proxy, Startup Snippets, Backspace Remapping, FIDO2 Agent Auth | **Done** |
| **4** Advanced Power Features | `0600` Session Logs, Vault Markdown Notes, Broadcast Input, Command Palette, Autocomplete & History, Server Health Dashboard, Cloud & Ansible Inventory Import | **Done** |
| **5** Zero-Knowledge E2EE Team Sync | `gema-sync` (X25519 + AES-256-GCM + Vault Switcher + real-time WebSocket revision push) & Linux `.deb` packaging (`packaging/linux/build-deb.sh`) | **Done** |
| **6** AI Assistant, Autopilot & Hermes Agent | BYOK Multi-provider AI Sidebar, Fail-Closed Classifier, Per-session Bounded Autopilot & Hermes Agent screen | **Done** |
| **7** Remote Desktop (`gema-remote`) | Pure-Rust VNC (`vnc-rs`: Raw/CopyRect/ZRLE, no Tight) and RDP (`ironrdp`: TLS + NLA, pinned certificates), saved in their own "Remote Desktop" section (separate from Hosts) with an optional SSH host to tunnel through, opt-in clipboard sync and fit-to-window (VNC), adaptive image upload throttling | **Done** (RDP: no clipboard/resize yet) |
| **8** In-app updates (`gema-update`) | Signed update check, download and installation from GitHub releases (Settings → About) as `.deb`, Windows setup or macOS disk image, signing and release scripts in `packaging/release/` | **Done** |
| **9** Windows and macOS | Lint and tests run on all three systems in GitHub Actions, private files (`gema-fs`), long secrets in Credential Manager and path rules per system. Windows has a per-user setup (`packaging/windows/`) that CI installs, updates and removes. macOS has a disk image with one app for Apple and Intel processors (`packaging/macos/`), tested the same way. Missing: code signing on both, and everything a person has to try (`docs/windows-beta-checklist.md`, `docs/macos-beta-checklist.md`) | **In progress** (both beta) |

## 2. Commands & Quality Gates

Always set `RUSTUP_HOME=/home/dhedhy/.rustup` and `CARGO_HOME=/home/dhedhy/.cargo` if running outside the owner's login shell:

| Task | Command |
| --- | --- |
| Format check | `cargo fmt --all -- --check` |
| Lint | `cargo clippy --all-targets -- -D warnings` |
| Test all workspace crates | `cargo test` |
| Test the patched `vnc-rs` copy (`vendor/vnc-rs`, see its `GEMA-CHANGES.md`) | `cargo test -p vnc-rs --lib --tests` |
| Create the update signing key (owner only, once) | `packaging/release/create-signing-key.sh` |
| Release: push tag `vX.Y.Z` (GitHub Actions tests, builds and drafts it), then sign and publish the draft | `packaging/release/publish-release.sh X.Y.Z` |
| Build and sign a release locally, without GitHub Actions (does not upload) | `packaging/release/prepare-release.sh NOTES.txt` |
| Check the release scripts with a throwaway key | `packaging/release/test-release-scripts.sh` |
| Build the Windows setup and install, update and remove it (`windows-installer.yml`; the artifact can go to testers) | `gh workflow run windows-installer.yml --ref BRANCH` |
| Update `THIRD-PARTY-LICENSES.txt` after changing dependencies (CI fails when it is out of date) | `packaging/third-party-licenses.py` |
| Build the macOS disk image and install, update and remove it (`macos-package.yml`; the artifact can go to testers) | `gh workflow run macos-package.yml --ref BRANCH` |
| Redraw the Windows and macOS icons after changing `packaging/gema-terminal.svg` | `packaging/make-icons.py` |
| Test the real keychain of this computer (CI does this on Windows and macOS) | `cargo test -p gema-storage --test os_keychain -- --ignored` |
| Take pictures of every screen on Linux, Windows and macOS (`app-smoke.yml`, not a required check; judge fonts and layout by eye) | `gh workflow run app-smoke.yml --ref BRANCH` |
| Run Phase 0 Iced spike | `cargo run -p gema-spike-iced` |

### Definition of Done

1. **TDD First:** Write a failing test before implementing behavior or fixing a bug whenever testable.
2. **Quality Gates:** `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` all pass, on Linux, Windows and macOS (`ci.yml`). A test that is skipped on one system needs a counterpart there or a comment that says why.
3. **Honest Verification:** Never claim a platform, UI flow, or check works unless actually built and verified.

## 3. Non-Negotiable Rules

### 3.1 Read-Only Reference & Intellectual Property

- **NEVER modify `/home/dhedhy/Project/Lintas-Terminal`.** Treat it strictly as a read-only behavioral, data-model, and edge-case reference.
- **Original Implementation Only:** Never copy code, CSS, icons, logos, images, fonts, or branding from Termius. Only imitate ergonomics, layout, and workflow.

### 3.2 Security & Privacy Invariants

1. **OS Keychain Only (Fail-Closed):** Passwords, private keys, passphrases, AI API keys, and sync bearer tokens must be stored via the OS keychain (`keyring`) and wrapped in `zeroize::Zeroizing` in memory. If the OS keychain is unavailable, prompt at connect time—never fall back to plaintext storage. Credential Manager holds 1280 characters per entry, so `split_secret.rs` splits longer values on Windows; entries there never roam with a domain account.
2. **Never Log Secrets:** Redact credentials in `Debug` implementations and never emit secrets or raw terminal payloads in `tracing` logs.
3. **Strict Host Key Verification:** A known host presenting a key that matches none of its trusted keys is always a **changed key** (red warning, Cancel default). Imports must never silently overwrite trusted keys.
4. **File & Log Permissions:** Log directories must be `0700` and log files `0600` (including session logs and AI audit logs). Always use `gema-fs`: on Windows it sets an access list for the current user and SYSTEM, and it refuses drives that cannot store one. Only `gema-fs` and `gema-macos` (which centres the macOS window buttons in Gema's bar) may use `unsafe`.
5. **Safe Local File Access:** Enforce strict path-policy guardrails before reading/writing/opening local paths on behalf of UI or SFTP actions, and use the path that the policy returns, not the one that was typed. Network and device paths are refused on Windows before the file system sees them.
6. **Untrusted Terminal Output & Fail-Closed AI:** Treat remote output as untrusted input; AI command classification must fail closed (`critical` for unknown/unparseable commands). Local sessions on Windows use their own allowlist (`windows_classifier.rs`), which accepts only syntax that `cmd.exe` and PowerShell read the same way.
7. **Zero Telemetry:** No analytics, crash phone-home, or background network calls unless explicitly configured by the user.
8. **Remote Desktop:** VNC/RDP passwords live in the OS keychain only (`remote:<id>:password`) and are asked at connect time when the keychain is unavailable. RDP always requires TLS (no legacy RDP security), keeps Kerberos network access off, never offers plain TLS while NLA is on (no downgrade), verifies the TLS handshake signature (a copied certificate without its key must fail; never use `DangerouslyAcceptInvalidCertificate`), and pins the server certificate SHA-256 per saved connection (trust on first use; a changed certificate shows the red "changed" warning with Cancel as default) *before* any credential is sent. An unreadable pin refuses the connection. A connection whose SSH tunnel host (`via_host_id`) was deleted must refuse to connect, never fall back to a direct connection. VNC never negotiates Tight (JPEG decoding of untrusted data). Screen sizes sent by a server are checked against the framebuffer limits before anything is allocated. Key presses reach the remote computer only while no dialog, drawer or other input has the keyboard (`remote_receives_keyboard`). Remote clipboard text is untrusted: sync is opt-in per tab, control characters are stripped, and size is capped at 256 KiB.
9. **Updates:** `update.json` must carry a valid Ed25519 signature from the key in `crates/gema-update/update-key.pub`; without a key every update is refused. Verify the signature before parsing, require HTTPS and a strictly newer version, and check size and SHA-256 of the installer both after download and again right before installing: on Linux on root's own copy, on Windows on a file that is held open, so nothing can change it, until setup has started. On macOS the new app is copied next to the old one and must have an intact signature, the identifier of Gema and the announced version before the two are swapped in one step. Never open the keychain entries to every program that carries that identifier just to avoid the questions of macOS after an update. The Windows setup runs without administrator rights and never forces Gema to close. The private key never enters the repository, CI, or GitHub: Actions only builds an unsigned draft, and `publish-release.sh` signs it on the owner's computer after checking the build attestation against the local tag. Automatic checks are off by default; downloading, installing and restarting always need a click.
10. **App lock and vault backups:** The lock keeps only a scrypt verifier in the keychain (`gema:app_lock`) and stays closed when the keychain or the settings cannot be read. It is no encryption; never describe it as such. Daily backups (`<dataDir>/backups`, private) never contain secrets or settings. Only `restore_own_backup` may leave saved secrets with an entry; an import from any other file must not, because the file decides where they would be sent.

### 3.3 UX & Visual Design Tokens

- **Right Slide-In Drawers:** Standard `380px` width, scrollable body, card-grouped fields, full-width `48px` primary action button (`#1b68ff`).
- **Left Sidebar:** `216px` width.
- **Themes:** Never use pure `#000000` or raw `#ffffff` for card/button surfaces together so controls never blend invisibly:
  - Light: body `#edf1f2`, cards `#ffffff`, border `#e2e8f0`, primary text `#1c2230`, muted `#64748b`.
  - Dark: body `#131622`, cards `#1b1e2e` / `#232738`, border `#2c3149`, primary text `#ffffff`, muted `#8c96b5`.
- **Zero Duplicate Paste:** Clipboard shortcuts (`Ctrl+Shift+C`/`V` on Linux/Win, `Cmd+C`/`V` on macOS) must consume key events cleanly.

### 3.4 Git Commit Attribution

- **Owner-Only Attribution:** Every Git commit must record only the repository owner as both author and committer. Never add AI agent `Co-authored-by` trailers, AI tool names, or agent attribution in commit messages or metadata.
