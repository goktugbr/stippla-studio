# Derleme bayrakları (build.ps1 ve make-setup.ps1 içinden çağrılır). SPDX-License-Identifier: GPL-3.0-or-later
# Bu değişken src-tauri\.cargo\config.toml içindeki rustflags değerinin yerine geçer; crt-static bu yüzden burada da yazar.
# Programın içinde derleyen bilgisayarın klasörleri kalmasın diye yollar kısaltılır.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$project = (Resolve-Path "$PSScriptRoot\..").Path
$rustc = & rustc '+1.99.1' --print sysroot
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-C', 'target-feature=+crt-static'
    '--remap-path-prefix', "$project=studio"
    '--remap-path-prefix', "$rustc=rust"
    '--remap-path-prefix', "$cargoHome=cargo"
) -join [char]0x1f
# C kaynaklarında __FILE__ de tam yolu yazar: /d1trimfile baştaki klasörü atar. Yolda boşluk olabildiği için tırnaklıdır.
$env:CC_SHELL_ESCAPED_FLAGS = '1'
$env:CFLAGS_x86_64_pc_windows_msvc = "/DNDEBUG '/d1trimfile:$cargoHome\'"
