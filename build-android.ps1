[CmdletBinding()]
param(
    [string]$Sdk = $env:ANDROID_HOME,
    [string]$Ndk = $env:ANDROID_NDK_HOME,
    [string]$Gradle = 'gradle',
    [ValidateSet('arm64-v8a', 'x86_64')]
    [string[]]$Abi = @('arm64-v8a', 'x86_64')
)

$ErrorActionPreference = 'Stop'
if (!$Sdk) { $Sdk = Join-Path $env:LOCALAPPDATA 'Android/Sdk' }
if (!(Test-Path -LiteralPath (Join-Path $Sdk 'platforms/android-36/android.jar'))) {
    throw 'Install Android SDK Platform 36 and set ANDROID_HOME or pass -Sdk.'
}
if (!$Ndk) {
    $Ndk = Get-ChildItem (Join-Path $Sdk 'ndk') -Directory -ErrorAction SilentlyContinue |
        Sort-Object { [version]($_.Name -replace '-.*$', '') } -Descending |
        Select-Object -First 1 -ExpandProperty FullName
}
if (!$Ndk -or !(Test-Path -LiteralPath $Ndk)) {
    throw 'Install an Android NDK (r28 or newer) and pass its directory with -Ndk.'
}
$env:ANDROID_HOME = (Resolve-Path -LiteralPath $Sdk).Path
$toolchain = Join-Path (Resolve-Path -LiteralPath $Ndk).Path 'toolchains/llvm/prebuilt/windows-x86_64/bin'
$gradleTool = (Get-Command $Gradle -ErrorAction Stop).Source
$cargo = Get-Command cargo -ErrorAction SilentlyContinue
$cargoTool = if ($cargo) { $cargo.Source } else { Join-Path $env:USERPROFILE '.cargo/bin/cargo.exe' }
$env:Path = "$(Split-Path -Parent $cargoTool);$env:Path"

function Invoke-Checked([string]$Tool, [string[]]$Arguments) {
    & $Tool @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Tool failed with exit code $LASTEXITCODE." }
}

Push-Location $PSScriptRoot
try {
    $metadata = & $cargoTool metadata --locked --format-version 1 --filter-platform aarch64-linux-android
    if ($LASTEXITCODE -ne 0) { throw 'Cargo could not resolve the pinned Rune source.' }
    $rune = ($metadata | ConvertFrom-Json).packages | Where-Object name -eq 'rune' | Select-Object -First 1
    $runeAndroid = Join-Path (Split-Path -Parent $rune.manifest_path) 'android'
    $stage = Join-Path $PSScriptRoot 'target/android-jni'

    foreach ($architecture in @('arm64-v8a', 'x86_64')) {
        $library = Join-Path $stage "$architecture/libmolo_share.so"
        if ($architecture -notin $Abi -and (Test-Path -LiteralPath $library)) {
            Remove-Item -LiteralPath $library
        }
    }

    foreach ($architecture in $Abi) {
        $target = if ($architecture -eq 'arm64-v8a') { 'aarch64-linux-android' } else { 'x86_64-linux-android' }
        $linker = Join-Path $toolchain "${target}26-clang.cmd"
        if (!(Test-Path -LiteralPath $linker)) { throw "NDK linker is missing at $linker." }
        $variable = "CARGO_TARGET_$($target.ToUpperInvariant().Replace('-', '_'))_LINKER"
        $previous = [Environment]::GetEnvironmentVariable($variable, 'Process')
        try {
            [Environment]::SetEnvironmentVariable($variable, $linker, 'Process')
            Invoke-Checked $cargoTool @('build', '--locked', '--release', '--lib', '-p', 'molo-share',
                '--target', $target, '--target-dir', (Join-Path $PSScriptRoot 'target'))
        }
        finally {
            [Environment]::SetEnvironmentVariable($variable, $previous, 'Process')
        }
        $destination = New-Item -ItemType Directory -Force (Join-Path $stage $architecture)
        Copy-Item -LiteralPath "target/$target/release/libmolo_share.so" -Destination $destination.FullName -Force
    }

    Invoke-Checked $gradleTool @('-p', (Join-Path $PSScriptRoot 'android'), ':app:assembleDebug',
        "-PruneAndroid=$runeAndroid", "-PmoloJni=$stage")
    $dist = New-Item -ItemType Directory -Force (Join-Path $PSScriptRoot 'dist')
    $apk = Join-Path $dist.FullName 'Molo-Share-Android.apk'
    Copy-Item -LiteralPath 'android/app/build/outputs/apk/debug/app-debug.apk' -Destination $apk -Force
    Write-Output $apk
}
finally {
    Pop-Location
}
