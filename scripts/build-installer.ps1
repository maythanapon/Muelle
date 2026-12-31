# Builds the one-step installer: Muelle_<version>_x64-setup.exe, plus a copy
# named Muelle_ultimate_<version>_x64-setup.exe for our custom build.
# Usage: scripts/build-installer.ps1   (from any folder)
#
# With TAURI_SIGNING_PRIVATE_KEY (and TAURI_SIGNING_PRIVATE_KEY_PASSWORD) set,
# it also writes the updater signature (<installer>.sig). Without them it
# builds an unsigned installer, fine for local testing.

# Not 'Stop': Windows PowerShell turns cargo's progress on stderr into errors;
# each native step checks $LASTEXITCODE instead.
$ErrorActionPreference = 'Continue'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
    $triple = 'x86_64-pc-windows-msvc'

    cargo build --release -p muelle -p muelle-hook
    if ($LASTEXITCODE) { throw 'cargo build muelle failed' }

    # Tauri bundles sidecars from src-tauri/binaries/<name>-<target triple>.exe.
    $binaries = Join-Path $root 'apps/settings/src-tauri/binaries'
    New-Item -ItemType Directory -Force $binaries -ErrorAction Stop | Out-Null
    Copy-Item (Join-Path $target 'release/muelle.exe') (Join-Path $binaries "muelle-$triple.exe") -Force -ErrorAction Stop
    # The genie's minimize hook, installed next to muelle.exe (a bundle resource).
    Copy-Item (Join-Path $target 'release/muelle_hook.dll') (Join-Path $binaries 'muelle_hook.dll') -Force -ErrorAction Stop

    $configs = @('--config', 'src-tauri/tauri.bundle.conf.json')
    if (-not $env:TAURI_SIGNING_PRIVATE_KEY) {
        Write-Warning 'TAURI_SIGNING_PRIVATE_KEY is not set: building without the updater signature.'
        $unsigned = Join-Path $env:TEMP 'muelle-unsigned.conf.json'
        '{ "bundle": { "createUpdaterArtifacts": false } }' | Set-Content -Encoding ascii $unsigned
        $configs += @('--config', $unsigned)
    }

    # `pnpm build` checks types with Bun. Without it, TypeScript's own compiler
    # does the same check.
    if (-not (Get-Command bun -ErrorAction SilentlyContinue)) {
        $noBun = Join-Path $env:TEMP 'muelle-no-bun.conf.json'
        '{ "build": { "beforeBuildCommand": "pnpm exec tsc --noEmit && pnpm exec vite build" } }' | Set-Content -Encoding ascii $noBun
        $configs += @('--config', $noBun)
    }

    Push-Location (Join-Path $root 'apps/settings')
    try {
        pnpm tauri build @configs
        if ($LASTEXITCODE) { throw 'tauri build failed' }
    } finally { Pop-Location }

    # Our custom build: copy each artifact to Muelle_ultimate_<version>_... so it
    # is never mistaken for an official release. The original names stay, because
    # .github/workflows/release.yml expects them.
    $nsis = Join-Path $target 'release/bundle/nsis'
    $ultimate = foreach ($file in Get-ChildItem (Join-Path $nsis 'Muelle_*-setup.exe*') -Exclude 'Muelle_ultimate_*') {
        $copy = Join-Path $nsis ($file.Name -replace '^Muelle_', 'Muelle_ultimate_')
        Copy-Item $file.FullName $copy -Force -ErrorAction Stop
        Get-Item $copy
    }
    $ultimate |
        Select-Object FullName, @{ n = 'MB'; e = { [math]::Round($_.Length / 1MB, 2) } }
} finally { Pop-Location }
