//! Kök klasörün bulunması ve ilk açılıştaki seçimler. Tauri'den bağımsızdır.

use crate::catalog::{Catalog, Install};
use crate::i18n::say;
use crate::online::{Miss, Online};
use crate::packages::{self, Index};
use crate::{system, PRODUCT};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

const ROOT_NAME: &str = "Stippla Studio";

/// Kayıt defterinde bu kullanıcıya ait anahtar; kurulum dosyası ve uygulamalar da burayı kullanır.
fn key() -> String {
    format!(r"Software\{PRODUCT}")
}

fn saved(name: &str) -> Option<PathBuf> {
    system::read_value(&key(), name).map(PathBuf::from)
}

pub fn save_root(root: &Path) -> Result<(), String> {
    system::write_value(&key(), "Root", &root.to_string_lossy())
}

pub fn save_packages(dir: &Path) -> Result<(), String> {
    system::write_value(&key(), "Packages", &dir.to_string_lossy())
}

/// Kurulum dosyasının yanındaki ya da kişinin seçtiği paket klasörü.
pub fn saved_packages() -> Option<PathBuf> {
    saved("Packages")
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum By {
    Env,
    Registry,
    Exe,
}

/// Uygulama `<kök>/Launcher/app` içinden mi çalışıyor?
fn root_of_exe(exe: &Path) -> Option<PathBuf> {
    let app = exe.parent()?;
    let launcher = app.parent()?;
    let named = |p: &Path, name: &str| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name));
    (named(app, "app") && named(launcher, "Launcher")).then(|| launcher.parent().map(Path::to_path_buf))?
}

/// Sıra: STIPPLA_ROOT, kayıt defteri, exe'nin klasörü. Hiçbiri yoksa kişiye sorulur.
/// Kayıtlı klasör yerinde değilse (sürücü çıkarılmış, silinmiş) yok sayılır.
fn pick(env: Option<PathBuf>, saved: Option<PathBuf>, exe: Option<&Path>) -> Option<(PathBuf, By)> {
    env.filter(|p| !p.as_os_str().is_empty())
        .map(|p| (p, By::Env))
        .or_else(|| saved.filter(|p| p.is_absolute() && p.is_dir()).map(|p| (p, By::Registry)))
        .or_else(|| exe.and_then(root_of_exe).map(|p| (p, By::Exe)))
}

pub fn find_root() -> Option<(PathBuf, By)> {
    let found = pick(std::env::var_os("STIPPLA_ROOT").map(PathBuf::from), saved("Root"), std::env::current_exe().ok().as_deref());
    // Uygulamalar da kökü kayıt defterinden bulabilsin.
    if let Some((root, By::Exe)) = &found {
        if let Err(e) = save_root(root) {
            eprintln!("cannot save the root folder: {e}");
        }
    }
    found
}

/// Bu kökte ilk açılış mı? Ayar dosyası ilk ekran bitince yazılır.
pub fn is_new(root: &Path) -> bool {
    !root.join("Launcher/data/settings.json").is_file()
}

#[derive(Debug, Clone)]
pub struct Drive {
    pub mount: PathBuf,
    pub free: u64,
    /// Sabit ve NTFS: programlar buraya kurulabilir.
    pub usable: bool,
}

fn same_drive(a: &Path, b: &Path) -> bool {
    let letter = |p: &Path| p.to_string_lossy().chars().next().map(|c| c.to_ascii_lowercase());
    letter(a) == letter(b)
}

/// En çok boş yeri olan sürücü Windows'unki değilse orası, yoksa kullanıcı klasörü. Paketlerin durduğu
/// sürücü önerilmez: takılıp çıkarılan bir disk olabilir.
fn suggest(drives: &[Drive], local: &Path, packages: Option<&Path>) -> PathBuf {
    let best = drives
        .iter()
        .filter(|d| d.usable && !packages.is_some_and(|p| same_drive(p, &d.mount) && !same_drive(p, local)))
        .max_by_key(|d| d.free)
        .filter(|d| !same_drive(&d.mount, local));
    best.map_or(local, |d| &d.mount).join(ROOT_NAME)
}

/// Seçilen klasör dolu ve bizim değilse içine kendi klasörümüz açılır.
fn tidy(chosen: &Path) -> PathBuf {
    let ours = chosen.file_name().is_some_and(|n| n.eq_ignore_ascii_case(ROOT_NAME)) || chosen.join("Launcher/data").is_dir();
    let empty = chosen.parent().is_some() && fs::read_dir(chosen).is_ok_and(|mut d| d.next().is_none());
    if ours || empty { chosen.to_path_buf() } else { chosen.join(ROOT_NAME) }
}

