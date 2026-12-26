//! İşletim sistemi yardımcıları: kayıt defteri, süreçler, disk, PowerShell.

use crate::core::Place;
use crate::download::{Control, Stop};
use crate::i18n::say;
use crate::setup::Drive;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use sysinfo::{Disks, ProcessesToUpdate, System};

/// Konsol penceresi açmadan çalışan komut.
pub fn hidden(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

pub fn same_path(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_lowercase();
    norm(a) == norm(b)
}

/// NVIDIA ekran kartı.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Card {
    /// Bayt; sürücü yazmadıysa bilinmez.
    pub memory: Option<u64>,
}

/// Takılı ve sürücüsü çalışan NVIDIA kartlarından belleği en büyük olanı.
/// Yalnızca sürücünün kayıtları okunur; kart uyandırılmaz ve kullanılmaz.
#[cfg(windows)]
pub fn nvidia_card() -> Option<Card> {
    use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};
    let open = |path: &str| RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(format!(r"SYSTEM\CurrentControlSet\{path}")).ok();
    let present = open(r"Services\nvlddmkm\Enum")?;
    let count: u32 = present.get_value("Count").ok()?;
    let cards = (0..count).filter_map(|n| {
        let device: String = present.get_value(n.to_string()).ok()?;
        let memory = || -> Option<u64> {
            let driver: String = open(&format!(r"Enum\{device}"))?.get_value("Driver").ok()?;
            open(&format!(r"Control\Class\{driver}"))?.get_value("HardwareInformation.qwMemorySize").ok()
        };
        Some(Card { memory: memory() })
    });
    cards.max_by_key(|c| c.memory)
}

#[cfg(not(windows))]
pub fn nvidia_card() -> Option<Card> {
    None
}

/// Çalışan süreçlerin (ad, exe yolu) listesi.
pub fn processes() -> Vec<(String, Option<PathBuf>)> {
    let Ok(mut sys) = System::new() else { return Vec::new() };
    sys.refresh_processes(ProcessesToUpdate::All, true);
    sys.processes().values().map(|p| (p.name().to_string_lossy().to_lowercase(), p.exe().map(Path::to_path_buf))).collect()
}

/// `path` yolunun bulunduğu diskin (boş, toplam) alanı.
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let disks = Disks::new_with_refreshed_list().ok()?;
    // ComfyUI yolları "D:/..." biçiminde de yazılabilir.
    let target = path.to_string_lossy().replace('/', std::path::MAIN_SEPARATOR_STR).to_lowercase();
    disks
        .iter()
        .filter(|d| target.starts_with(&d.mount_point().to_string_lossy().to_lowercase()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| (d.available_space(), d.total_space()))
}

/// Klasörün bulunduğu sürücünün biçimi, ör. "NTFS".
pub fn drive_format(path: &Path) -> Option<String> {
    let disks = Disks::new_with_refreshed_list().ok()?;
    let target = path.to_string_lossy().replace('/', std::path::MAIN_SEPARATOR_STR).to_lowercase();
    disks
        .iter()
        .filter(|d| target.starts_with(&d.mount_point().to_string_lossy().to_lowercase()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.file_system().to_string_lossy().into_owned())
}

/// Programların kurulabileceği sürücüler.
pub fn drives() -> Vec<Drive> {
    let Ok(disks) = Disks::new_with_refreshed_list() else { return Vec::new() };
    let usable = |d: &sysinfo::Disk| !d.is_removable() && d.file_system().eq_ignore_ascii_case("NTFS");
    disks.iter().map(|d| Drive { mount: d.mount_point().into(), free: d.available_space(), usable: usable(d) }).collect()
}

/// Bu kullanıcının kayıt defterinden metin okur.
#[cfg(windows)]
pub fn read_value(key: &str, name: &str) -> Option<String> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER).open_subkey(key).and_then(|k| k.get_value::<String, _>(name)).ok().filter(|v| !v.is_empty())
}

