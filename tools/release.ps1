# Releases a new version: sets the version in Cargo.toml, runs the tests, commits, tags and pushes.
# GitHub then builds the installer and publishes the release, and installed copies offer the
# update within a day (or straight away from "Check for updates").
#
#   powershell -File tools\release.ps1 1.0.1

param([Parameter(Mandatory)][string]$Version)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)

if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "Use a version like 1.0.1, not '$Version'." }
if (git status --porcelain) { throw 'There are uncommitted changes. Commit them first, then release.' }
if ((git branch --show-current) -ne 'main') { throw 'Release from the main branch.' }
if (-not (Test-Path assets\update-key.pub)) { throw 'No update signing key yet. Run tools\make-signing-key.ps1 first (see README).' }

git pull --ff-only
if ($LASTEXITCODE -ne 0) { throw 'Could not update from GitHub.' }
git fetch --tags --quiet
if (git tag --list "v$Version") { throw "v$Version is already released." }

$toml = 'Cargo.toml'
$text = Get-Content $toml -Raw
$current = [regex]::Match($text, '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
if ([version]$Version -lt [version]$current) { throw "$Version is lower than the current version $current." }
if ($Version -ne $current) {
    $re = [regex]'(?m)^version\s*=\s*"[^"]+"'
    [IO.File]::WriteAllText((Resolve-Path $toml), $re.Replace($text, "version = `"$Version`"", 1))
}

# Also updates the version in Cargo.lock.
cargo test --release
if ($LASTEXITCODE -ne 0) { git checkout -- $toml Cargo.lock; throw 'Tests failed, so nothing was released.' }

if ($Version -ne $current) {
    git commit -am "Stay Awake $Version"
    if ($LASTEXITCODE -ne 0) { throw 'Commit failed.' }
}
git tag "v$Version"
git push origin main "v$Version"
if ($LASTEXITCODE -ne 0) { throw 'Push failed. The tag exists locally; fix the problem and run: git push origin main v' + $Version }

Write-Host ""
Write-Host "Released v$Version. GitHub is building the installer (about 5 minutes):"
Write-Host "  https://github.com/TimWJT/stay-awake/actions"
