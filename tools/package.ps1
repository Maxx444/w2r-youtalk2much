# Packages the release build as out\w2r-youtalk2much-<version>.zip: plugin.json at the top, the
# DLL, README.md and LICENSE (the files a W2R package may hold). Run from the repository root
# after `cargo build --release --target i686-pc-windows-msvc`.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$manifest = Get-Content (Join-Path $root 'plugin.json') -Raw | ConvertFrom-Json
$dll = Join-Path $root "target\i686-pc-windows-msvc\release\$($manifest.entry)"
if (-not (Test-Path $dll)) { throw "build first: $dll not found" }
$out = Join-Path $root 'out'
$stage = Join-Path $out 'stage'
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item (Join-Path $root 'plugin.json'), $dll, (Join-Path $root 'README.md'), (Join-Path $root 'LICENSE') $stage
$zip = Join-Path $out "$($manifest.id)-$($manifest.version).zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip
Remove-Item -Recurse -Force $stage
$hash = (Get-FileHash $dll -Algorithm SHA256).Hash.ToLower()
Write-Output "$zip"
Write-Output "dll sha256 $hash"