#[cfg(windows)]
pub fn write_value(key: &str, name: &str, value: &str) -> Result<(), String> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER).create_subkey(key).and_then(|k| k.0.set_value(name, &value)).map_err(|e| e.to_string())
}

#[cfg(not(windows))]
pub fn read_value(_key: &str, _name: &str) -> Option<String> {
    None
}

#[cfg(not(windows))]
pub fn write_value(_key: &str, _name: &str, _value: &str) -> Result<(), String> {
    Ok(())
}

/// Kurulu fontların kayıtları: "Ad (TrueType)" -> dosya. Bu kullanıcının ve bütün bilgisayarın anahtarı aynı addadır.
pub const FONT_KEY: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Fonts";

/// Bütün bilgisayarda ve `key` altında (bu kullanıcı) kayıtlı font adları.
#[cfg(windows)]
pub fn font_names(key: &str) -> Vec<String> {
    use winreg::{enums::*, RegKey};
    let names = |hive, path: &str| match RegKey::predef(hive).open_subkey(path) {
        Ok(k) => k.enum_values().flatten().map(|(name, _)| name).collect(),
        Err(_) => Vec::new(),
    };
    [names(HKEY_LOCAL_MACHINE, FONT_KEY), names(HKEY_CURRENT_USER, key)].concat()
}

#[cfg(windows)]
#[link(name = "gdi32")]
extern "system" {
    fn AddFontResourceW(path: *const u16) -> i32;
    fn RemoveFontResourceW(path: *const u16) -> i32;
}

#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Fontu bu kullanıcı için kaydeder ve açık oturuma hemen ekler.
#[cfg(windows)]
pub fn add_font(key: &str, name: &str, path: &Path) -> Result<(), String> {
    let wide = wide(path);
    // SAFETY: yol sıfırla biter ve çağrı boyunca yaşar.
    if unsafe { AddFontResourceW(wide.as_ptr()) } == 0 {
        return Err(format!("AddFontResource: {}", path.display()));
    }
    write_value(key, &format!("{name} (TrueType)"), &path.to_string_lossy()).inspect_err(|_| {
        // SAFETY: yukarıdakiyle aynı.
        unsafe { RemoveFontResourceW(wide.as_ptr()) };
    })
}

/// Kaydı yalnızca bizim dosyamızı gösteriyorsa siler. Zaten yoksa sorun değildir.
#[cfg(windows)]
pub fn remove_font(key: &str, name: &str, path: &Path) -> Result<(), String> {
    use winreg::{enums::*, RegKey};
    let value = format!("{name} (TrueType)");
    if read_value(key, &value).is_some_and(|v| Path::new(&v) == path) {
        let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(key, KEY_SET_VALUE).map_err(|e| e.to_string())?;
        key.delete_value(&value).map_err(|e| e.to_string())?;
    }
    // SAFETY: yol sıfırla biter ve çağrı boyunca yaşar.
    unsafe { RemoveFontResourceW(wide(path).as_ptr()) };
    Ok(())
}

/// Açık programlara font listesinin değiştiğini haber verir.
#[cfg(windows)]
pub fn fonts_changed() {
    #[link(name = "user32")]
    extern "system" {
        fn PostMessageW(hwnd: isize, message: u32, wparam: usize, lparam: isize) -> i32;
    }
    const BROADCAST: isize = 0xffff;
    const WM_FONTCHANGE: u32 = 0x1d;
    // SAFETY: işaretçi taşımayan, beklemeyen bir ileti.
    unsafe { PostMessageW(BROADCAST, WM_FONTCHANGE, 0, 0) };
}

#[cfg(all(test, windows))]
pub fn font_paths(key: &str) -> Vec<String> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER).open_subkey(key).map(|k| k.enum_values().flatten().map(|v| v.0).collect()).unwrap_or_default()
}

#[cfg(all(test, windows))]
pub fn delete_test_key(key: &str) -> std::io::Result<()> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    assert!(key.starts_with(r"Software\StipplaStudioTest"));
    RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(key)
}

