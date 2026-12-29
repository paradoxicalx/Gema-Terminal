# Testing Gema on Windows

Thank you for trying the beta. Machines have already tested that Gema installs,
starts, updates and uninstalls. This list is about what only a person with a
real computer can see. You do not have to do everything, and any order is fine.

**Before you start:** [install Gema](../README.md#windows-beta). Use a server that
you are allowed to connect to, and one where a mistake does no harm.

## Reporting

Open an [issue](https://github.com/paradoxicalx/Gema-Terminal/issues) with:

- the point of this list and what happened instead
- your Windows version (press <kbd>Win</kbd>+<kbd>R</kbd>, type `winver`) and the Gema version from **Settings → About**
- a picture, if it helps

**Issues are public.** Remove server addresses, user names and passwords from
pictures and text, and never attach `vault.db`, exports or session logs.

## Installing and starting

| Do this | You should see |
| --- | --- |
| Start the setup file | No question for an administrator password |
| Note what Windows warns about | SmartScreen with **More info → Run anyway**. Tell us if there was another warning, or none, or if your virus scanner did something |
| Start Gema from the Start menu | One window with the Gema icon, and no black window next to it |
| Close Gema and start it again | Everything as you left it |

## Terminal

| Do this | You should see |
| --- | --- |
| Open a local terminal and type `dir` | The list of files, without a noticeable delay |
| Type `exit` | The session ends |
| Copy and paste with `Ctrl+Shift+C` and `Ctrl+Shift+V` | The text once, not twice |
| Type the letters that are special on your keyboard, for example `é`, `ß`, `@`, `\` | The right letters |
| Type with an input method, if you use one (Chinese, Japanese, Korean) | The finished text in the terminal |
| Make the window larger and smaller | The text fits the new size |

## Servers

| Do this | You should see |
| --- | --- |
| Connect with a password and save it | A question about the host key, then the server |
| Restart Gema and connect again | No question for the password |
| Create or import a key and connect with it | The server. Please try an RSA key, too |
| Open SFTP, then upload, download and rename a file | The file on the other side |
| In SFTP, select files and a folder with Ctrl-click and drag them to the other side | All of them on the other side |
| Drop a file from Explorer on the SFTP screen | The file on the server |
| Connect with a security key, if you have one | It asks you to touch the key |
| Open a serial connection, if you have a device | The device in the list and its output |
| Open a Remote Desktop connection, if you use one | The other screen, mouse and keyboard |

## Windows itself

| Do this | You should see |
| --- | --- |
| Press every **Browse** button: importing hosts, importing a key, and export and import in **Settings → Data** | The Windows dialog, and the chosen file in Gema |
| Export your vault to a USB stick | The file, or a message that this drive cannot protect it |
| Set the display scaling to 125% or 150% | Sharp text, nothing cut off |
| Move Gema to a second monitor with another scaling | The same |
| Put the computer to sleep and wake it up | Gema still works; sessions may have ended |

## Updating and removing

| Do this | You should see |
| --- | --- |
| When a new version is out: **Settings → About → Check for updates** | A question before Gema closes, then the new version starts by itself |
| Do the same while two Gema windows are open | Both close, or a message asks you to close Gema |
| Uninstall Gema in the Windows settings | A message that your hosts and passwords were kept |
| Install it again | Your hosts are back |
