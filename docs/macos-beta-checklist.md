# Testing Gema on macOS

Thank you for trying the beta. Machines have already tested that Gema installs,
starts and updates. This list is about what only a person with a real computer
can see. You do not have to do everything, and any order is fine.

**Before you start:** [install Gema](../README.md#macos-beta). Use a server that
you are allowed to connect to, and one where a mistake does no harm.

## Reporting

Open an [issue](https://github.com/paradoxicalx/Gema-Terminal/issues) with:

- the point of this list and what happened instead
- your macOS version and processor (Apple menu → About This Mac) and the Gema version from **Settings → About**
- a picture, if it helps

**Issues are public.** Remove server addresses, user names and passwords from
pictures and text, and never attach `vault.db`, exports or session logs.

## Installing and starting

| Do this | You should see |
| --- | --- |
| Drag Gema to Applications and start it | macOS blocks it. **Open Anyway** in System Settings → Privacy & Security starts it. Tell us if you saw something else |
| Look at the Dock and at the window | The Gema icon, and one bar at the top with the usual three buttons |
| Close Gema and start it again | Everything as you left it |

## Terminal

| Do this | You should see |
| --- | --- |
| Open a local terminal and type `ls` | The list of files, without a noticeable delay |
| Type `exit` | The session ends |
| Copy and paste with `Cmd+C` and `Cmd+V` | The text once, not twice |
| Type the letters that are special on your keyboard, for example `é`, `ß`, `@`, `\` | The right letters |
| Type with an input method, if you use one (Chinese, Japanese, Korean) | The finished text in the terminal |
| Start a program from Homebrew, if you use it | It is found |
| Scroll with the trackpad | Smooth, in the right direction |
| Make the window larger and smaller | The text fits the new size |

## Servers

| Do this | You should see |
| --- | --- |
| Connect with a password and save it | A question about the host key, then the server |
| Restart Gema and connect again | No question for the password of the server. macOS may ask whether Gema may use its keychain |
| Create or import a key and connect with it | The server. Please try an RSA key, too |
| Open SFTP, then upload, download and rename a file | The file on the other side |
| In SFTP, select files and a folder with Cmd-click and drag them to the other side | All of them on the other side |
| Drop a file from Finder on the SFTP screen | The file on the server |
| Connect with a security key, if you have one | It asks you to touch the key |
| Open a serial connection, if you have a device | The device in the list and its output |
| Open a Remote Desktop connection, if you use one | The other screen, mouse and keyboard |

## macOS itself

| Do this | You should see |
| --- | --- |
| Press every **Browse** button: importing hosts, importing a key, and export and import in **Settings → Data** | The macOS dialog, and the chosen file in Gema |
| Press <kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>.</kbd> in such a dialog | Hidden folders such as `.ssh` |
| Export your vault to a USB stick | The file, or a message that this drive cannot protect it |
| Use full screen, and move Gema to a second monitor | Sharp text, nothing cut off |
| Close the lid and open it again | Gema still works; sessions may have ended |

## Updating and removing

| Do this | You should see |
| --- | --- |
| When a new version is out: **Settings → About → Check for updates**, with an open session | The session continues until you press **Restart now**, then the new version starts. Tell us if macOS refused it |
| Connect with a saved password after the update | Perhaps a question about the keychain. Tell us how often it came |
| Move Gema to the Trash and install it again | Your hosts are back |