#[cfg(not(windows))]
pub fn font_names(_key: &str) -> Vec<String> {
    Vec::new()
}

#[cfg(not(windows))]
pub fn add_font(_key: &str, _name: &str, _path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(not(windows))]
pub fn remove_font(_key: &str, _name: &str, _path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(not(windows))]
pub fn fonts_changed() {}

/// Bu süreç kapanınca kurulum dosyasını sessizce çalıştırır, sonra uygulamayı yeniden açar.
pub fn hand_over(setup: &Path, hidden_start: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let script = "Wait-Process -Id $env:ST_PID -Timeout 60 -ErrorAction SilentlyContinue; \
                  try { Start-Process -FilePath $env:ST_SETUP -ArgumentList '/S','/UPDATE','/NS' -Wait } catch {}; \
                  Remove-Item -LiteralPath $env:ST_SETUP -ErrorAction SilentlyContinue; \
                  Start-Process -FilePath $env:ST_EXE";
    hidden("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .env("ST_PID", std::process::id().to_string())
        .env("ST_SETUP", setup)
        .env("ST_EXE", exe)
        .env(crate::HIDDEN_VAR, if hidden_start { "1" } else { "0" })
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| say!("e_powershell", error = e.to_string()))
}

/// Denetim Masası'ndaki kurulum kaydı. Kullanıcıya özel kurulum varsa o öne geçer.
#[derive(Debug, Clone)]
pub struct Installed {
    pub version: String,
    pub dir: PathBuf,
    pub exe: PathBuf,
}

#[cfg(windows)]
pub fn installed(product: &str) -> Option<Installed> {
    use winreg::{enums::*, RegKey};
    const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
    // Tauri'nin "currentUser" kurulumu adın sonuna " (User)" ekler.
    let user = format!("{product} (User)");
    for (hive, name) in [(HKEY_CURRENT_USER, user.as_str()), (HKEY_CURRENT_USER, product), (HKEY_LOCAL_MACHINE, product)] {
        let Ok(key) = RegKey::predef(hive).open_subkey(format!(r"{UNINSTALL}\{name}")) else { continue };
        let text = |name: &str| key.get_value::<String, _>(name).ok().map(|v| v.trim_matches('"').to_string());
        if let (Some(version), Some(dir), Some(exe)) = (text("DisplayVersion"), text("InstallLocation"), text("MainBinaryName")) {
            let dir = PathBuf::from(dir);
            let exe = dir.join(exe);
            if exe.is_file() {
                return Some(Installed { version, exe, dir });
            }
        }
    }
    None
}

#[cfg(not(windows))]
pub fn installed(_product: &str) -> Option<Installed> {
    None
}

/// Windows, uygulamalar için koyu görünümü mü kullanıyor?
const THEME_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

/// Görev çubuğu açık renk mi? Uygulamaların renginden ayrı bir ayardır.
#[cfg(windows)]
pub fn taskbar_is_light() -> bool {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(THEME_KEY)
        .and_then(|k| k.get_value::<u32, _>("SystemUsesLightTheme"))
        .is_ok_and(|light| light == 1)
}

#[cfg(not(windows))]
pub fn taskbar_is_light() -> bool {
    false
}

/// Windows'un renk ayarı değişene kadar bekler. İzlenemiyorsa `false` döndürür.
#[cfg(windows)]
pub fn wait_for_theme_change() -> bool {
    use winreg::{enums::*, RegKey};
    #[link(name = "advapi32")]
    extern "system" {
        fn RegNotifyChangeKeyValue(key: isize, subtree: i32, filter: u32, event: isize, asynchronous: i32) -> i32;
    }
    const VALUES: u32 = 4; // REG_NOTIFY_CHANGE_LAST_SET
    let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(THEME_KEY, KEY_NOTIFY) else { return false };
    // SAFETY: anahtar çağrı boyunca açıktır.
    unsafe { RegNotifyChangeKeyValue(key.raw_handle() as isize, 0, VALUES, 0, 0) == 0 }
}

#[cfg(not(windows))]
pub fn wait_for_theme_change() -> bool {
    false
}

