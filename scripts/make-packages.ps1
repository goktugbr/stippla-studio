<#
  Stippla Studio - paket klasörü. SPDX-License-Identifier: GPL-3.0-or-later
  Her uygulamanın denenmiş en yeni kurulumunu, Studio'nun kurulum dosyasını ve dizini tek klasörde toplar.
  USB belleğe ya da bulut klasörüne olduğu gibi kopyalanır. İnternete bir şey göndermez.
  -Release <liste.json>: yalnız listedeki dosyalardan yayın klasörü hazırlar ([{ id, path, sha256 }]), dizin yapmaz.
  "<Uygulama>-builds" klasörünün kendisindekiler denenmiş sayılır; içindeki "test" klasörüne bakılmaz.
#>
param([string]$Base, [string]$Out, [string]$StudioSetup, [string]$GitHub, [string[]]$Skip = @(), [string]$Release)
$ErrorActionPreference = 'Stop'
$Launcher = (Resolve-Path "$PSScriptRoot\..").Path
if (-not $Base) { $Base = Split-Path $Launcher }
if (-not $Out) { $Out = Join-Path $Base ('Releases\' + (Get-Date -Format 'yyyy-MM-dd')) }
if (-not $StudioSetup) { $StudioSetup = Join-Path $Launcher 'builds\setup' }
if (-not $GitHub) { $GitHub = Join-Path $Launcher 'cache\github' }
if (-not $Release -and (Test-Path $Out)) { throw "Klasör zaten var, üzerine yazılmadı: $Out" }

function Read-Json($path) { [IO.File]::ReadAllText($path) | ConvertFrom-Json }

# Desene uyan en yeni dosya: sürüm, sonra derleme numarası.
function Find-Newest($dir, $pattern) {
    if (-not (Test-Path $dir)) { return }
    Get-ChildItem $dir -File | ForEach-Object {
        $m = [regex]::Match($_.Name, $pattern)
        if ($m.Success) {
            $build = if ($m.Groups[2].Success) { [int]$m.Groups[2].Value } else { 0 }
            [pscustomobject]@{ File = $_; Text = $m.Groups[1].Value; Version = [version]$m.Groups[1].Value; Build = $build }
        }
    } | Sort-Object Version, Build | Select-Object -Last 1
}

# Yerleşik katalog, sonra uygulama klasörlerindeki kayıtlar (Studio ile aynı sıra).
$apps = [ordered]@{}
$catalogs = @(Join-Path $Launcher 'src-tauri\catalog.json') + @(Get-ChildItem $Base -Directory | ForEach-Object { Join-Path $_.FullName 'stippla-app.json' } | Where-Object { Test-Path $_ })
foreach ($file in $catalogs) {
    foreach ($app in (Read-Json $file).apps) {
        # Uygulamanın kendi kaydı yalnızca yerleşik kaydın yerine geçer; yeni uygulama eklemez.
        if ($file -eq $catalogs[0] -or $apps.Contains($app.id)) { $apps[$app.id] = $app }
    }
}

$found = @()
if ($Release) {
    # Yalnızca listedeki dosyalar; her birinin beklenen SHA-256 değeri listede yazar.
    foreach ($r in (Read-Json (Resolve-Path $Release).Path)) {
        $app = $apps[$r.id]
        if (-not $app -and $r.id -ne 'studio') { throw "Listede bilinmeyen uygulama: $($r.id)" }
        $script = $app -and $app.install.type -eq 'script'
        $pattern = if (-not $app) { '^Stippla Studio_(\d+(?:\.\d+)+)_x64-setup\.exe$' } elseif ($script) { $app.install.package } else { $app.install.pattern }
        $file = Get-Item -LiteralPath $(if ([IO.Path]::IsPathRooted($r.path)) { $r.path } else { Join-Path $Base $r.path })
        $m = [regex]::Match($file.Name, $pattern)
        if (-not $m.Success) { throw "Dosya adı uygulamaya uymuyor: $($file.Name)" }
        if ((Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash -ne $r.sha256) { throw "SHA-256 listedekinden farklı: $($file.Name)" }
        $build = if ($m.Groups[2].Success) { [int]$m.Groups[2].Value } else { 0 }
        $product = if ($app) { $app.name -replace '^(Stippla )?', 'Stippla ' } else { 'Stippla Studio' }
        $repo = Join-Path $GitHub $product.ToLower().Replace(' ', '-')
        if (Test-Path -LiteralPath $repo) { throw "Klasör zaten var, üzerine yazılmadı: $repo" }
        $found += [pscustomobject]@{ Id = $r.id; Product = $product; Script = $script; Item = [pscustomobject]@{ File = $file; Text = $m.Groups[1].Value; Build = $build } }
    }
}
else {
foreach ($app in $apps.Values) {
    if ($Skip -contains $app.id) { Write-Host "$($app.id): atlandı"; continue }
    $install = $app.install
    $item = switch ($install.type) {
        'nsis' { Find-Newest (Join-Path $Base $install.builds) $install.pattern }
        'script' { if ($install.package) { Find-Newest (Join-Path $Base "$($install.workdir)-builds") $install.package } }
    }
    if ($item) { $found += [pscustomobject]@{ Id = $app.id; Product = $app.name -replace '^(Stippla )?', 'Stippla '; Script = $install.type -eq 'script'; Item = $item } } else { Write-Host "$($app.id): paket yok, listeye girmedi" }
}
$studio = Find-Newest $StudioSetup '^Stippla Studio(?: Test)?_(\d+(?:\.\d+)+)_x64-setup\.exe$'
if (-not $studio) { throw "Studio kurulum dosyası yok: $StudioSetup (scripts\make-setup.ps1)" }
$found += [pscustomobject]@{ Id = 'studio'; Product = 'Stippla Studio'; Script = $false; Item = $studio }
}
$copied = if ($Release) { "$GitHub.tmp" } else { $Out }

$packages = Join-Path $copied 'packages'
New-Item -ItemType Directory -Force $packages | Out-Null
$entries = foreach ($f in $found) {
    # Uygulamanın yanında .sha256 dosyası varsa paket ona uymalı.
    $sum = "$($f.Item.File.FullName).sha256"
    if ((Test-Path -LiteralPath $sum) -and -not [IO.File]::ReadAllText($sum).StartsWith((Get-FileHash $f.Item.File.FullName -Algorithm SHA256).Hash, 'OrdinalIgnoreCase')) { throw "SHA-256 uyuşmuyor: $($f.Item.File.Name)" }
    $target = Join-Path $packages $f.Item.File.Name
    Copy-Item $f.Item.File.FullName $target
    $hash = (Get-FileHash $target -Algorithm SHA256).Hash.ToLower()
    if ($hash -ne (Get-FileHash $f.Item.File.FullName -Algorithm SHA256).Hash.ToLower()) { throw "Kopya farklı: $target" }
    [ordered]@{ id = $f.Id; version = $f.Item.Text; build = $f.Item.Build; file = $f.Item.File.Name; size = (Get-Item $target).Length; sha256 = $hash }
}
$index = [ordered]@{ schema = 1; created = (Get-Date -Format 'yyyy-MM-dd'); packages = @($entries) }
[IO.File]::WriteAllText((Join-Path $packages 'stippla-packages.json'), ($index | ConvertTo-Json -Depth 4))
if (-not $Release) { Copy-Item $studio.File.FullName $Out }

# GitHub yayınlarına elle yüklenecek dosyalar: her depo için bir klasör. Sabit ad, belirli bir yayının adresi (online.rs).
foreach ($f in $found) {
    $entry = $entries | Where-Object { $_.id -eq $f.Id }
    $repo = $f.Product.ToLower().Replace(' ', '-')
    $name = $f.Product.Replace(' ', '-') + $(if ($f.Script) { '.zip' } else { '-setup.exe' })
    $tag = 'v' + $entry.version + $(if ($entry.build) { "-$($entry.build)" })
    $dir = Join-Path $GitHub $repo
    New-Item -ItemType Directory -Force $dir | Out-Null
    Copy-Item -Force (Join-Path $packages $entry.file) (Join-Path $dir $name)
    $info = [ordered]@{ schema = 1; id = $f.Id; product = $f.Product; version = $entry.version; build = $entry.build; file = $name; size = $entry.size; sha256 = $entry.sha256
        url = "https://github.com/goktugbr/$repo/releases/download/$tag/$name" }
    [IO.File]::WriteAllText((Join-Path $dir 'stippla-package.json'), ($info | ConvertTo-Json))
}

$entries | ForEach-Object { '{0,-11} {1,-12} {2,3} {3,8:N1} MB  {4}' -f $_.id, $_.version, $_.build, ($_.size / 1MB), $_.sha256.Substring(0, 12) } | Write-Host
if ($Release) { Remove-Item -LiteralPath $copied -Recurse; Write-Host "Tamam (yüklenmedi): $GitHub"; return }
$total = (Get-ChildItem $Out -Recurse -File | Measure-Object Length -Sum).Sum
Write-Host "GitHub yayınları için (yüklenmedi): $GitHub"
Write-Host ('Tamam: {0}, toplam {1:N1} MB ({2} bayt)' -f $Out, ($total / 1MB), $total)
