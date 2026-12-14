# Stay Awake

A tiny Windows app that keeps your PC awake for as long as you choose, **even on battery and with the lid closed**, then puts your sleep settings back exactly as they were.

Use it to let a download, a backup, a render or an AI agent keep working while the screen is locked and dark.

![Stay Awake](docs/screenshot.png)

## Download

### [⬇️ Download Stay Awake for Windows](https://github.com/TimWJT/stay-awake/releases/latest)

**Recommended for most people.** On that page, click **Download Stay Awake for Windows** at the top, then open the file it downloads.

It installs for your user only (no admin) and adds Stay Awake to the Start menu. Windows 10 or 11, 64-bit.

The installer isn't code-signed, so the first time Windows may say "Windows protected your PC". Click **More info**, then **Run anyway**.

To uninstall: **Settings → Apps → Installed apps → Stay Awake → Uninstall**. It turns itself off and puts your sleep settings back first.

## How to use it

1. Open **Stay Awake** from the Start menu.
2. Pick a duration (**30 min**, **1 hour**, **2 hours**, **4 hours**, **Until off**, or a custom hours/minutes timer). The status turns into an amber sun and shows a live countdown.
3. Optional: **Lock PC and stay awake** turns it on and locks your PC in one click. After 1 minute without input, Stay Awake dims the screen brightness to 0 without letting Windows enter Modern Standby, and brings brightness back as soon as you touch the mouse or keyboard.
   Or **Turn screen off, no password** turns it on and makes the screen go dark after 1 minute without use (0% brightness plus a black overlay, no password needed). Move the mouse or press a key to come back.
4. Closing the window while it's active hides it to the system tray (by the clock) so your session keeps running. Click the sun icon to reopen it, or right-click for quick actions.
5. When the time is up — or when you click **Turn off** or **Quit** — it puts your settings and brightness back cleanly. Closing the window while it's off quits completely.

| Option | What it does |
|---|---|
| **Stay awake with the lid closed** | Off by default. Useful when plugged in; on battery, closing the lid still lets Windows enter Modern Standby and pause jobs. Never put a running laptop in a bag. |
| **Battery safety** | Turns itself off when the battery reaches 20%, and won't turn on below that. |

Plugged in, with the lid open and a PC that never sleeps on AC? You don't need this app: **Win+L** already keeps apps running.

## Why not just use a keep-awake app?

Most keep-awake tools (PowerToys Awake, Caffeine and similar) ask Windows to stay awake. On laptops with **Modern Standby**, which is most recent ones, Windows enters Modern Standby as soon as the display turns off — even if "Sleep after" is set to *Never*. On battery, Windows' standby battery budget then forces hibernation after roughly 5–25 minutes and pauses running jobs.

Stay Awake prevents Windows from turning the display off during a session, and darkens the screen itself instead:

- **Sleep after:** set to *Never* (plugged in and on battery).
- **Turn off my screen after** & **Console lock display timeout:** set to *Never* (plugged in and on battery), alongside an active display-required request, so Windows never enters Modern Standby while Stay Awake is on.
- **When I close the lid:** set to *Do nothing*, only if you tick the lid option.
- **Dark screen after 1 minute without input:** in **Turn screen off, no password** mode (and when locked), Stay Awake sets the panel brightness to 0% (and covers the screen with a black overlay when unlocked) rather than letting Windows power off the display.

Only the power plan you're using is touched. It runs as a normal user and never asks for admin.

## How your settings get put back

- Your old power settings and screen brightness are saved to `%LOCALAPPDATA%\StayAwake\state.json` before anything changes.
- Turning it off, the timer ending, the 20% cutoff, closing the app or signing out all put them back.
- A small helper process puts them back if the app crashes or is ended from Task Manager.
- If the PC loses power while it's on, they're put back the next time you open the app.
- If you change one of those settings yourself while it's on, your change is kept.

Stay Awake doesn't start with Windows and leaves nothing running when it's off.

## Updates

When you open Stay Awake it checks GitHub for a newer version, at most once a day. If there is one, a notification says so: click it (or **Install update** in the menu) and it downloads the new installer, checks its signature, installs it and reopens. Updates are signed with an ECDSA P-256 key only the developer holds, and the app refuses any installer that doesn't match.

This is the only time Stay Awake uses the internet. It sends nothing about you or your PC. Untick **Auto-check** in the footer to turn automatic checks off; **Check for updates** still works.

## Limits

- **Lid closed on battery:** closing the laptop lid switches the panel off in hardware, which still triggers Modern Standby on battery and can cause Windows to hibernate and pause jobs. Keep the lid open on battery, or plug in.
- **Backlight power:** keeping the display logically awake at 0% brightness avoids Modern Standby, at the cost of a small backlight draw (~0.5–1 W on LCD panels).
- Some work or school PCs lock the power settings (or the lock-screen display timeout). Stay Awake will tell you if it couldn't change them.
- Choosing **Sleep** from the Start menu or pressing the power button still puts the PC to sleep.
- If the lid is still closed when the time runs out while plugged in, the laptop stays awake until you open it or put it to sleep.

## Build from source

Needs Rust (stable, MSVC toolchain) and the Windows SDK (for `rc.exe`, which embeds the icon and version info). Stay Awake is a single native exe (Win32 + Direct2D, no .NET).

```bash
cargo test --release
cargo build --release
```

The exe is `target/release/StayAwake.exe`. `StayAwake.exe --start 30m|1h|2h|4h|always|<minutes>` opens it already on, `--tray` starts hidden in the system tray, and `--quit` closes a running copy. Regenerate the icon with `tools/make-icon.ps1`.

To build the installer, install [Inno Setup 6](https://jrsoftware.org/isinfo.php), build as above, then run `iscc /DAppVersion=1.0.0 installer\stay-awake.iss`.

Versions up to 1.1.0 were C# / .NET 8. From 1.2.0 it's Rust, with the same installer AppId, update key (`assets/update-key.pub`), asset names and settings files, so installed 1.x copies update across the switch.

## Releasing

Run `powershell -File tools\release.ps1 1.0.1`. It sets the version, runs the tests, commits, tags and pushes. GitHub Actions then builds the installer, signs it with the `UPDATE_SIGNING_KEY` secret and publishes the release. The public half of that key is `assets/update-key.pub`, made once by `tools/make-signing-key.ps1`. Keep the private half backed up: a new key stops installed copies from updating.

## Licence

PolyForm Noncommercial 1.0.0. See [LICENSE](LICENSE).