/// Görev çubuğunun bulunduğu ekranda bildirim alanı simgesinin piksel boyutu.
#[cfg(windows)]
pub fn tray_icon_size() -> u32 {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(class: *const u16, title: *const u16) -> *mut c_void;
        fn GetDpiForWindow(hwnd: *mut c_void) -> u32;
        fn GetDpiForSystem() -> u32;
        fn GetSystemMetricsForDpi(index: i32, dpi: u32) -> i32;
    }
    const SMALL_ICON: i32 = 49; // SM_CXSMICON
    let class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
    // SAFETY: yalnızca okuma; görev çubuğu yoksa DPI 0 döner.
    let size = unsafe {
        let dpi = match GetDpiForWindow(FindWindowW(class.as_ptr(), std::ptr::null())) {
            0 => GetDpiForSystem(),
            dpi => dpi,
        };
        GetSystemMetricsForDpi(SMALL_ICON, dpi)
    };
    size.max(16) as u32
}

#[cfg(not(windows))]
pub fn tray_icon_size() -> u32 {
    32
}

#[cfg(windows)]
pub fn prefers_dark() -> bool {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(THEME_KEY)
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .is_ok_and(|light| light == 0)
}

#[cfg(not(windows))]
pub fn prefers_dark() -> bool {
    false
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Görev Yöneticisi'nin "Başlangıç uygulamaları" kararları. İlk bayt tekse giriş kapatılmıştır.
const APPROVED_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const RUN_NAME: &str = crate::PRODUCT;

fn run_command() -> Option<String> {
    Some(format!("\"{}\" --hidden", std::env::current_exe().ok()?.display()))
}

/// Bu kopya Windows ile birlikte başlıyor mu?
pub fn autostart() -> bool {
    run_command().is_some_and(|c| autostart_in(RUN_KEY, APPROVED_KEY, &c))
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    let command = run_command().ok_or_else(|| say!("e_autostart", error = "exe"))?;
    set_autostart_in(RUN_KEY, APPROVED_KEY, &command, on).map_err(|e| say!("e_autostart", error = e.to_string()))
}

#[cfg(windows)]
fn autostart_in(run: &str, approved: &str, command: &str) -> bool {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let entry = user.open_subkey(run).and_then(|k| k.get_value::<String, _>(RUN_NAME));
    let refused = user.open_subkey(approved).and_then(|k| k.get_raw_value(RUN_NAME)).is_ok_and(|v| v.bytes.first().is_some_and(|b| b & 1 == 1));
    entry.is_ok_and(|e| e.eq_ignore_ascii_case(command)) && !refused
}

#[cfg(windows)]
fn set_autostart_in(run: &str, approved: &str, command: &str, on: bool) -> std::io::Result<()> {
    use winreg::{enums::*, RegKey};
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let remove = |path: &str| match user.open_subkey_with_flags(path, KEY_SET_VALUE).and_then(|k| k.delete_value(RUN_NAME)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    // Eski "kapalı" kararı kalırsa Windows yeni girişi de çalıştırmaz.
    remove(approved)?;
    if on {
        user.create_subkey(run)?.0.set_value(RUN_NAME, &command)
    } else {
        remove(run)
    }
}

#[cfg(not(windows))]
fn autostart_in(_run: &str, _approved: &str, _command: &str) -> bool {
    false
}

#[cfg(not(windows))]
fn set_autostart_in(_run: &str, _approved: &str, _command: &str, _on: bool) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Pencere önde mi? Odağa bakılmaz: bildirim alanına tıklamak odağı zaten görev çubuğuna verir.
/// Üstünde başka bir uygulamanın sıradan penceresi yoksa öndedir.
#[cfg(windows)]
pub fn in_front(hwnd: *mut std::ffi::c_void) -> bool {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn GetWindow(hwnd: *mut c_void, which: u32) -> *mut c_void;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn IsIconic(hwnd: *mut c_void) -> i32;
        fn GetWindowLongPtrW(hwnd: *mut c_void, index: i32) -> isize;
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut [i32; 4]) -> i32;
    }
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmGetWindowAttribute(hwnd: *mut c_void, attribute: u32, value: *mut u32, size: u32) -> i32;
    }
    const ABOVE: u32 = 3; // GW_HWNDPREV
    const EX_STYLE: i32 = -20;
    const SPECIAL: isize = 0x8 | 0x80 | 0x0800_0000; // TOPMOST | TOOLWINDOW | NOACTIVATE
    const CLOAKED: u32 = 14;
    // SAFETY: yalnızca okuma; o arada kapanan bir pencere için çağrılar 0 döndürür.
    unsafe {
        let shown = |h: *mut c_void| IsWindowVisible(h) != 0 && IsIconic(h) == 0;
        if !shown(hwnd) {
            return false;
        }
        let mut other = GetWindow(hwnd, ABOVE);
        while !other.is_null() {
            let (mut rect, mut cloaked) = ([0; 4], 0);
            GetWindowRect(other, &mut rect);
            DwmGetWindowAttribute(other, CLOAKED, &mut cloaked, 4);
            if shown(other) && cloaked == 0 && rect[2] > rect[0] && rect[3] > rect[1] && GetWindowLongPtrW(other, EX_STYLE) & SPECIAL == 0 {
                return false;
            }
            other = GetWindow(other, ABOVE);
        }
    }
    true
}