/// Klasörü oluşturur ve yazılabildiğini dener.
fn prepare(root: &Path) -> Result<(), String> {
    let probe = root.join(".stippla-test");
    let tried = fs::create_dir_all(root).and_then(|()| fs::write(&probe, "x")).and_then(|()| fs::remove_file(&probe));
    tried.map_err(|e| say!("e_root", path = root, error = e.to_string()))
}

/// İlk ekrandaki seçimler. Kişi "Kur" diyene dek diske ve kayıt defterine bir şey yazılmaz.
pub struct First {
    folder: PathBuf,
    packages: Option<PathBuf>,
    /// GitHub'da bulunanlar; diske ilk ekran bitince yazılır.
    online: Online,
    looking: bool,
}

/// Uygulamaların derlendiği klasör: kaynak oradaki dosyalardır, internete bakılmaz.
fn has_builds(root: &Path) -> bool {
    root.join("Launcher/builds").is_dir() || Catalog::load(root).0.apps.iter().any(|a| matches!(&a.install, Some(Install::Nsis { builds, .. }) if root.join(builds).is_dir()))
}

impl First {
    pub fn new(known: Option<PathBuf>) -> Self {
        let packages = saved_packages().filter(|p| packages::folder_of(p).is_some());
        let local = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
        Self { folder: known.unwrap_or_else(|| suggest(&system::drives(), &local, packages.as_deref())), packages, online: Online::default(), looking: false }
    }

    /// İnternete bakılacaksa eldeki bilgiyi verir; sonuç `found_online` ile döner. Ağ beklenirken kilit tutulmaz.
    pub fn look_online(&mut self, now: u64, again: bool) -> Option<Online> {
        if self.looking || has_builds(&self.folder) || !(again || self.online.is_due(now, true)) {
            return None;
        }
        self.looking = true;
        Some(self.online.clone())
    }

    pub fn found_online(&mut self, online: Online) {
        (self.online, self.looking) = (online, false);
    }

    pub fn online(&self) -> Online {
        self.online.clone()
    }

    pub fn choose_folder(&mut self, dir: &Path) -> Result<(), String> {
        if !dir.is_absolute() {
            return Err(say!("e_root_path"));
        }
        self.folder = tidy(dir);
        Ok(())
    }

    pub fn choose_packages(&mut self, dir: &Path) -> Result<(), String> {
        self.packages = Some(read_packages(dir)?);
        Ok(())
    }

    pub fn json(&self) -> Value {
        let index = self.packages.as_deref().map(Index::read);
        let error = index.as_ref().and_then(|i| i.as_ref().err().cloned());
        let index = index.and_then(Result::ok);
        let listed = index.is_some();
        let index = index.unwrap_or_default();
        let builds = has_builds(&self.folder);
        let apps = Catalog::load(&self.folder).0.apps.into_iter().filter_map(|app| {
            let (installed, package, script) = match app.install.as_ref()? {
                Install::Nsis { product, pattern, .. } => (system::installed(product).is_some(), index.find(&app.id, pattern), false),
                Install::Script { exe, package, .. } => (self.folder.join(exe).is_file(), index.find(&app.id, package), true),
            };
            let package = package.or_else(|| self.online.find(&app.id).filter(|_| !builds).cloned());
            let miss = self.online.miss(&app.id).filter(|_| !builds);
            // Paket klasörü okunduysa yalnız paketi olanlar görünür.
            if app.soon || (package.is_none() && (listed || (script && !installed && miss.is_none()))) {
                return None;
            }
            let online = match miss {
                _ if package.is_some() || installed || builds => None,
                _ if self.looking => Some("looking"),
                Some(Miss::Missing) => Some("missing"),
                Some(Miss::Offline) => Some("offline"),
                Some(Miss::Refused(_)) => Some("refused"),
                None => Some("unchecked"),
            };
            Some(json!({
                "id": app.id, "name": app.name, "tile": app.tile, "tagline": app.tagline, "note": app.note, "installed": installed, "online": online,
                "size": package.as_ref().map(|p| p.size), "version": package.as_ref().map(|p| &p.version),
            }))
        });
        json!({
            "folder": self.folder,
            "free": system::disk_space(&self.folder).map(|d| d.0),
            "packages": self.packages,
            "packages_error": error,
            "apps": apps.collect::<Vec<_>>(),
        })
    }

