# macOS beta package, and one release for three systems

Status: approved by the owner on 2026-12-27.
Stage 5 of the multi-OS work. Builds on the Windows beta installer.

## Why

The owner wants a finished release for Linux, Windows and macOS. Linux is
released and Windows has a tested installer. On macOS the code builds, passes
its tests and opens, but nobody can install it.

**Goals**

- One file that installs Gema on Macs with Apple or Intel processors.
- Updates through Settings → About, with the same signature check as elsewhere.
- Version 1.3.0 contains all three systems. Windows and macOS are called beta.

**Not now:** Apple Developer membership, notarization, App Store, Homebrew.

**This would be a failure even if it worked:** weakening the update check or the
keychain, or telling people to switch off a protection of macOS.

## What is missing today

Found by reading the code:

1. **No app bundle.** The build makes a bare program without icon, name or version.
2. **Browse buttons do not work.** Like Windows before, macOS falls through to
   `zenity` and `kdialog`, which exist only on Linux.
3. **Updates are refused**, and Restart starts `/usr/bin/gema-terminal`.
4. **The release knows two files only** (`release.yml`, both signing scripts).

## Approaches

| | For | Against |
| --- | --- | --- |
| **A. Disk image, unsigned beta (recommended)** | Free, can be built and tested now, familiar to Mac users | macOS blocks the first start until the user allows it in System Settings |
| B. Disk image with Apple Developer ID | Opens normally, keychain access survives updates | About US$99 a year, and only the owner can register |
| C. Homebrew only | Short install command | Few people use it, and it does not replace B |

A first. B needs no redesign later: signing becomes one more step in the build.

## Design

### 1. The program

- Browse buttons use the macOS file dialog through `rfd`, which Windows already
  uses. The library supports calls from other threads in an app with windows.
- The data folder stays `~/Library/Application Support/gema-terminal`.

### 2. The package (`packaging/macos/build-dmg.sh`)

- File: `gema-terminal_X.Y.Z_universal.dmg`, with one program for both kinds of
  processors. It shows the app next to a link to the Applications folder.
- `Gema Terminal.app` has the icon (from the same SVG), version, licenses and the
  identifier `io.github.paradoxicalx.gema-terminal`, which must never change.
- An ad-hoc signature, without which Apple processors refuse to run a program.
  It says nothing about who made it.
- Lowest version in the bundle: macOS 11. Only macOS 15 is tested, and the README
  says so.

### 3. Updates (`gema-update`)

`update.json` gets the entries `macos-aarch64` and `macos-x86_64`, both for the
same file. Older versions read only their own entry. Check, signature, newer
version, download, size and SHA-256 stay as they are. Then:

1. Check size and SHA-256 again and open the image without showing it.
2. Copy the new app next to the old one and check that its signature is intact and
   that identifier and version are the expected ones.
3. Swap the two folders in one step. If anything fails before that, the old app is
   untouched. Then remove the old one.
4. The running Gema continues, as on Linux. "Restart" opens the new version.

`can_install()` is true only for a bundle in a folder that the user may write to,
and not while it runs from the disk image or from the temporary place where macOS
puts apps that were never moved. Otherwise Gema links to the release page. The
same happens if macOS refuses the swap.

### 4. Release

- `release.yml` gets a `macos` job. All three files are attested and put into the
  same draft. If one is missing, there is no draft.
- `publish-release.sh` checks all three and signs one `update.json`. The key stays
  on the owner's computer.

### 5. Without Apple Developer ID

- **First start:** macOS blocks the app. The user opens System Settings → Privacy &
  Security and chooses **Open Anyway**. The README shows how to compare the
  SHA-256 first. Company computers may not offer this.
- **Keychain:** without a lasting identity every version looks like a new program,
  so macOS will probably ask again after each update whether Gema may read its
  saved passwords. We could avoid that by trusting the identifier alone, but then
  any program could claim it. We do not do that.
- **Swapping the app:** macOS protects apps against changes by other programs and
  makes exceptions by developer identity. Whether it lets an ad-hoc signed app
  replace itself has to be tested. The fallback is the release page.

## Proof

Tests first. On GitHub's macOS machine, for pull requests that touch the package
and for every release:

- Open the image, copy the app, start it, and see that it stays open.
- The program contains both processor types. The Intel half is started too if the
  machine can translate it; otherwise the log says that it was only compiled.
- Update from an older package while Gema runs: replaced, restarts, vault unchanged.
- A changed image, a wrong identifier or a wrong version is refused, and the old app
  still starts.
- A picture of an open Browse dialog.

**This cannot show:** the block at the first start, keychain questions, trackpads,
several monitors, input methods, serial ports, a real Intel Mac. Those go into
`docs/macos-beta-checklist.md`.

## Order of work

1. Browse buttons.
2. App bundle, disk image and their tests.
3. Updates.
4. Release job and signing scripts for three files.
5. README, checklist, `AGENTS.md`.
6. Version 1.3.0 with notes, tag, signature by the owner.

## My calls, easy to change

- 1.3.0 does not wait for testers. Windows and macOS are marked as beta, and their
  known limits are in the README and the release notes.
- One file for both processors instead of two: larger, but nobody can pick the
  wrong one.
- A missing macOS machine at GitHub delays the release of all systems.

## What only the owner can do

- Approve the merges and the tag, then sign and publish.
- Later: testers with real computers, Apple Developer membership, and the
  application for free Windows signing.