/// Sayfa açılamadığında Windows'un kendi penceresiyle sorar; "Evet" ise doğru.
#[cfg(windows)]
pub fn ask(title: &str, text: &str) -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut std::ffi::c_void, text: *const u16, title: *const u16, kind: u32) -> i32;
    }
    const KIND: u32 = 0x4 | 0x30 | 0x1_0000; // YESNO | ICONWARNING | SETFOREGROUND
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    // SAFETY: iki metin de çağrı boyunca yaşar ve sıfırla biter.
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide(title).as_ptr(), KIND) == 6 }
}

/// Pencereyi öteki uygulamaların üstüne çıkarır. Windows odağı vermese bile pencere görünür.
#[cfg(windows)]
pub fn raise(hwnd: *mut std::ffi::c_void) {
    #[link(name = "user32")]
    extern "system" {
        fn SetWindowPos(hwnd: *mut std::ffi::c_void, after: isize, x: i32, y: i32, width: i32, height: i32, flags: u32) -> i32;
    }
    const KEEP: u32 = 0x1 | 0x2 | 0x10; // NOSIZE | NOMOVE | NOACTIVATE
    // Yalnızca "en üste" demek arka plandaki bir uygulamada işe yaramayabilir: önce her zaman üstte, sonra sıradan yap.
    for after in [-1, -2] {
        // SAFETY: geçersiz bir pencere yalnızca hata döndürür.
        unsafe { SetWindowPos(hwnd, after, 0, 0, 0, 0, KEEP) };
    }
}

/// Pencereyi "açık ama görünmez" yapar. Gizli pencerede WebView2 hiç çizim yapmaz;
/// perdelenmiş pencerede sayfa hazırlanır, perde kalkınca dolu görünür.
#[cfg(windows)]
pub fn cloak(hwnd: *mut std::ffi::c_void, on: bool) {
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(hwnd: *mut std::ffi::c_void, attribute: u32, value: *const i32, size: u32) -> i32;
    }
    const DWMWA_CLOAK: u32 = 13;
    let value = i32::from(on);
    // SAFETY: değer çağrı boyunca yaşar; geçersiz bir pencere yalnızca hata kodu döndürür.
    unsafe { DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, &value, 4) };
}

