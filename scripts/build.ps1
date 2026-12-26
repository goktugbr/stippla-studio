<#
  Stippla Studio - derleme ve yerel kurulum. SPDX-License-Identifier: GPL-3.0-or-later
  Derler, builds\ içine sürümlü kopya koyar. Uygulama kapalıysa app\ içine kurar ve kısayolları oluşturur;
  açıksa dokunmaz: yeni sürüm uygulamanın Güncellemeler sayfasında görünür.
#>
param([switch]$NoShortcut)
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path "$PSScriptRoot\..").Path
. (Join-Path (Split-Path $Root) '_toolchain\env.ps1')
$env:CARGO_TARGET_DIR = Join-Path $Root 'target'
. "$PSScriptRoot\flags.ps1"

Push-Location (Join-Path $Root 'src-tauri')
try {
    cargo +1.99.1 build --release --features tauri/custom-protocol
    if ($LASTEXITCODE) { throw 'cargo build başarısız' }
} finally { Pop-Location }

$version = [regex]::Match((Get-Content (Join-Path $Root 'src-tauri\Cargo.toml') -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
$built = Join-Path $env:CARGO_TARGET_DIR 'release\stippla-studio.exe'
$builds = Join-Path $Root 'builds'
$app = Join-Path $Root 'app'
$exe = Join-Path $app 'Stippla Studio.exe'
New-Item -ItemType Directory -Force $builds, $app | Out-Null
Copy-Item -Force $built (Join-Path $builds "Stippla Studio_$version.exe")

if (Get-Process | Where-Object { $_.Path -eq $exe }) {
    Write-Host "Stippla Studio açık: app klasörüne dokunulmadı. Güncellemeler sayfasından $version sürümüne geçebilirsin."
} else {
    Copy-Item -Force $built $exe
}

if (-not $NoShortcut) {
    # env.ps1 APPDATA'yı değiştirir; gerçek klasörleri Windows'tan sor.
    $shell = New-Object -ComObject WScript.Shell
    foreach ($dir in @([Environment]::GetFolderPath('Desktop'), (Join-Path ([Environment]::GetFolderPath('Programs')) 'Stippla Studio'))) {
        New-Item -ItemType Directory -Force $dir | Out-Null
        $lnk = $shell.CreateShortcut((Join-Path $dir 'Stippla Studio.lnk'))
        $lnk.TargetPath = $exe
        $lnk.WorkingDirectory = $app
        $lnk.IconLocation = "$exe,0"
        $lnk.Description = 'Stippla: install, open and update apps'
        $lnk.Save()
    }
}
Write-Host "Tamam. Stippla Studio ${version}: $exe"
