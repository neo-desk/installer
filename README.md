# NeoToolbox

Every Neo app in one window: the version on this computer, the newest on the channel it follows, and a button to install or update it, or all of them at once. On Linux the list includes NeoBar, the bar along the top of Neo's own desktop, which is made for Linux only. Each app's Stable or Nightly choice is shown and can be changed here; it is the same setting as in the app's own settings and in Settings ▸ Updates.

The apps still update themselves, and each still has its own Install and Restart buttons in its settings when an update arrives. Updating an app that is open puts the new program in place and tells the app, so that its Restart button shows at once.

Each installed app can also be uninstalled or reinstalled, and every app reinstalled at once. Both remove every copy of the app on the computer, whether it came from a release or was built from source, including bundles from before the apps were renamed (`Neo Files.app`); the window lists what was found before anything goes. The app's own settings and data (Apollo's memory, Files' bookmarks, NeoShell's reminders, …) go only when that box is ticked; the user's own files and the settings all Neo apps share are never touched. Reinstalling fetches and checks the release before removing anything. NeoToolbox itself is not offered: it updates itself.

Closing NeoToolbox's window leaves it running in the system tray (the menu bar on a Mac), where it goes on checking for updates. Its icon opens the window again, and its menu says what it found, checks again or quits. Opening NeoToolbox again while it runs brings back the window of the copy that is running. On a Linux desktop with no tray (GNOME without the AppIndicator extension), there is no icon, and closing the window quits, so it is never left running where it cannot be reached.

Installing an app that is not here yet puts it where `cargo xtask install` would, and in the app launcher (a menu entry and icon on Linux, a bundle in `~/Applications` on macOS, a Start menu shortcut on Windows).

Part of [Neo](https://github.com/neo-desk/toolkit), whose toolkit and shared parts it takes at the revision named in `Cargo.toml`. The list of apps and what installing one does are in the toolkit (`neo_xtask::catalog` and `neo_xtask::launcher`), which `neo apps`, `neo install` and `neo update` use too.

NeoToolbox was called the Installer. Its program, its repository, its release files and its settings file keep the name `neo-installer`, so a copy installed under the old name updates to NeoToolbox and keeps its settings. The first time the new program runs it renames what was installed: the Mac app, the Linux menu entry and the Windows Start menu shortcut.

```sh
cargo run                                   # run it from here
cargo run -- --snapshot target/snapshots    # pictures of it with made-up apps and releases
cargo xtask install                         # build it and add it to this computer's app launcher, following stable
cargo xtask install --from stable           # or install the newest release (or --from nightly)
cargo test
```

## Getting it

On a Mac, download `NeoToolbox-macos-aarch64.dmg` from the [latest release](https://github.com/neo-desk/installer/releases/latest), open it and drag NeoToolbox into Applications. That is the one install by hand: from then on NeoToolbox updates itself, and installs and updates the other apps. It is not signed by Apple yet, so the first time it opens macOS blocks it; open it once more from System Settings ▸ Privacy & Security ▸ Open Anyway.

On Linux and Windows, download the program for your computer from the same release (`NeoToolbox-linux-x86_64`, `NeoToolbox-linux-aarch64`, `NeoToolbox-windows-x86_64.exe`) and run it. On Windows the program carries NeoToolbox's name and icon, so Explorer, the taskbar and Task Manager show NeoToolbox. The same files under the old `neo-installer-` names stay in each release, for copies installed before the rename to update from.

## Commands

`neo run installer.refresh`, `installer.install APP`, `installer.update-all`, `installer.channel APP stable|nightly`, `installer.uninstall APP` and `installer.reinstall APP` (which ask first), `installer.app-settings APP` and `installer.back`; `installer.restart APP`, `installer.show`, `installer.hide` and `installer.quit`; `neo watch installer installed failed` shows what it installs.

## Trying it without releases

`NEO_UPDATE_URL` stands in for GitHub: with `{repo}` in it, each app's releases are read from their own folder, such as `NEO_UPDATE_URL='file:///tmp/releases/{repo}'` for `/tmp/releases/files/stable/manifest.toml`.

## Releases and updates

A tag `vX.Y.Z` matching the version in `Cargo.toml` releases that version on the **stable** channel; `main` is released every night it changes on the **nightly** channel, as the pre-release tagged `nightly` (`.github/workflows/release.yml`). The Mac files follow in the same release once one of GitHub's Macs is free (`.github/workflows/mac.yml`); until then an app on a Mac stays as it is, and NeoToolbox shows a new app as being built. NeoToolbox updates itself like the other apps, and lists itself among them.