/// Pencerenin büyük ve küçük simgesini exe'nin içindeki simgeden verir. Tauri yalnızca küçüğü ayarlar;
/// büyüğü boş kalınca Windows simgeyi kendi önbelleğinden seçer.
#[cfg(windows)]
pub fn set_icons(hwnd: *mut std::ffi::c_void) {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn GetDpiForWindow(hwnd: *mut c_void) -> u32;
        fn GetSystemMetricsForDpi(index: i32, dpi: u32) -> i32;
        fn LoadImageW(module: *mut c_void, name: usize, kind: u32, width: i32, height: i32, flags: u32) -> *mut c_void;
        fn SendMessageW(hwnd: *mut c_void, message: u32, wparam: usize, lparam: isize) -> isize;
        fn SetClassLongPtrW(hwnd: *mut c_void, index: i32, value: isize) -> usize;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    }
    const APP_ICON: usize = 32512; // tauri-build'in verdiği kaynak numarası
    const IMAGE_ICON: u32 = 1;
    const WM_SETICON: u32 = 0x80;
    // (WM_SETICON türü, sınıf alanı, ölçü): SM_CXICON = 11, SM_CXSMICON = 49
    for (kind, class, metric) in [(1, -14, 11), (0, -34, 49)] {
        // SAFETY: pencere bu sürece ait; simgeler süreç kapanana dek yaşar.
        unsafe {
            let size = GetSystemMetricsForDpi(metric, GetDpiForWindow(hwnd));
            let icon = LoadImageW(GetModuleHandleW(std::ptr::null()), APP_ICON, IMAGE_ICON, size, size, 0);
            if !icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, kind, icon as isize);
                SetClassLongPtrW(hwnd, class, icon as isize);
            }
        }
    }
}

#[cfg(windows)]
#[repr(C)]
struct WindowPlacement {
    length: u32,
    flags: u32,
    show: u32,
    min: [i32; 2],
    max: [i32; 2],
    /// Sol, üst, sağ, alt.
    normal: [i32; 4],
}

/// Pencerenin şimdiki yeri. Simge durumundaki ya da büyütülmüş pencerede normal boyuttaki yeri verir.
#[cfg(windows)]
pub fn window_place(hwnd: *mut std::ffi::c_void) -> Option<Place> {
    #[link(name = "user32")]
    extern "system" {
        fn GetWindowPlacement(hwnd: *mut std::ffi::c_void, placement: *mut WindowPlacement) -> i32;
    }
    let mut p = WindowPlacement { length: size_of::<WindowPlacement>() as u32, flags: 0, show: 0, min: [0; 2], max: [0; 2], normal: [0; 4] };
    // SAFETY: `p` geçerli ve uzunluğu yazılı.
    if unsafe { GetWindowPlacement(hwnd, &mut p) } == 0 {
        return None;
    }
    // 3 = SW_SHOWMAXIMIZED; simge durumunda (2) bayrak 2 = WPF_RESTORETOMAXIMIZED.
    let maximized = p.show == 3 || (p.show == 2 && p.flags & 2 != 0);
    let [left, top, right, bottom] = p.normal;
    Some(Place { x: left, y: top, width: right - left, height: bottom - top, maximized })
}

/// Pencereyi normal boyutta verilen yere koyar; öne getirmez. Gizli pencere görünür olur.
#[cfg(windows)]
pub fn place_window(hwnd: *mut std::ffi::c_void, place: Place) {
    #[link(name = "user32")]
    extern "system" {
        fn SetWindowPlacement(hwnd: *mut std::ffi::c_void, placement: *const WindowPlacement) -> i32;
    }
    let p = WindowPlacement {
        length: size_of::<WindowPlacement>() as u32,
        flags: 0,
        show: 4, // SW_SHOWNOACTIVATE
        min: [-1; 2],
        max: [-1; 2],
        normal: [place.x, place.y, place.x + place.width, place.y + place.height],
    };
    // Ölçeği farklı bir ekrana geçerken pencere kendini yeniden boyutlandırır; ikinci çağrı ölçüyü düzeltir.
    for _ in 0..2 {
        // SAFETY: `p` geçerli ve uzunluğu yazılı.
        unsafe { SetWindowPlacement(hwnd, &p) };
    }
}

