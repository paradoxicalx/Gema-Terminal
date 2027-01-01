<div align="center">

# Gema Terminal

**A fast, fully native SSH, remote desktop and multi-protocol terminal client, written in Rust.**

Hosts, terminals, SFTP, port forwarding, VNC/RDP, snippets and notes in one window,<br>
with optional end-to-end encrypted sync to a server you run yourself.

[![Latest release](https://img.shields.io/github/v/release/paradoxicalx/Gema-Terminal?color=1b68ff)](https://github.com/paradoxicalx/Gema-Terminal/releases/latest)
[![Checks](https://github.com/paradoxicalx/Gema-Terminal/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/paradoxicalx/Gema-Terminal/actions/workflows/ci.yml)
[![Platform](https://img.shields.io/badge/platform-Linux%20%7C%20Windows%20%7C%20macOS-1b68ff)](#platform-support)
[![License](https://img.shields.io/badge/license-MIT-1b68ff)](LICENSE)

[Install](#install) · [Getting started](#getting-started) · [User guide](#user-guide) · [Troubleshooting](#troubleshooting) · [Security](#security) · [Team Sync server](#team-sync-server) · [Development](#development)

<img src="docs/images/terminal.png" alt="Three terminal panes side by side in Gema Terminal" width="880">

</div>

## Why Gema

- **Native, not a web page.** The interface is drawn by the GPU with [Iced](https://iced.rs) and `wgpu`. There is no Electron and no bundled browser.
- **The same on three systems.** One program for Linux, Windows and macOS, with the shortcuts and the keychain of each system.
- **Secrets stay in your OS keychain.** Passwords, private keys and tokens are never written to disk as plain text. Without a keychain, Gema asks when you connect.
- **No telemetry.** Gema connects only to what you ask it to: your hosts, your sync server, your AI provider, and GitHub when you check for updates.

## Features

| Area | What you get |
| --- | --- |
| **Connections** | SSH, Mosh, Telnet, serial ports and local shells. Jump hosts, HTTP CONNECT and SOCKS5 proxies, SSH agent and agent forwarding. Lost connections are opened again |
| **Terminal** | Tabs that come back after a restart, split panes, multiple windows, search, clickable web addresses, a notice when a long command ends, broadcast input to several panes, autocomplete from history, 22 color themes |
| **Files** | Dual-pane SFTP browser with a transfer queue, copies between two servers, folder comparison, permissions and a built-in editor |
| **Keys** | Create Ed25519, ECDSA and RSA keys, import existing keys and certificates, use FIDO2 security keys through your SSH agent |
| **Remote desktop** | VNC and RDP in their own list, connected directly or through one of your SSH hosts |
| **Port forwarding** | Local (`-L`), remote (`-R`) and dynamic SOCKS (`-D`) tunnels |
| **Productivity** | Snippets with variables that can run on many hosts at once, Markdown notes, command palette, session logs, server health view |
| **Built-in browser** | Opens pages through a Chromium-based browser installed on your computer, with separate profiles |
| **AI assistant** | Optional. Works with Ollama, OpenAI, Anthropic, Gemini or a compatible server, using your own key |
| **Hermes Agent** | Optional. Starts [Hermes Agent](https://hermesagent.com) if it is installed, and lists its conversations and skills |
| **Safety** | App lock with a password, daily backups of the vault |
| **Team Sync** | Shared vaults, end-to-end encrypted, on your own server. Live terminal sharing by link |
| **Import** | `~/.ssh/config`, `known_hosts`, Termius, Tabby, PuTTY, MobaXterm, SecureCRT, CSV, Lintas, Ansible inventories, AWS EC2, DigitalOcean and Google Cloud |

<table>
  <tr>
    <td width="50%"><img src="docs/images/hosts.png" alt="Hosts organized in groups"><br><sub><b>Hosts</b> organized in groups, with tags and search</sub></td>
    <td width="50%"><img src="docs/images/remote-desktop.png" alt="List of saved VNC and RDP connections"><br><sub><b>Remote Desktop</b> for saved VNC and RDP connections</sub></td>
  </tr>
</table>

## Platform support

| Platform | Status |
| --- | --- |
| **Linux** x86-64 | Supported. Built, tested and packaged as `.deb` for Debian-based distributions |
| **Windows** 10 (1809) and 11, x86-64 | Beta. Installed and tested automatically, but hardly used by people yet. [Testers are welcome](docs/windows-beta-checklist.md) |
| **macOS** 11 or newer, Apple and Intel processors | Beta. Installed and tested automatically on macOS 15, but not used by people yet. [Testers are welcome](docs/macos-beta-checklist.md) |

## Install

### Debian, Ubuntu, Deepin and similar

1. Download the `.deb` file from the [latest release](https://github.com/paradoxicalx/Gema-Terminal/releases/latest).
2. Install it from your download folder:

   ```bash
   sudo apt install ./gema-terminal_*_amd64.deb
   ```

3. Start **Gema Terminal** from your application menu, or run `gema-terminal`.

### Windows (beta)

1. Download the file that ends in `_x64-setup.exe` from the [latest release](https://github.com/paradoxicalx/Gema-Terminal/releases/latest).
2. The beta has no code signing certificate yet, so Windows cannot tell you who made it. Check at least that the download is intact: open PowerShell in your download folder and compare the result with the `sha256` shown next to the file on the release page. Capital and small letters mean the same.

   ```powershell
   Get-FileHash .\gema-terminal_*_x64-setup.exe
   ```

   With the [GitHub CLI](https://cli.github.com) you can also check that GitHub built it from this repository: `gh attestation verify FILE --repo paradoxicalx/Gema-Terminal`.

3. Start the file. If SmartScreen says that it protected your PC, choose **More info**, then **Run anyway**. Do this only if the two values are the same.

Gema is installed for your user account and needs no administrator rights.

Some Windows 11 computers use **Smart App Control**, which blocks programs without a certificate and allows no exceptions. The beta does not work there. Please leave Smart App Control on and wait for a signed version.

Uninstalling Gema in the Windows settings keeps your hosts and saved passwords.

### macOS (beta)

1. Download the file that ends in `_universal.dmg` from the [latest release](https://github.com/paradoxicalx/Gema-Terminal/releases/latest). It works on Macs with Apple and Intel processors.
2. The beta has no Apple certificate, so macOS cannot tell you who made it. Check at least that the download is intact: open Terminal and compare the result with the `sha256` shown next to the file on the release page.

   ```bash
   shasum -a 256 ~/Downloads/gema-terminal_*_universal.dmg
   ```

   With the [GitHub CLI](https://cli.github.com) you can also check that GitHub built it from this repository, as described for Windows.

3. Open the file and drag **Gema Terminal** to **Applications**.
4. Start Gema. macOS says that it could not check the app. Close that message, open **System Settings → Privacy & Security**, scroll down and choose **Open Anyway**. Do this only if the two values are the same. A computer managed by a company may not offer it.

You do not have to switch off any protection of macOS, and please do not.

After an update macOS may ask again whether Gema may use its saved passwords, because without a certificate every version looks like a new app. Choose **Always Allow** if you have just updated Gema.

Moving Gema to the Trash keeps your hosts and saved passwords.

### Other programs

Some features use programs that are not part of the package:

| Feature | Needs |
| --- | --- |
| Saved passwords on Linux | A keychain service, such as GNOME Keyring or KWallet |
| Mosh | `mosh` on your computer and on the server. On macOS, Gema finds it when it was installed with Homebrew |
| Built-in browser | Chrome, Chromium or Edge, or Brave on Linux and macOS. Without one, Gema shows a simple reader view |
| FIDO2 security keys | An SSH agent that has the key loaded. On Windows, Gema talks to Pageant |

### Updating

Versions from 1.2.0 on can update themselves. Open **Settings → About** and choose **Check for updates**. Gema checks the signature of the new version before it installs anything. On Linux your system asks for your administrator password. On Windows Gema has to close for the installation, so it asks you first and starts again afterwards. On macOS open sessions continue until you restart Gema, and it has to be in the Applications folder. Automatic daily checks are off until you turn them on.

### Build from source

You need [Rust](https://rustup.rs) (stable), a C compiler and `pkg-config`.

```bash
git clone https://github.com/paradoxicalx/Gema-Terminal.git
cd Gema-Terminal
cargo run --release -p gema-app
```

Copies built this way do not update themselves; pull the new source instead.

## Getting started

1. **Connect once.** Type `user@hostname` in the bar at the top of **Hosts** and press **Connect**.
2. **Check the host key.** The first time, Gema shows the fingerprint of the server. Compare it with a source you trust before you accept.
3. **Save the host.** Choose **New host** to keep the address, login, group and tags. Hosts inherit the username, port and identity of their group unless you set their own.
4. **Bring your existing setup.** Open the menu next to **New host** and choose **Import** for SSH config, Termius, Tabby, PuTTY and other clients. Backups and cloud inventories are imported in **Settings → Data**.

Press <kbd>Ctrl</kbd>+<kbd>K</kbd> (<kbd>⌘</kbd>+<kbd>K</kbd> on macOS) anywhere to search hosts, snippets and commands.

<img src="docs/images/command-palette.png" alt="Command palette with a list of commands" width="720">

## User guide

### Keyboard shortcuts

| Action | Linux and Windows | macOS |
| --- | --- | --- |
| Command palette | `Ctrl+K` or `Ctrl+Shift+P` | `⌘K` or `⌘⇧P` |
| New local terminal | `Ctrl+Shift+T` | `⌘T` |
| Close pane or tab | `Ctrl+Shift+W` | `⌘W` |
| Split right / down | `Ctrl+Shift+D` / `Ctrl+Shift+E` | `⌘D` / `⌘⇧D` |
| Next / previous tab | `Ctrl+Tab` / `Ctrl+Shift+Tab` | `Ctrl+Tab` / `Ctrl+Shift+Tab` |
| Go to tab 1–9 | `Alt+1` … `Alt+9` | `⌘1` … `⌘9` |
| Find in terminal | `Ctrl+Shift+F` | `⌘F` |
| Copy / paste | `Ctrl+Shift+C` / `Ctrl+Shift+V` | `⌘C` / `⌘V` |
| Broadcast input | `Ctrl+Shift+B` | `⌘⇧B` |
| AI assistant | `Ctrl+Alt+A` | `⌘⌥A` |
| Settings | `Ctrl+,` | `⌘,` |
| Lock Gema | `Ctrl+Shift+L` | `⌘⇧L` |

In the file editor:

| Action | Linux and Windows | macOS |
| --- | --- | --- |
| Save / find / format | `Ctrl+S` / `Ctrl+F` / `Shift+Alt+F` | `⌘S` / `⌘F` / `⌥⇧F` |
| Undo / redo | `Ctrl+Z` / `Ctrl+Y` or `Ctrl+Shift+Z` | `⌘Z` / `⌘⇧Z` |
| Comment or uncomment lines | `Ctrl+/` | `⌘/` |
| Indent / outdent lines | `Tab` / `Shift+Tab` | `Tab` / `⇧Tab` |
| Move line up / down | `Alt+↑` / `Alt+↓` | `⌥↑` / `⌥↓` |
| Duplicate / delete line | `Shift+Alt+↓` / `Ctrl+Shift+K` | `⌥⇧↓` / `⌘⇧K` |
| Word wrap | `Alt+Z` | `⌥Z` |

**Settings → Shortcuts** lists the first table, and the right-click menu of the editor the second.

### Terminals

- **Lost connections** are opened again for about half an hour, with growing pauses. Programs that ran on the server have ended by then, unless you used something like `tmux`.
- **Tabs from last time** come back when Gema starts and connect when you open them.
- **Web addresses** open in your browser with Ctrl-click (Cmd-click on macOS), or from the right-click menu, which names the real host first.
- **Long commands:** when one that took 10 seconds or more ends in a terminal you are not looking at, Gema tells you.

Each of these except the links has a switch in **Settings → Terminal**.

### Keys and identities

Open **Keychain** in the sidebar. A **key** is an SSH key you generate or import. An **identity** is a username with a password or key that several hosts can share, so you change it in one place. If your servers use SSH certificates, add the certificate to its key and Gema signs in with it.

Gema cannot create FIDO2 keys itself. Create one with `ssh-keygen -t ed25519-sk`, load it into your SSH agent, and Gema signs in through the agent.

### Files (SFTP)

Open the **SFTP** tab at the top, or right-click a host and choose **Connect via SFTP**. One side shows your computer, the other the server.

- **Select** several files with Ctrl-click (Cmd-click on macOS), a range with Shift-click, or everything with **Select All**. The right-click menu then acts on all selected files.
- **Transfers** copy files and folders between your computer and a server, or between two servers. Drag them to the other side or onto a folder there, or use the right-click menu. If files with the same name exist, Gema asks before it replaces them. Links inside folders are left out. Copies between two servers pass through your computer but are not saved there.
- **Files from your file manager** can be dropped on the window to upload them. On Linux this needs X11, not Wayland.
- **Compare** marks files that exist on one side only or differ in size.
- **Edit in Gema** opens a file in the built-in editor and saves it back to where it came from. Right-click the text for all commands. Commenting uses the signs of the file type and is off for files without comments, such as JSON. Closing the window with unsaved changes asks first.

### Remote Desktop (VNC and RDP)

Open **Remote Desktop** in the sidebar and choose **New remote desktop**.

- **Protocol:** VNC asks for a password only. RDP uses a username, a password and, if needed, a domain.
- **Connect through SSH host:** pick a saved host to send the connection through SSH. The address is then looked up from that host, so `127.0.0.1` means the SSH host itself.
- **Clipboard and Fit** (VNC only) are buttons in the status bar. Both are off until you turn them on for that tab.

> [!WARNING]
> VNC itself is not encrypted. Outside a network you trust, always connect through an SSH host.

RDP always uses TLS, and Gema warns you if the certificate of a server changes. RDP does not support clipboard, automatic resizing, sound or shared drives yet. It has been tested with FreeRDP, but not yet with Windows.

### Snippets

Save commands you use often and run them in any terminal. Placeholders ask for a value when the snippet runs, and can have a default:

```bash
df -h {{mount=/}} && du -sh {{folder}}
```

A host can also run a snippet automatically after it connects.

**Run on hosts** runs a snippet on many hosts at once and shows the output and exit code of each. It uses connections of its own, five at a time, so your open terminals are not touched. A command that waits for input cannot be answered there.

### Port forwarding

| Type | Use it to |
| --- | --- |
| **Local** (`-L`) | Reach a service behind the server from your computer |
| **Remote** (`-R`) | Let the server reach a service on your computer |
| **Dynamic** (`-D`) | Use the server as a SOCKS proxy |

### Built-in browser

Open **Browser** in the sidebar to reach web panels of your servers. Each saved profile keeps its own cookies and logins. **Quick Incognito** forgets them when you close the tab.

### AI assistant

The assistant is optional and uses the provider and key you set in **Settings → AI Assistant**. Every command it proposes is sorted by risk, and a command Gema does not recognize counts as critical.

| Mode | Runs without asking |
| --- | --- |
| **Off** | Nothing, it only makes suggestions |
| **Read-only** (default) | Commands that only read |
| **Assisted** | Reading and ordinary changes |
| **Autopilot** | Also destructive commands, in one pane, for 15, 30 or 60 minutes |

Critical commands always need your approval. On hosts tagged `prod` or `production`, Autopilot starts only after you type the host name. What you send to the assistant goes to your chosen provider; with Ollama it can stay on your computer.

On Windows the assistant also works in local Command Prompt and PowerShell sessions. It accepts fewer commands as harmless there, so it asks more often.

### Team vaults and live sharing

Both need a [Team Sync server](#team-sync-server) and an account on it, which you create in **Settings → Team & Sync**.

- **Team vaults:** create one from the vault menu at the top of the sidebar, invite people with a code, then share the key of the vault with each member. Members can be admins, editors or viewers.
- **Live sharing:** the share button above a terminal creates a link that opens in a web browser. It is view-only unless you allow typing, expires after 15 minutes to 4 hours, and can have a passcode. It is [not end-to-end encrypted](#security).

### App lock

Turn it on in **Settings → Keychain**. Gema then asks for a password when it starts, after the minutes you choose without input, or at once with `Ctrl+Shift+L` (`⌘⇧L` on macOS). Sessions go on behind the lock.

The lock keeps others away from an open Gema. It does not encrypt anything, so it does not replace locking your computer. If you forget the password, remove the entry `gema:app_lock` from your keychain and try any password; Gema then turns the lock off.

### Backup and your data

**Daily backups** are on by default. When something in the vault changed, Gema saves it once a day in the folder `backups` and keeps the last 10. They contain no passwords, private keys or settings. **Settings → Data** lists them and can bring one back: missing entries return, changed ones get their old values, and newer ones stay. A disk failure takes these backups too, so export your vault from time to time.

**Settings → Data** exports your vault to a `.gema.json` file. Passwords and keys are left out unless you include them, and can be encrypted with a password. Importing a file without passwords removes the saved passwords of the entries in it, because the file decides to which server they would be sent.

| What | Linux | Windows | macOS |
| --- | --- | --- | --- |
| Data folder | `~/.local/share/gema-terminal` | `%LOCALAPPDATA%\gema-terminal` | `~/Library/Application Support/gema-terminal` |
| Passwords and keys | Your keychain service | Credential Manager | Keychain |

In the data folder, `vault.db` holds your hosts, notes and settings, `backups` the daily backups, and `logs/sessions` the session logs. Copying `vault.db` does not copy your passwords; use an export for that.

Session logs are on by default and contain the output of your terminals. They are deleted after 30 days unless you save them. You can turn them off, or change how long they are kept, in **Settings → Logs**.

| Environment variable | Purpose |
| --- | --- |
| `GEMA_DATA_DIR` | Use another data folder, for example to try something without touching your vault |
| `GEMA_BROWSER_BIN` | Path of the browser used by the built-in browser |

## Troubleshooting

| Problem | What to do |
| --- | --- |
| Gema asks for the password every time | It found no keychain. On Linux, install and unlock GNOME Keyring or KWallet. **Settings → Keychain** shows the status |
| Red warning that a host key has changed | Cancel, and ask whoever runs the server whether it was reinstalled. Choose **Replace and Continue** only if the new fingerprint is confirmed |
| Mosh does not start | Install `mosh` on both computers and allow UDP ports 60000–61000 on the server |
| The built-in browser shows only simple text | Install one of the [supported browsers](#other-programs), or set `GEMA_BROWSER_BIN` to its path |
| Server health shows nothing or only part of the values | It reads them the way Linux provides them. Other systems may show only part, and it is not available for your own computer on Windows |
| Windows or macOS blocks the installation | Follow the steps for [Windows](#windows-beta) or [macOS](#macos-beta). Do not switch off the protection |

Something else? [Open an issue](https://github.com/paradoxicalx/Gema-Terminal/issues) with your system, the version from **Settings → About**, and the steps that lead to the problem. Leave out host names, passwords and logs with private content.

## Security

- **Keychain only.** Secrets are stored in the OS keychain and wiped from memory after use where the libraries allow it. There is no plain-text fallback.
- **Strict host keys.** A known server that presents a different key triggers a red warning, with **Cancel** as the default. Imports never replace a key you already trust.
- **Private files.** On Linux and macOS, log folders are readable only by you (`0700`), as are the logs (`0600`). On Windows an access list limits them to your account and the system.
- **Untrusted output.** Text, clipboard contents and images from remote computers are limited and checked before use.
- **Signed updates.** Updates carry an Ed25519 signature. A file that does not match, or a version that is not newer, is refused.
- **Encrypted sync.** Vaults are encrypted on your device with X25519 and AES-256-GCM. The server stores only ciphertext.

> [!NOTE]
> Live terminal sharing is different from vault sync: the shared session is relayed by your sync server and is not end-to-end encrypted. Share only through a server you trust.

**Found a vulnerability?** Please do not describe it in a public issue. Open an issue that only asks for a private contact.

## Team Sync server

Team Sync is optional. It needs `gema-server`, a small server you run yourself. With Docker and a domain that points to your machine:

```bash
cd packaging/server
cp .env.example .env      # set GEMA_DOMAIN to your domain
docker compose up -d --build
```

This starts the server with automatic HTTPS. Then open **Settings → Team & Sync** in Gema and enter `https://your-domain`.

| Variable | Default | Purpose |
| --- | --- | --- |
| `GEMA_BIND_ADDR` | `127.0.0.1:8080` | Address to listen on |
| `GEMA_DB_PATH` | `./data/gema-server.db` | Database file |
| `GEMA_ALLOW_REGISTRATION` | `true` | Set to `false` once your team has signed up |
| `GEMA_AUTH_RATE_LIMIT` | `30` | Login attempts per account and minute |
| `GEMA_SESSION_TTL_DAYS` | `30` | How long a login lasts |
| `GEMA_INVITE_TTL_HOURS` | `24` | How long an invite is valid |
| `GEMA_MAX_BODY_BYTES` | `4194304` | Largest accepted request |

The [deployment guide](packaging/server/DEPLOYMENT.md) covers Coolify, systemd, backups and hardening.

## Development

### Project layout

The interface is separate from the engines, so most of the code can be tested without a window.

| Crate | Responsibility |
| --- | --- |
| [`gema-app`](crates/gema-app) | Desktop application |
| [`gema-core`](crates/gema-core) | Data models and rules, without I/O |
| [`gema-storage`](crates/gema-storage) | SQLite vault, OS keychain, import and export |
| [`gema-crypto`](crates/gema-crypto) | SSH keys and sync encryption |
| [`gema-ssh`](crates/gema-ssh) | SSH, tunnels, proxies and Mosh startup |
| [`gema-sftp`](crates/gema-sftp) | File transfers and local file safety rules |
| [`gema-term`](crates/gema-term) | Terminal emulation, based on `alacritty_terminal` |
| [`gema-protocols`](crates/gema-protocols) | Local shell, Telnet and serial sessions |
| [`gema-remote`](crates/gema-remote) | VNC and RDP |
| [`gema-browser`](crates/gema-browser) | Built-in browser |
| [`gema-ai`](crates/gema-ai) | AI assistant and command risk rules |
| [`gema-sync`](crates/gema-sync) | Team Sync client |
| [`gema-server`](crates/gema-server) | Team Sync server |
| [`gema-update`](crates/gema-update) | Signed updates |
| [`gema-fs`](crates/gema-fs) | Private files, with permissions on Linux and macOS and access lists on Windows |
| [`gema-macos`](crates/gema-macos) | Position of the macOS window buttons |
| [`vendor/vnc-rs`](vendor/vnc-rs) | Patched copy of `vnc-rs` ([changes](vendor/vnc-rs/GEMA-CHANGES.md)) |

### Checks

All of these must pass on Linux, Windows and macOS before a change is merged. GitHub runs them for every pull request:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo test -p vnc-rs --lib --tests
```

After changing dependencies, also run `packaging/third-party-licenses.py`, which updates [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).

To run your build without touching your own vault:

```bash
GEMA_DATA_DIR=/tmp/gema-dev cargo run -p gema-app
```

### Packaging and releases

```bash
packaging/linux/build-deb.sh
```

This writes the `.deb` to `dist/` and needs `dpkg-deb` and `rsvg-convert`.

The Windows setup needs a Windows computer with [Inno Setup 6](https://jrsoftware.org/isinfo.php): `packaging\windows\build-installer.ps1`. Without one, start the workflow **Windows installer** on GitHub and download the result. The macOS disk image needs a Mac with Xcode's command line tools: `packaging/macos/build-dmg.sh`, or the workflow **macOS package**.

Releases are built by GitHub Actions, so maintainers do not compile them:

1. Set the new version in `Cargo.toml`, describe it in `packaging/release/notes-X.Y.Z.txt`, and push to `main`.
2. Push a tag with the same version: `git tag vX.Y.Z && git push origin vX.Y.Z`. GitHub runs all checks, builds the packages for Linux, Windows and macOS and saves them as a draft release.
3. Run `packaging/release/publish-release.sh X.Y.Z`. It downloads the draft, verifies that GitHub built all packages from that exact commit, signs the update information with the key on your computer, and publishes it after you confirm.

The signing key is never stored on GitHub.

### Contributing

Issues and pull requests are welcome. Please start with an issue for larger changes, add a test for new behavior or bug fixes, and read [AGENTS.md](AGENTS.md) for the security and design rules of the project.

## License

[MIT](LICENSE). The code in `vendor/vnc-rs` is available under [MIT](vendor/vnc-rs/LICENSE-MIT) or [Apache 2.0](vendor/vnc-rs/LICENSE-APACHE). The [bundled fonts](crates/gema-app/assets/fonts), Open Sans and Noto Sans Mono, are available under the SIL Open Font License 1.1. The licenses of all other packages inside the program are in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
