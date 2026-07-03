param(
    [string]$OutDir = "$PSScriptRoot\..\local-secrets",
    [string]$Alias = "zhimeng-release",
    [string]$DistinguishedName = "CN=ZhiMeng Release,O=ZhiMeng,C=CN"
)

$ErrorActionPreference = "Stop"

$keytool = Get-Command keytool -ErrorAction SilentlyContinue
if (-not $keytool) {
    throw "keytool not found. Install JDK 17+ or run this on a machine with Java in PATH."
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$keystorePath = Join-Path $OutDir "zhimeng-release.p12"
if (Test-Path $keystorePath) {
    throw "Keystore already exists: $keystorePath. Keep it safe and do not overwrite it."
}

function New-Secret([int]$Length = 32) {
    $chars = "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789".ToCharArray()
    -join (1..$Length | ForEach-Object { $chars[(Get-Random -Maximum $chars.Length)] })
}

$storePassword = New-Secret
$keyPassword = New-Secret

& $keytool.Source -genkeypair `
    -keystore $keystorePath `
    -storetype PKCS12 `
    -storepass $storePassword `
    -alias $Alias `
    -keypass $keyPassword `
    -keyalg RSA `
    -keysize 2048 `
    -validity 10000 `
    -dname $DistinguishedName

$base64 = [Convert]::ToBase64String([IO.File]::ReadAllBytes($keystorePath))
$secretsPath = Join-Path $OutDir "github-secrets.txt"
@(
    "ANDROID_KEYSTORE_BASE64=$base64",
    "ANDROID_KEYSTORE_PASSWORD=$storePassword",
    "ANDROID_KEY_ALIAS=$Alias",
    "ANDROID_KEY_PASSWORD=$keyPassword"
) | Set-Content -Path $secretsPath -Encoding UTF8

Write-Host "Created keystore: $keystorePath"
Write-Host "GitHub Secrets file: $secretsPath"
Write-Host "Store both files securely. Do not commit local-secrets/ to git."
