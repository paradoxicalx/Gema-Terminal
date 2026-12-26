# Windows and macOS: foundation and security

Status: draft, waiting for the owner's approval.
Covers stages 1 and 2 of the multi-OS work. App smoke tests (3), beta
installers (4) and stable releases (5) get their own designs.

## Why

Gema should run on Windows and macOS, and the owner has neither system. So the
machines that prove it works are GitHub's runners, followed by beta testers.
Before a tester stores a real credential, every security rule in `AGENTS.md`
section 3.2 must hold on their system, and a test must prove it there.

## Where we are

Probe run 51902232998 (branch `spike/multi-os-ci`), no application code changed:

| | Windows | macOS (Apple Silicon) |
| --- | --- | --- |
| App build | ok | ok |
| Workspace tests | 437 pass, 4 fail | 443 pass, 1 fails |
| Clippy | 2 unused imports | ok |

All five failures are tests written for Linux. Reading the code for this design
found problems that no test reports:

1. **RSA keys cannot be saved on Windows.** Credential Manager holds 2560 bytes
   per entry and `set_password` stores UTF-16, so the limit is 1280 characters.
   Unencrypted OpenSSH keys measured here: Ed25519 387, ECDSA P-521 724,
   RSA-2048 1799, RSA-3072 2590, RSA-4096 3369.
2. **Windows credentials may leave the computer.** The keyring crate defaults to
   `Enterprise` persistence, which can roam with a domain profile.
3. **Owner-only permissions do nothing on Windows.** Every such place is
   `#[cfg(unix)]`, and the matching tests are skipped without a message.
4. **System path rules miss on macOS.** Paths are canonicalized first and `/etc`
   is a link to `/private/etc`, so the `/etc/...` rules never match.
