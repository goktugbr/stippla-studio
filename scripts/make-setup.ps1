<#
  Stippla Studio - kurulum dosyası. SPDX-License-Identifier: GPL-3.0-or-later
  builds\setup içine "Stippla Studio_<sürüm>_x64-setup.exe" koyar. Kurulu kopyaya dokunmaz.
  -Name ve -Version yalnızca deneme içindir: başka adla kurulan kopya gerçeğinin kayıtlarını kullanmaz.
#>
param([string]$Name = 'Stippla Studio', [string]$Version, [string]$Out, [switch]$FakeGitHub)
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path "$PSScriptRoot\..").Path
$Base = Split-Path $Root
. (Join-Path $Base '_toolchain\env.ps1')
$env:RUSTUP_TOOLCHAIN = '1.99.1'
$env:CARGO_TARGET_DIR = Join-Path $Root 'target'
. "$PSScriptRoot\flags.ps1"
$cli = Join-Path $Base 'Trace\node_modules\@tauri-apps\cli\tauri.js'
if (-not (Test-Path $cli)) { throw "Tauri CLI yok: $cli" }
if (-not $Out) { $Out = Join-Path $Root 'builds\setup' }

$config = @{}
if ($Version) { $config.version = $Version; $env:STIPPLA_VERSION = $Version }
if ($Name -ne 'Stippla Studio') {
    $config.productName = $Name
    $config.mainBinaryName = $Name
    $config.identifier = 'com.stippla.studio.' + ($Name -replace '^Stippla Studio\s*' -replace '\W').ToLower()
    $env:STIPPLA_PRODUCT = $Name
}
$arguments = @('build', '--bundles', 'nsis')
if ($FakeGitHub) {
    if ($Name -eq 'Stippla Studio') { throw '-FakeGitHub yalnızca deneme adıyla' }
    $arguments += '--features', 'fake-github'
}
if ($config.Count) {
    $file = Join-Path $env:TEMP 'stippla-setup-config.json'
    [IO.File]::WriteAllText($file, ($config | ConvertTo-Json))
    $arguments += '--config', $file
}
$bundle = Join-Path $env:CARGO_TARGET_DIR 'release\bundle\nsis'
$start = Get-Date
Push-Location $Root
try {
    # Tauri ilerlemesini hata kanalına yazar.
    $ErrorActionPreference = 'Continue'
    node $cli @arguments
    if ($LASTEXITCODE) { throw 'tauri build başarısız' }
} finally { Pop-Location; $ErrorActionPreference = 'Stop' }
$setup = Get-ChildItem $bundle -Filter "${Name}_*_x64-setup.exe" | Where-Object LastWriteTime -ge $start | Sort-Object LastWriteTime | Select-Object -Last 1
if (-not $setup) { throw 'Kurulum dosyası oluşmadı' }
New-Item -ItemType Directory -Force $Out | Out-Null
Copy-Item -Force $setup.FullName $Out
Write-Host "Tamam: $(Join-Path $Out $setup.Name)"