    /// Kökü hazırlar ve seçimleri kaydeder.
    pub fn finish(&self) -> Result<PathBuf, String> {
        prepare(&self.folder)?;
        save_root(&self.folder)?;
        if let Some(dir) = &self.packages {
            save_packages(dir)?;
        }
        Ok(self.folder.clone())
    }
}

/// Kişinin seçtiği klasördeki okunabilir dizinin klasörü.
pub fn read_packages(dir: &Path) -> Result<PathBuf, String> {
    let dir = packages::folder_of(dir).ok_or_else(|| say!("e_no_index", path = dir))?;
    Index::read(&dir)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_order() {
        let dir = crate::test_dir("root-order");
        let (env, reg) = (dir.join("env"), dir.join("reg"));
        fs::create_dir_all(&reg).unwrap();
        let exe = Path::new(r"D:\Stippla Studio\Launcher\app\Stippla Studio.exe");
        let own = PathBuf::from(r"D:\Stippla Studio");
        assert_eq!(pick(Some(env.clone()), Some(reg.clone()), Some(exe)), Some((env, By::Env)));
        assert_eq!(pick(Some("".into()), Some(reg.clone()), Some(exe)), Some((reg, By::Registry)));
        assert_eq!(pick(None, None, Some(exe)), Some((own.clone(), By::Exe)));
        // Kayıtlı klasör yok ya da göreli: sıradakine geçilir.
        assert_eq!(pick(None, Some(dir.join("gone")), Some(exe)), Some((own.clone(), By::Exe)));
        assert_eq!(pick(None, Some("relative".into()), Some(exe)), Some((own, By::Exe)));
        // Kurulan kopya kök klasörün dışındadır: sorulur.
        for exe in [r"C:\Users\x\AppData\Local\Programs\Stippla Studio\Stippla Studio.exe", r"D:\Stippla Studio\Launcher\cache\x\Stippla Studio.exe"] {
            assert_eq!(pick(None, None, Some(Path::new(exe))), None);
        }
        assert_eq!(pick(None, None, None), None);
    }

    #[test]
    fn suggests_the_roomiest_other_drive() {
        let local = Path::new(r"C:\Users\x\AppData\Local");
        let drive = |letter: char, free, usable| Drive { mount: format!("{letter}:\\").into(), free, usable };
        let at = |drives: &[Drive], packages: Option<&str>| suggest(drives, local, packages.map(Path::new));
        let home = local.join(ROOT_NAME);
        assert_eq!(at(&[drive('C', 9, true)], None), home);
        assert_eq!(at(&[drive('C', 5, true), drive('D', 9, true), drive('E', 7, true)], None), Path::new(r"D:\Stippla Studio"));
        assert_eq!(at(&[drive('C', 9, true), drive('D', 5, true)], None), home);
        // USB bellek ya da paketlerin durduğu disk önerilmez.
        assert_eq!(at(&[drive('C', 5, true), drive('E', 9, false)], None), home);
        assert_eq!(at(&[drive('C', 5, true), drive('E', 9, true)], Some(r"E:\Releases\packages")), home);
        assert_eq!(at(&[drive('C', 5, true), drive('D', 9, true)], Some(r"C:\Users\x\packages")), Path::new(r"D:\Stippla Studio"));
        assert_eq!(at(&[], None), home);
    }

    #[test]
    fn a_full_folder_gets_our_own_inside() {
        let dir = crate::test_dir("root-tidy");
        assert_eq!(tidy(&dir), dir);
        fs::write(dir.join("x"), "").unwrap();
        assert_eq!(tidy(&dir), dir.join(ROOT_NAME));
        assert_eq!(tidy(&dir.join(ROOT_NAME)), dir.join(ROOT_NAME));
        fs::create_dir_all(dir.join("Launcher/data")).unwrap();
        assert_eq!(tidy(&dir), dir);
        assert_eq!(tidy(Path::new(r"D:\")), Path::new(r"D:\Stippla Studio"));
    }

    #[test]
    fn a_root_is_new_until_settings_exist() {
        let dir = crate::test_dir("root-new");
        assert!(is_new(&dir));
        fs::create_dir_all(dir.join("Launcher/data")).unwrap();
        fs::write(dir.join("Launcher/data/settings.json"), "{}").unwrap();
        assert!(!is_new(&dir));
        prepare(&dir.join("a/b")).unwrap();
        assert!(dir.join("a/b").is_dir() && fs::read_dir(dir.join("a/b")).unwrap().next().is_none());
        assert!(prepare(&dir.join("Launcher/data/settings.json")).unwrap_err().contains("e_root"));
    }

    fn first(dir: &Path, packages: Value) -> First {
        let pack = dir.join("packages");
        fs::create_dir_all(&pack).unwrap();
        fs::write(pack.join(packages::INDEX), json!({ "schema": 1, "packages": packages }).to_string()).unwrap();
        // Bu bilgisayarda kurulu gerçek uygulamalar sonucu değiştirmesin.
        let nsis = |id: &str| json!({ "id": id, "name": id, "install": { "type": "nsis", "builds": format!("{id}-builds"), "pattern": format!("^{id}_(\\d+(?:\\.\\d+)+)_x64-setup\\.exe$"), "product": format!("Stippla Unit {id}"), "target": format!("Apps/{id}") } });
        fs::create_dir_all(dir.join("Test")).unwrap();
        let apps = ["folio", "trace", "vertex", "spread", "matter"].map(nsis);
        fs::write(dir.join("Test/stippla-app.json"), json!({ "apps": apps }).to_string()).unwrap();
        let mut first = First { folder: dir.to_path_buf(), packages: None, online: Online::default(), looking: false };
        first.choose_packages(dir).unwrap();
        first
    }

    #[test]
    fn first_screen_lists_what_the_packages_hold() {
        let dir = crate::test_dir("first");
        let entry = |id: &str, file: &str| json!({ "id": id, "version": "1.0", "file": file, "size": 5, "sha256": "0".repeat(64) });
        let info = first(&dir, json!([entry("trace", "trace_1.0_x64-setup.exe")])).json();
        let apps = info["apps"].as_array().unwrap();
        let ids: Vec<_> = apps.iter().map(|a| a["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["trace"]);
        assert_eq!(apps[0]["size"], 5);
        assert!(apps.iter().all(|a| a["installed"] == false));
        let info = first(&dir, json!([entry("retouch", "StipplaRetouch-1.0-offline.zip")])).json();
        let apps = info["apps"].as_array().unwrap();
        assert!(apps.len() == 1 && apps[0]["id"] == "retouch");
    }

    #[test]
    fn first_screen_offers_the_releases() {
        use crate::online::{tests::{info, Fake}, Net};
        let dir = crate::test_dir("first-online");
        let mut first = First { folder: dir.clone(), packages: None, online: Online::default(), looking: false };
        let row = |f: &First, id: &str| f.json()["apps"].as_array().unwrap().iter().find(|a| a["id"] == id).cloned();
        let before = first.look_online(1_000_000, false).unwrap();
        // Bakarken ikinci kez başlamaz.
        assert!(first.look_online(1_000_000, true).is_none());
        let fake = Fake::new();
        fake.release("trace", &info(b"the setup"));
        let net = Net::new(crate::download::agent());
        *net.via.lock().unwrap() = Some(fake.address.clone());
        first.found_online(before.refresh(&net, 1_000_000));
        let trace = row(&first, "trace").unwrap();
        assert_eq!((&trace["size"], &trace["version"], &trace["online"]), (&json!(9), &json!("1.2+3"), &Value::Null));
        assert_eq!(row(&first, "retouch").unwrap()["online"], "missing");
        assert!(first.look_online(1_000_001, false).is_none() && first.look_online(1_000_001, true).is_some());
        first.found_online(Online::default());
        // Diske hiçbir şey yazılmadı; derleme klasörü olan yerde bakılmaz.
        assert!(fs::read_dir(&dir).unwrap().next().is_none());
        fs::create_dir_all(dir.join("Launcher/builds")).unwrap();
        assert!(first.look_online(1_000_000, true).is_none());
    }

    #[test]
    fn first_screen_refuses_a_folder_without_packages() {
        let dir = crate::test_dir("first-none");
        let mut first = First { folder: dir.clone(), packages: None, online: Online::default(), looking: false };
        assert!(first.choose_packages(&dir).unwrap_err().contains("e_no_index"));
        assert_eq!(first.json()["packages"], Value::Null);
        assert_eq!(first.choose_folder(Path::new("x")).unwrap_err(), say!("e_root_path"));
    }
}
