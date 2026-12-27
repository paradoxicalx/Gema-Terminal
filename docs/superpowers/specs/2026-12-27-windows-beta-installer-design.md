# Windows beta installer

Status: approved by the owner on 2026-12-27.
Stage 4 of the multi-OS work, Windows only. macOS gets its own design.

## Why

Gema builds and passes its tests on Windows, but there is nothing a person
could install, and nobody has used it there. One or two testers with real
computers must be able to install it, use it, and get fixes without help.

**Goals**

- One file to download that installs Gema without administrator rights.
- Updates through Settings → About, with the same signature check as on Linux.
- A checklist that tells testers what the machines at GitHub cannot show.

**Not now:** code signing, Microsoft Store, winget, a build for ARM, automatic
installation of updates, a separate beta channel.

**This would be a failure even if it worked:** weakening the update check, or
telling testers to switch off a Windows protection.

## What is missing today

Found by reading the code, not yet seen on a Windows computer:

1. **A black console window** opens next to Gema, because the program is not
   marked as a window program. Once it is, the console programs that Gema starts
   (such as `hermes`) would each flash a window of their own.
2. **Browse buttons do not work.** They call `zenity` and `kdialog`, which exist
   only on Linux. Most then ask to type the path; Import does nothing at all.
3. **No icon or version** in the program file.
4. **It may not start on a clean Windows.** The standard Rust build needs the
   Visual C++ runtime, which is not part of Windows. GitHub's machines have it,
   so our tests cannot notice.
5. **The data folder roams.** The vault is in `%APPDATA%`, which company networks
   may copy to a server and to other computers. Passwords are deliberately kept
   from roaming, so the vault would arrive there without them.
6. **Updates are Linux only:** `install.rs` runs `apt-get`, Restart runs
   `/bin/sh`, and the signing script accepts one `.deb`.

## Approaches

| | For | Against |
| --- | --- | --- |
| **A. Inno Setup, per user (recommended)** | No administrator rights, can wait for Gema to close and start it again, already on GitHub's Windows machines (6.7.1), free license | Its developers ask commercial users to buy a license (a request, not a condition) |
| B. MSI (WiX) | What company administrators expect | Built for installation by administrators; more work for updates |
| C. MSIX | Clean removal, Store-ready | Must be signed before Windows installs it, and we have no certificate |
| D. ZIP file only | Almost no work | No Start menu entry, no updates; testers would stay on old versions |

A is the only one that works unsigned and updates itself. B can be added later
for companies.

## Design

### 1. The program (all in `gema-app` unless noted)

- Release builds are window programs. A helper starts background programs
  without a console window; local terminals are not affected.
- Browse buttons use the Windows file dialog through the `rfd` crate, on Windows
  only. Linux keeps its current dialogs.
- The program file gets the Gema icon (drawn from the same SVG as the Linux
  package) and its version.
- The release build links the C runtime into the program (`+crt-static`). CI
  fails if the finished file still asks for `vcruntime140.dll`.
- The data folder on Windows becomes `%LOCALAPPDATA%\gema-terminal`. No Windows
  version was ever released, so nothing has to be moved. After the beta it would.

### 2. The installer (`packaging/windows/gema.iss`)

- File: `gema-terminal_X.Y.Z_x64-setup.exe`. Windows 10 version 1809 or newer,
  the first with the console that local terminals need. 64-bit Intel/AMD.
- Installs to `%LOCALAPPDATA%\Programs\Gema Terminal`, never asks for an
  administrator. Start menu entry; desktop icon is an unticked option.
- If Gema is running, setup waits for it to close and says so. It never forces
  Gema to close, because that would cut open sessions.
- Uninstalling removes the program only. The vault and the saved passwords stay,
  and the last page says where they are.
- The licenses of the bundled fonts are installed too.

### 3. Updates (`gema-update`)

Check, signature, strictly newer version, download, size and SHA-256 stay as
they are. `update.json` gets a second entry, `windows-x86_64`. Versions 1.2.0 and
1.2.1 on Linux read only their own entry, so they keep working.

Only the last step differs, because Windows cannot replace a running program:

1. After the download the button says **Install and restart** and warns that open
   sessions will close. This is a second click.
2. Gema opens the file so that no other program can change it, checks size and
   SHA-256 again, and starts setup while still holding the file.
3. Gema closes. Setup waits for it, installs, and starts the new version.
4. If setup cannot start, Gema stays open and shows why.

Setup runs with the user's own rights, so there is no administrator step to
protect as on Linux. `can_install()` is true only for a copy that setup
installed, never for one built from source.

### 4. Release

- `release.yml` gets a `windows` job next to `linux`. Both files are attested and
  put into the same draft. If either fails, there is no draft.
- `publish-release.sh` checks the attestation of both files against the local tag
  and signs one `update.json` for both. The key stays on the owner's computer.
- One version number for both systems. "Beta" is said in the README, on the
  release page and in Settings → About on Windows.
- The same job can be started by hand to get a test installer without a release.

### 5. Without a code signing certificate

- **SmartScreen** will warn about an unknown publisher. Testers can choose
  *More info → Run anyway*. The README shows how to compare the SHA-256 first.
- **Smart App Control**, active on some Windows 11 computers, blocks unsigned
  programs, and Microsoft offers no exception for a single app. We tell those
  testers that the beta does not work there yet. We never advise switching it off.
- An installed copy may meet Smart App Control again at every update.

The way out for free is SignPath Foundation. Its terms ask for an OSI license
for all parts, no proprietary code, multi-factor sign-in, a public signing
policy, and **a project that is already released in the form to be signed**. So
the unsigned beta comes first, and the `LICENSE` file must exist before we
apply. Windows would then show SignPath Foundation as the publisher. Microsoft's
own signing service accepts individuals only in the USA and Canada.

Signing changes the file, so it has to happen before `update.json` is made. The
release order above already allows that.

## Proof

Tests first, as always. On GitHub's Windows machine, for every pull request that
touches the installer and for every release:

- Install silently, start the installed Gema, and see that it stays open.
- The program needs no Visual C++ runtime and has the right version.
- Install a newer version while the old one runs: setup waits, then replaces it
  and starts the new one, and the vault is unchanged.
- An installer changed after the check is not started.
- Uninstall: program gone, vault still there.

A pull request also keeps a picture of the desktop, to see that there is no
console window.

**This cannot show:** SmartScreen and Smart App Control, real graphics cards,
125–200% scaling and several monitors, input methods, serial ports, security
keys, virus scanners, a computer without developer tools. Those go into
`docs/windows-beta-checklist.md`, written for people who are not developers.

## Order of work

1. Program: console window, file dialogs, icon, runtime, data folder.
2. Installer and its tests.
3. Updates on Windows.
4. Release job and signing script.
5. README, checklist, `AGENTS.md` (rule 9 describes only the Linux step).

Testers get a hand-started installer after step 2. The public beta follows after
step 5, as version 1.3.0.

## My calls, easy to change

- Per user, not for all users of a computer.
- The beta is part of the normal release instead of a separate one, so a broken
  Windows build also holds back Linux.
- The vault stays after uninstalling.

## What the owner has to provide

- One or two testers with Windows 10 or 11.
- The license decision, before applying for signing.
