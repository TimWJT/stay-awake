# Stay Awake — agent notes

Windows desktop & tray app (.NET 8 WPF + WinForms tray icon). It sets the active power plan's "sleep after" to never (and lid close to do nothing, if ticked), and restores the old values when off. Mainly for Tim's own laptop, public on GitHub.

## Release an update

1. Commit the change on `main`.
2. Run `powershell -File tools\release.ps1 <x.y.z>` (next version). It sets the version in the csproj, runs the tests, commits, tags `v<x.y.z>` and pushes.
3. GitHub Actions (`.github/workflows/release.yml`) builds `StayAwake-<x.y.z>-setup.exe` with Inno Setup, signs it with the `UPDATE_SIGNING_KEY` secret (`<file>.sig`) and publishes the release.
4. Installed copies check `releases/latest` at most once every 20 hours when opened, offer the update, and only run an installer whose `.sig` matches `assets/update-key.pub`.

Never change `assets/update-key.pub` or the installer's AppId: installed copies would stop updating.

## Rules

- Everything that changes power settings goes through `Session` (saved to `state.json` before any change, restored on off, exit, sign-out, crash via the `--watch` process, or next launch). Keep `tests/StayAwake.Tests/SessionTests.cs` passing.
- The only network use is the update check and download from github.com. Don't add any other.
- Test changes for real with `publish\StayAwake.exe --start <minutes>` and read the values back with `powercfg /qh SCHEME_CURRENT SUB_SLEEP STANDBYIDLE`; check they are restored afterwards.