fn kill_tree(pid: u32) {
    #[cfg(windows)]
    let _ = hidden("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).status();
    #[cfg(not(windows))]
    let _ = Command::new("kill").arg(pid.to_string()).status();
}

const ERROR_MARK: &str = "STIPPLA-ERROR:";

/// PowerShell betiğini gizli çalıştırır ve çıktı satırlarını `on_line` ile iletir.
/// Değerler tırnak sorunları olmasın diye betiğe ortam değişkeniyle verilir.
/// Başarısız olursa betiğin hata mesajını döndürür.
pub fn powershell(script: &str, env: &[(&str, String)], control: &Control, mut on_line: impl FnMut(&str)) -> Result<(), Stop> {
    let script = format!(
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
         try {{ {script} }} catch {{ Write-Output \"{ERROR_MARK}$($_.Exception.Message)\"; exit 1 }}"
    );
    let mut child = hidden("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
        .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Stop::Failed(say!("e_powershell", error = e.to_string())))?;

    let (tx, rx) = std::sync::mpsc::channel();
    let stdout = child.stdout.take().expect("stdout is piped");
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        while matches!(reader.read_until(b'\n', &mut line), Ok(n) if n > 0) {
            let _ = tx.send(String::from_utf8_lossy(&line).trim().to_string());
            line.clear();
        }
    });
    // curl ilerlemesini hata kanalına yazar; kanal dolup süreci bekletmesin diye boşalt.
    let mut stderr = child.stderr.take().expect("stderr is piped");
    std::thread::spawn(move || std::io::copy(&mut stderr, &mut std::io::sink()));

    let mut error = None;
    let mut handle = |line: String| match line.strip_prefix(ERROR_MARK) {
        Some(e) => error = Some(e.trim().to_string()),
        None if !line.is_empty() => on_line(&line),
        None => {}
    };
    let status = loop {
        if let Err(stop) = control.check() {
            kill_tree(child.id());
            let _ = child.wait();
            return Err(stop);
        }
        match rx.recv_timeout(Duration::from_millis(150)) {
            Ok(line) => handle(line),
            Err(_) => {
                if let Some(status) = child.try_wait()? {
                    break status;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    while let Ok(line) = rx.recv_timeout(Duration::from_millis(200)) {
        handle(line);
    }
    match (error, status.success()) {
        (None, true) => Ok(()),
        (Some(e), _) => Err(Stop::Failed(e)),
        (None, false) => Err(Stop::Failed(say!("e_process_code", code = status.code().unwrap_or(-1)))),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use winreg::{enums::*, RegKey, RegValue};

    #[test]
    fn autostart_is_written_read_and_removed() {
        // Gerçek Run anahtarına dokunmaz.
        let base = format!(r"Software\StipplaStudioTest{}", std::process::id());
        let (run, approved) = (format!(r"{base}\Run"), format!(r"{base}\Approved"));
        let command = r#""D:\Stippla Studio\Launcher\app\Stippla Studio.exe" --hidden"#;
        let user = RegKey::predef(HKEY_CURRENT_USER);
        assert!(!autostart_in(&run, &approved, command));
        set_autostart_in(&run, &approved, command, false).unwrap();
        set_autostart_in(&run, &approved, command, true).unwrap();
        assert!(autostart_in(&run, &approved, command));
        assert!(!autostart_in(&run, &approved, "\"C:\\other.exe\" --hidden"));
        // Görev Yöneticisi'nden kapatılmış
        let refused = RegValue { bytes: vec![3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8].into(), vtype: REG_BINARY };
        user.create_subkey(&approved).unwrap().0.set_raw_value(RUN_NAME, &refused).unwrap();
        assert!(!autostart_in(&run, &approved, command));
        set_autostart_in(&run, &approved, command, true).unwrap();
        assert!(autostart_in(&run, &approved, command));
        set_autostart_in(&run, &approved, command, false).unwrap();
        assert!(!autostart_in(&run, &approved, command));
        assert!(user.open_subkey(&run).unwrap().get_raw_value(RUN_NAME).is_err());
        user.delete_subkey_all(&base).unwrap();
    }
}
