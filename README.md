# Stay Awake

A tiny Windows tray app that keeps your PC awake for as long as you choose, **even on battery and with the lid closed**, then puts your sleep settings back exactly as they were.

Use it to let a download, a backup, a render or an AI agent keep working while the screen is locked and dark.

![Stay Awake menu](docs/screenshot.png)

## Download

### [⬇️ Download Stay Awake for Windows](https://github.com/TimWJT/stay-awake/releases/latest)

**Recommended for most people.** On that page, click **Download Stay Awake for Windows** at the top, then open the file it downloads.

It installs for your user only (no admin) and adds Stay Awake to the Start menu. Windows 10 or 11, 64-bit.

The installer isn't code-signed, so the first time Windows may say "Windows protected your PC". Click **More info**, then **Run anyway**.

To uninstall: **Settings → Apps → Installed apps → Stay Awake → Uninstall**. It turns itself off and puts your sleep settings back first.

## How to use it

1. Open **Stay Awake** from the Start menu. A grey moon appears by the clock (it may be under the **^** arrow).
2. Click it and choose **Stay awake for 1 hour**, **for 4 hours** or **until I turn it off**. The icon turns into an amber sun.
3. Optional: **Lock PC and stay awake** turns it on and locks your PC in one click. The screen goes dark on its own, as it normally does when locked.
4. When the time is up, it puts your settings back and closes itself. To stop early, click the sun and choose **Turn off (sleep as normal)**.

| Option | What it does |
|---|---|
| **Stay awake with the lid closed** | Off by default. Also stops the laptop sleeping when you close the lid. Never put a running laptop in a bag. |
| **Battery safety** | Turns itself off when the battery reaches 20%, and won't turn on below that. |

Plugged in, with the lid open and a PC that never sleeps on AC? You don't need this app: **Win+L** already keeps apps running.

## Why not just use a keep-awake app?

Most keep-awake tools (PowerToys Awake, Caffeine and similar) ask Windows to stay awake. On laptops with **Modern Standby**, which is most recent ones, Windows cancels those requests on battery 5 minutes after the normal sleep timer runs out ([Microsoft docs](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-powersetrequest)). They also can't stop lid-close sleep.

Stay Awake instead changes the setting Windows actually follows, then changes it back:

- **Sleep after:** set to *Never* (plugged in and on battery).
- **When I close the lid:** set to *Do nothing*, only if you tick the lid option.

Only the power plan you're using is touched. It runs as a normal user and never asks for admin.

## How your settings get put back

- Your old values are saved to `%LOCALAPPDATA%\StayAwake\state.json` before anything changes.
- Turning it off, the timer ending, the 20% cutoff, closing the app or signing out all put them back.
- A small helper process puts them back if the app crashes or is ended from Task Manager.
- If the PC loses power while it's on, they're put back the next time you open the app.
- If you change one of those settings yourself while it's on, your change is kept.

Stay Awake doesn't start with Windows and leaves nothing running when it's off.

## Updates

When you open Stay Awake it checks GitHub for a newer version, at most once a day. If there is one, a notification says so: click it (or **Install update** in the menu) and it downloads the new installer, checks its signature, installs it and reopens. Updates are signed with an ECDSA P-256 key only the developer holds, and the app refuses any installer that doesn't match.

This is the only time Stay Awake uses the internet. It sends nothing about you or your PC. Untick **Check for updates automatically** in the menu to turn it off; **Check for updates now** still works.

## Limits

- Some work or school PCs lock the power settings. Stay Awake will then say it couldn't change them.
- Choosing **Sleep** from the Start menu or pressing the power button still puts the PC to sleep.
- If the lid is still closed when the time runs out while plugged in, the laptop stays awake until you open it or put it to sleep.

## Build from source

Needs the .NET 8 SDK.

```bash
dotnet test
```

```bash
dotnet publish src/StayAwake/StayAwake.csproj -c Release -r win-x64 --self-contained true -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true -p:EnableCompressionInSingleFile=true -p:DebugType=none -o publish
```

`StayAwake.exe --start 1h|4h|always|<minutes>` opens it already on, and `--quit` closes a running copy. Regenerate the icon with `tools/make-icon.ps1`.

To build the installer, install [Inno Setup 6](https://jrsoftware.org/isinfo.php), publish as above, then run `iscc /DAppVersion=1.0.0 installer\stay-awake.iss`.

## Releasing

Run `powershell -File tools\release.ps1 1.0.1`. It sets the version, runs the tests, commits, tags and pushes. GitHub Actions then builds the installer, signs it with the `UPDATE_SIGNING_KEY` secret and publishes the release. The public half of that key is `assets/update-key.pub`, made once by `tools/make-signing-key.ps1`. Keep the private half backed up: a new key stops installed copies from updating.

## Licence

PolyForm Noncommercial 1.0.0. See [LICENSE](LICENSE).
