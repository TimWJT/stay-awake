# Stay Awake — agent notes

Windows desktop & tray app in Rust (Win32 + Direct2D/DirectWrite, `windows` crate; no .NET). It sets the active power plan's sleep and display timeouts to never (and lid close to do nothing, if ticked), and restores the old values when off. Mainly for Tim's own laptop, public on GitHub.

Versions up to 1.1.0 were C# / WPF (.NET 8); that code is in git history (last C# commit `b5dd33c`). The Rust version keeps everything an installed copy depends on: `%LOCALAPPDATA%\StayAwake\state.json` and `prefs.json` (same JSON keys), the `Local\StayAwake.*` mutex and event names, `StayAwake.exe` and its `--start/--tray/--quit/--watch` arguments, the installer AppId, and the update asset names, signature format and key.

## Layout

- `src/session.rs`: everything that changes power settings or brightness, and `state.json` (C# format, tested against a file the C# build wrote: `tests/csharp-state.json`).
- `src/controller.rs`: on/off, timer, 20% battery cut-off, dark-screen mode, prefs, update state. No window code; tested with fakes.
- `src/power.rs`: the real power plan (powrprof), WMI brightness, battery, keep-awake, lock.
- `src/app.rs` (window, tray, message loop), `src/ui.rs` (layout + Direct2D renderer), `src/tray.rs`, `src/overlay.rs` (black dark-screen window), `src/update.rs`, `src/main.rs` (`--watch` helper and `--quit`).

## Release an update

1. Commit the change on `main`.
2. Run `powershell -File tools\release.ps1 <x.y.z>` (next version). It sets the version in `Cargo.toml` (the exe's version info comes from there via `build.rs`), runs the tests, commits, tags `v<x.y.z>` and pushes.
3. GitHub Actions (`.github/workflows/release.yml`) builds `StayAwake-<x.y.z>-setup.exe` with Inno Setup, signs it with the `UPDATE_SIGNING_KEY` secret (`<file>.sig`) and publishes the release.
4. Installed copies check `releases/latest` at most once every 20 hours when opened, offer the update, and only run an installer whose `.sig` matches `assets/update-key.pub`. Builds that aren't installed (no `unins000.exe` next to the exe, e.g. `target\release`) never check by themselves.

Never change `assets/update-key.pub`, the installer's AppId, the exe name, the asset names or the mutex names: installed copies would stop updating.

## Rules

- Everything that changes power settings goes through `Session` (saved to `state.json` before any change, restored on off, exit, sign-out, crash via the `--watch` process, or next launch). Keep the tests in `src/session.rs` and `src/controller.rs` passing (`cargo test --release`).
- The only network use is the update check and download from github.com. Don't add any other.
- Never run `--start` or click a start button on a PC you're only testing on: it really changes power settings. Test logic with the fakes in the unit tests. To test for real (Tim's laptop), run `target\release\StayAwake.exe --start <minutes>` and read the values back with `powercfg /qh SCHEME_CURRENT SUB_SLEEP STANDBYIDLE`; check they are restored afterwards.
