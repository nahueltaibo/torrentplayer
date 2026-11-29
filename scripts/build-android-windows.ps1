# Builds a debug APK on Windows without Developer Mode. `tauri android build` compiles the Rust
# library, then fails to symlink it into jniLibs; this copies it there and runs Gradle instead.
param([ValidateSet('x86_64', 'aarch64')] [string]$Target = 'x86_64')
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
if (-not $env:ANDROID_HOME) { $env:ANDROID_HOME = "$env:LOCALAPPDATA\Android\Sdk" }
if (-not $env:NDK_HOME) {
    $env:NDK_HOME = (Get-ChildItem "$env:ANDROID_HOME\ndk" | Sort-Object Name | Select-Object -Last 1).FullName
}
# Java's NIO pipes fail with "Unable to establish loopback connection" under a long TEMP path.
$tmp = Join-Path $root 'target\jtmp'
New-Item -ItemType Directory -Force $tmp | Out-Null
$env:TEMP = $tmp; $env:TMP = $tmp
$env:JAVA_TOOL_OPTIONS = "-Djdk.net.unixdomain.tmpdir=$tmp"

$abi = @{ x86_64 = 'x86_64'; aarch64 = 'arm64-v8a' }[$Target]
$triple = @{ x86_64 = 'x86_64-linux-android'; aarch64 = 'aarch64-linux-android' }[$Target]
$variant = @{ x86_64 = 'X86_64'; aarch64 = 'Arm64' }[$Target]

Push-Location $root
try {
    # Fails at the symlink step after a successful compile; the copy below replaces that step.
    & .\ui\node_modules\.bin\tauri.cmd android build --debug --target $Target --apk 2>&1 |
        Select-String -Pattern '^error|Finished' | ForEach-Object { $_.Line }
    $so = "target\$triple\debug\libtorrentplayer_app.so"
    if (-not (Test-Path $so)) { throw "Rust build failed: $so is missing" }
    $jni = "src-tauri\gen\android\app\src\main\jniLibs\$abi"
    New-Item -ItemType Directory -Force $jni | Out-Null
    Copy-Item $so $jni -Force
    Push-Location src-tauri\gen\android
    .\gradlew.bat "assemble${variant}Debug" -x "rustBuild${variant}Debug" -q
    if ($LASTEXITCODE -ne 0) { throw 'Gradle build failed' }
    Pop-Location
    Get-ChildItem src-tauri\gen\android\app\build\outputs\apk -Recurse -Filter *.apk |
        Sort-Object LastWriteTime | Select-Object -Last 1 -ExpandProperty FullName
} finally {
    Pop-Location
}