5. **Windows path forms are not handled:** network paths (opening one can send
   the user's NTLM response to that server), alternate data streams, names with
   trailing dots or spaces, and drive-relative paths such as `C:file`.
6. **AI file tools check one path and use another** (all systems). In
   `state.rs`, the policy result is discarded and the raw path is opened. For a
   relative path the policy looks under home, but the file opened is relative to
   the working directory.

## Goals

- Format, lint and tests pass on Linux, Windows and macOS for every change.
- Private files are readable only by their owner on all three systems.
- Every secret the app accepts can be saved, read and deleted in the real
  Windows and macOS keychains, proven in CI.
- The path policy protects the equivalent locations on each system.

**Non-goals:** installers, code signing, in-app updates outside Linux, UI tests,
screenshots, the console window on Windows, the Windows OpenSSH agent, Windows
on ARM. The sync server stays Linux only.

**This has failed if** a security step is skipped silently, secrets are written
outside the OS keychain, a test is disabled just to turn CI green, or existing
Linux data needs migration.

## Approaches

**Private files on Windows**

| Option | Trade-off |
| --- | --- |
| **A. Set the access list through the Windows API (chosen)** | Exact, applies at creation, testable; needs a small amount of `unsafe` |
| B. Run `icacls` | No `unsafe`, but slow, leaves a gap after creation, and its output is localized |
| C. Rely on the user profile's defaults | No work, but wrong for exports and custom data folders |

**Secrets too long for Credential Manager**

| Option | Trade-off |
| --- | --- |
| **A. Split across several entries (chosen)** | Keeps the keychain-only rule; needs careful write order |
| B. Encrypted file, key in the keychain | No size limit, but puts secrets on disk and changes a non-negotiable rule |
| C. Refuse long secrets on Windows | Simple, but RSA users cannot use the vault |

## Design

### 1. Tests, lint and labels

- Local terminal tests run `/bin/sh` on Unix and `cmd.exe` on Windows, covering
  the same three behaviours: output and exit code, input and resize, flood.
  Windows' console layer redraws output and may ask for the cursor position, so
  those tests check the `TerminalEngine` screen and answer its queries. If they
  reveal a bug in the app, fix the app and not the test.
- The Hermes test uses a `.cmd` file as its fake program on Windows.
- The broadcast test presses the platform's shortcut.
- Command palette, terminal split tiles and SFTP editor hints show the macOS
  shortcuts on macOS. The Settings list is already correct.
- Remove the two unused imports with matching `cfg`s, not `allow`.

### 2. CI

- `ci.yml` runs lint and tests on `ubuntu-24.04`, `windows-2025` and `macos-15`,
  without stopping the others when one fails. A `cargo check` for
  `x86_64-apple-darwin` covers Intel Macs at compile level only.
- `release.yml` calls `ci.yml`, so a failure on any system blocks a release,
  including a Linux one. This is intended.
- Windows and macOS run the real keychain tests (section 4) in a separate step.

### 3. Private files: new crate `gema-fs`

One place replaces the copies in `gema-app`, `gema-storage`, `gema-ai`,
`gema-browser` and `gema-update`:

- `ensure_private_dir(path)`
- `create_private_file(path, mode)` with truncate, append and create-new modes
- `restrict_file(path)` for files made by others, such as SQLite and its backup

Unix keeps `0700` and `0600`. Permissions are set before any content is written.

On Windows, the access list grants full control to the current user and SYSTEM
only and does not inherit from the parent folder. Directories pass it on to new
content, which covers SQLite's side files and the browser profile. New files get
it at creation; an existing file gets it before new content is written.

Any error is returned, never ignored. If the drive has no access lists (many USB
sticks), the write is refused with a message that says why, and no file is left.

`unsafe` is allowed only in this crate, using `windows-sys`, which is already in
the lock file. Files the user edits over SFTP or with AI tools keep their own
permissions and are not touched.

### 4. Secrets

The `SecretStore` trait does not change. On Windows, `OsKeyringStore`:

- Saves with `Local` persistence, so credentials stay on this computer.
- Stores values up to 1280 UTF-16 units as one entry, as today.
- Splits longer values into parts under a random generation name. The main entry
  then holds only a marker: format version, generation, part count and SHA-256.
- **Write:** parts first, main entry last, then remove the previous generation.
  An interrupted write leaves the old value working.
- **Read:** a missing part or wrong hash is an error, never "no secret" and never
  a partial value.
- **Delete:** parts first, main entry last, so a failed delete can be repeated.
- A normal value that looks like a marker is stored split, so it is never
  misread. More than 64 parts is refused.
- Buffers holding parts are wrapped in `Zeroizing`.

The split logic sits on a small internal trait, so ordering, interruption and
damage are tested on every system with a fake store. Linux and macOS storage
does not change.

Real keychain tests are `#[ignore]`d locally and run explicitly in CI. They save,
read, replace and delete a short password and an RSA-4096 key, under random names
that are removed afterwards. macOS uses a temporary keychain on the runner.

### 5. Path policy

All rules work on one normalized form, without the `\\?\` prefix that Windows
adds, and compare names without case on Windows and macOS.

- **macOS:** match `/private/etc` as `/etc`. Also protect `/Library/LaunchAgents`,
  `/Library/LaunchDaemons` (write) and `~/Library/Keychains` (read and write).
- **Windows, read and write:** the `Credentials`, `Protect`, `Crypto` and `Vault`
  folders under `AppData\*\Microsoft`, `AppData\Roaming\gcloud`,
  `AppData\Roaming\GitHub CLI`, and `Windows\System32\config`.
- **Windows, write:** the Windows, Program Files and ProgramData folders, the
  Startup folders, and PowerShell profile scripts.
- **Windows, refused before touching the disk:** network and device paths,
  names containing `:`, names ending in a dot or space, and drive-relative paths.
  Listing a folder follows the same rule. Mapped drive letters keep working, and
  so does a home folder that itself is on a network share.
- AI file tools use the path returned by the policy for every later step.

## Testing

Each behaviour starts with a failing test. A test skipped on one system needs a
counterpart there or a comment saying why none applies. On Windows, permission
tests read the access list back and check that only the two expected accounts are
in it. The Linux quality gates stay as they are.

## Order of work

1. Tests, lint and labels; then CI on three systems.
2. `gema-fs` and its callers.
3. Split secrets and real keychain tests.
4. Path policy and AI file tools.

Each step is green on all three systems before the next one starts. Work happens
on a branch and reaches `main` through a pull request. `AGENTS.md` is updated with
the new crate, the CI systems and the Windows meaning of the permission rule.

## What CI cannot prove

Domain accounts, real antivirus software, macOS keychain prompts for signed or
unsigned apps, network home folders and Intel Macs at run time. These go on the
beta checklist.

## Left to the implementer

Function signatures beyond those named, error wording, marker encoding, and how
the workflow matrix is written.
