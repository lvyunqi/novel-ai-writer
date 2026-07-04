$ErrorActionPreference = "Stop"

$releaseTag = if ($env:RELEASE_TAG) { $env:RELEASE_TAG } else { "windows-$(git rev-parse --short HEAD)" }
$releaseDir = "cnb-release"

Write-Host "Node: $(node --version)"
Write-Host "npm: $(npm --version)"
Write-Host "Rust: $(rustc --version)"
Write-Host "Release tag: $releaseTag"

powershell -NoProfile -ExecutionPolicy Bypass -File ".cnb/scripts/sync-version-from-tag.ps1"

npm ci
npx tauri build --ci

New-Item -ItemType Directory -Force -Path $releaseDir | Out-Null

$bundleRoot = "src-tauri/target/release/bundle"
$artifacts = Get-ChildItem -Path $bundleRoot -Recurse -File -ErrorAction SilentlyContinue |
  Where-Object { $_.Extension -in @(".msi", ".exe") }
foreach ($artifact in $artifacts) {
  Copy-Item -LiteralPath $artifact.FullName -Destination $releaseDir -Force
}

@"
# ZhiMeng Windows Desktop Build

- Source commit: $(git rev-parse --short HEAD)
- Release tag: $releaseTag
- Packages: MSI and NSIS/EXE when supported by the Windows Tauri bundler.
- Runner note: this job requires a CNB Windows/self-hosted runner with Node.js, Rust, WebView2 packaging dependencies, and Tauri CLI support.
"@ | Set-Content -Path "$releaseDir/RELEASE_NOTES.md" -Encoding UTF8

Write-Host "Collected CNB Windows desktop release files:"
Get-ChildItem -Path $releaseDir -Force | Format-Table Name, Length

$count = @(
  Get-ChildItem -Path $releaseDir -File -ErrorAction SilentlyContinue |
    Where-Object { $_.Extension -in @(".msi", ".exe") }
).Count
if ($count -le 0) {
  throw "No Windows release artifacts were collected from $bundleRoot"
}

if (Get-Command bash -ErrorAction SilentlyContinue) {
  bash .cnb/scripts/publish-software-update.sh
} else {
  Write-Warning "bash is unavailable; skipped public software update publishing. CNB Release assets were still collected."
}
