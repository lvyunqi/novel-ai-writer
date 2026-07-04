$ErrorActionPreference = "Stop"

$releaseTag = if ($env:RELEASE_TAG) { $env:RELEASE_TAG } elseif ($env:CNB_BRANCH) { $env:CNB_BRANCH } else { "" }
if ([string]::IsNullOrWhiteSpace($releaseTag)) {
  throw "RELEASE_TAG/CNB_BRANCH is empty; cannot sync app version."
}

if ($releaseTag -notmatch '^v[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$') {
  Write-Host "Skip version sync for non-semver release tag: $releaseTag"
  exit 0
}

$version = $releaseTag.Substring(1)
node scripts/sync-version.mjs $version
if ($LASTEXITCODE -ne 0) {
  throw "sync-version.mjs failed for $releaseTag"
}

function Assert-Version {
  param(
    [string] $File,
    [string] $Actual
  )
  if ($Actual -ne $version) {
    throw "Version mismatch in ${File}: got $Actual, expected $version"
  }
}

$packageVersion = node -p "require('./package.json').version"
$packageLockVersion = node -p "require('./package-lock.json').version"
$cargoText = Get-Content -Raw -Encoding UTF8 "src-tauri/Cargo.toml"
$cargoMatch = [regex]::Match($cargoText, '(?m)^version = "([^"]+)"')
if (-not $cargoMatch.Success) {
  throw "Version pattern not found in src-tauri/Cargo.toml"
}
$tauriVersion = node -p "require('./src-tauri/tauri.conf.json').version"

Assert-Version "package.json" $packageVersion
Assert-Version "package-lock.json" $packageLockVersion
Assert-Version "src-tauri/Cargo.toml" $cargoMatch.Groups[1].Value
Assert-Version "src-tauri/tauri.conf.json" $tauriVersion

Write-Host "App version is synced with tag $releaseTag"
