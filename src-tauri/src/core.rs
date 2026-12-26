//! Uygulamanın durumu, güncelleme denetimi ve iş kuyruğu. Tauri'den bağımsızdır.

use crate::catalog::{Credit, Addon, AddonFile, App, Catalog, ComponentSpec, Install, Text};
use crate::download::{self, Control, Stop};
use crate::i18n::{say, LANGUAGES};
use crate::online::{Miss, Net, Online};
use crate::packages::{self, Index, Package, Source};
use crate::shelf::Shelf;
use crate::{engine, online, system, version, PRODUCT, VERSION};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const COMFY_URL: &str = "127.0.0.1:8188";
/// Katalogda yer almayan, uygulamanın kendisi.
pub const SELF_ID: &str = "studio";
/// İndirme bittikten sonra diskte kalması gereken boş alan.
const DISK_RESERVE: u64 = 2 << 30;
const HISTORY: usize = 40;
const THEMES: [&str; 3] = ["system", "light", "dark"];
/// Yavaş ölçümlerin (süreçler, disk, ComfyUI) arka planda yenilenme aralığı.
const PROBE_EVERY: Duration = Duration::from_secs(4);

/// Pencerenin ekrandaki yeri, piksel olarak. Büyütülmüş pencerede küçültülmüş hâlinin yeridir.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    #[serde(default)]
    pub maximized: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub models_dir: String,
    pub comfy_dir: String,
    pub check_on_start: bool,
    /// Pencere kapanınca bildirim alanında kal. 0.1.6'daki `close_to_tray` okunmaz: varsayılanı farklıydı.
    pub keep_running: bool,
    /// `THEMES` değerlerinden biri.
    pub theme: String,
    /// `LANGUAGES` değerlerinden biri. Windows'un diline bakılmaz.
    pub language: String,
    pub window: Option<Place>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            models_dir: String::new(),
            comfy_dir: String::new(),
            check_on_start: true,
            keep_running: true,
            theme: "system".into(),
            language: "en".into(),
            window: None,
        }
    }
}

/// Diskte saklanan kayıtlar (ayarlar dışında).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Store {
    /// İlk açılış notu olan ve en az bir kez açılmış uygulamalar.
    #[serde(default)]
    launched: BTreeSet<String>,
    /// Uygulama kimliği -> bu uygulamayla kurulan tam sürüm ("2026.51.7+2").
    installed: BTreeMap<String, String>,
    /// Bu uygulamanın indirdiği dosyalar; yalnızca bunlar silinebilir.
    downloaded: BTreeSet<PathBuf>,
    /// Bileşen kimliği -> internetteki en yeni sürüm.
    latest: BTreeMap<String, String>,
    last_check: u64,
    jobs: Vec<Job>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Queued,
    Running,
    Paused,
    Done,
    Failed,
    Cancelled,
}

impl Status {
    fn active(self) -> bool {
        matches!(self, Status::Queued | Status::Running)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Install,
    Update,
    Repair,
    Remove,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: u64,
    /// Uygulama ya da eklenti kimliği.
    pub target: String,
    pub title: Text,
    pub action: Action,
    pub status: Status,
    /// `say!` mesajı ya da düz yazı; `error` da öyle.
    pub step: String,
    pub done: u64,
    pub total: u64,
    pub speed: u64,
    pub error: String,
    /// İndirme ise duraklatılabilir.
    pub download: bool,
    pub can_cancel: bool,
    pub time: u64,
}

type Emit = Box<dyn Fn(&str, Value) + Send + Sync>;
type Processes = Vec<(String, Option<PathBuf>)>;

/// Arayüz beklemesin diye arka planda toplanan ölçümler. İlk ölçümden önce boştur.
/// Yalnızca gösterim içindir: kurma ve kaldırma öncesi denetimler canlı sürece bakar.
#[derive(Default)]
struct Probe {
    processes: Processes,
    disk: Option<(u64, u64)>,
    models_disk: Option<(u64, u64)>,
    /// `None`: henüz bakılmadı.
    comfy: Option<bool>,
    /// Dıştaki `None`: henüz bakılmadı.
    card: Option<Option<system::Card>>,
}

pub struct Core {
    pub root: PathBuf,
    home: PathBuf,
    emit: Emit,
    agent: ureq::Agent,
    pub shelf: Shelf,
    settings: Mutex<Settings>,
    store: Mutex<Store>,
    controls: Mutex<HashMap<u64, Arc<Control>>>,
    /// Bu açılışta verilen son iş numarası.
    last_job: AtomicU64,
    probe: Mutex<Probe>,
    /// Pencere gizli: düzenli ölçüm yapılmaz.
    idle: AtomicBool,
    /// Paket klasörü: `builds` klasörleri olmayan bilgisayarlarda kurulumların kaynağı.
    packages: Mutex<Option<PathBuf>>,
    /// GitHub'daki son yayınlar; klasörde olmayan paketler için.
    online: Mutex<Online>,
    net: Net,
    /// Aynı anda tek bakış.
    looking: Mutex<()>,
    /// Yeni sürümü kurulum dosyası koyacak: yeniden başlatma da onun işi.
    handed_over: AtomicBool,
    #[cfg(test)]
    fake_format: Mutex<Option<String>>,
    /// Testte Windows'un kurulum kayıtları yerine geçer.
    #[cfg(test)]
    pub(crate) fake_installed: Mutex<Option<BTreeMap<String, system::Installed>>>,
    /// Sıradaki ölçümü beklemeden başlatır.
    probe_now: mpsc::Sender<()>,
    /// Uygulama kurulumları ile büyük indirmeler birbirini bekletmesin diye iki kuyruk.
    setup_queue: mpsc::Sender<u64>,
    download_queue: mpsc::Sender<u64>,
}

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn read_json<T: Default + for<'a> Deserialize<'a>>(path: &Path) -> T {
    let Ok(text) = fs::read_to_string(path) else { return T::default() };
    serde_json::from_str(&text).unwrap_or_else(|_| {
        // Bozuk dosyayı kaybetme: yanına kopyala ve varsayılanla devam et.
        let _ = fs::copy(path, path.with_extension("bozuk.json"));
        T::default()
    })
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text).and_then(|_| fs::rename(&tmp, path)).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_trimmed(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let text = text.trim_start_matches('\u{feff}').trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn default_comfy() -> Option<PathBuf> {
    engine::default_dir(Path::new(&std::env::var_os("USERPROFILE")?))
}

/// Klasördeki, desene uyan en yeni kurulum dosyası: (sürüm, yol).
fn newest_build(dir: &Path, pattern: &str) -> Option<(String, PathBuf)> {
    let re = regex::Regex::new(pattern).ok()?;
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let v = version::of_file(&re, &name)?;
            Some((v, e.path()))
        })
        .max_by(|a, b| version::compare(&a.0, &b.0))
}

/// Kurulacak dosya.
enum Setup {
    /// `builds` klasöründe, olduğu yerden çalışır.
    Build(String, PathBuf),
    /// Paket dizininde: önce doğrulanıp kopyalanır.
    Package(Package),
}

impl Setup {
    fn version(&self) -> &str {
        match self {
            Setup::Build(v, _) => v,
            Setup::Package(p) => &p.version,
        }
    }
}

struct AppState {
    installed: Option<String>,
    latest: Option<String>,
    exe: Option<PathBuf>,
    /// Paketin boyutu; paketten kurulmuyorsa yok.
    size: Option<u64>,
    /// Kurulum kaynağı bu bilgisayarda var mı?
    source: bool,
    update: bool,
    /// (bileşen, kurulu, en yeni)
    components: Vec<(ComponentSpec, Option<String>, Option<String>)>,
}

#[derive(PartialEq)]
enum FileState {
    Missing,
    Present,
    /// Aynı adda ama farklı boyutta bir dosya.
    Different,
}

impl Core {
    pub fn new(root: PathBuf, emit: Emit) -> Result<Arc<Self>, String> {
        let home = root.join("Launcher");
        for d in ["data", "cache/tmp"] {
            fs::create_dir_all(home.join(d)).map_err(|e| format!("cannot create {}: {e}", home.join(d).display()))?;
        }
        let mut settings: Settings = read_json(&home.join("data/settings.json"));
        if settings.comfy_dir.is_empty() {
            settings.comfy_dir = default_comfy().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default();
        }
        if settings.models_dir.is_empty() {
            settings.models_dir = engine::base_paths(Path::new(&settings.comfy_dir))
                .into_iter()
                .find(|p| Path::new(p).is_dir())
                .unwrap_or_else(|| root.join("Models").to_string_lossy().into_owned());
        }
        if !THEMES.contains(&settings.theme.as_str()) {
            settings.theme = Settings::default().theme;
        }
        if !LANGUAGES.contains(&settings.language.as_str()) {
            settings.language = Settings::default().language;
        }
        let mut store: Store = read_json(&home.join("data/state.json"));
        for job in store.jobs.iter_mut().filter(|j| j.status.active()) {
            job.speed = 0;
            if job.download {
                job.status = Status::Paused;
            } else {
                job.status = Status::Failed;
                job.error = say!("e_interrupted");
            }
        }
        if let Some(expected) = store.installed.remove(SELF_ID).filter(|v| version::is_newer(v, VERSION)) {
            if let Some(job) = store.jobs.iter_mut().filter(|j| j.target == SELF_ID).max_by_key(|j| j.id) {
                (job.status, job.error) = (Status::Failed, say!("e_self_update", version = expected));
            }
        }
        let online = Online::load(read_json(&home.join("data/online.json")));
        let (setup_queue, setup_rx) = mpsc::channel();
        let (download_queue, download_rx) = mpsc::channel();
        let (probe_now, probe_rx) = mpsc::channel();
        let agent = download::agent();
        let shelf = Shelf::new(&root, agent.clone());
        let core = Arc::new(Self {
            root,
            home,
            emit,
            agent,
            shelf,
            settings: Mutex::new(settings),
            store: Mutex::new(store),
            controls: Mutex::default(),
            last_job: AtomicU64::new(0),
            probe: Mutex::default(),
            idle: AtomicBool::new(false),
            packages: Mutex::default(),
            online: Mutex::new(online),
            net: Net::new(download::agent()),
            looking: Mutex::default(),
            handed_over: AtomicBool::new(false),
            #[cfg(test)]
            fake_format: Mutex::default(),
            #[cfg(test)]
            fake_installed: Mutex::default(),
            probe_now,
            setup_queue,
            download_queue,
        });
        for rx in [setup_rx, download_rx] {
            let core = core.clone();
            std::thread::spawn(move || rx.into_iter().for_each(|id| core.run_job(id)));
        }
        let weak = Arc::downgrade(&core);
        std::thread::spawn(move || probe_loop(weak, probe_rx));
        // Bu dosyalar yazılamazsa uygulama yine de açılmalı.
        if let Err(e) = core.share_choices(&core.settings(), false) {
            eprintln!("{e}");
        }
        Ok(core)
    }

    /// Folio ve Retouch'ın da okuduğu ortak tema ve dil seçimi. `replace` yoksa yalnızca eksik dosyaları yazar.
    fn share_choices(&self, settings: &Settings, replace: bool) -> Result<(), String> {
        for (name, value) in [("theme.json", json!({ "mode": settings.theme })), ("language.json", json!({ "language": settings.language }))] {
            let path = self.root.join(name);
            if replace || !path.is_file() {
                write_json(&path, &value)?;
            }
        }
        Ok(())
    }

    fn refresh_probe(&self) {
        let probe = Probe {
            processes: system::processes(),
            disk: system::disk_space(&self.root),
            models_disk: system::disk_space(Path::new(&self.settings().models_dir)),
            comfy: Some(comfy_running()),
            card: Some(system::nvidia_card()),
        };
        *lock(&self.probe) = probe;
    }

    /// Pencere gizliyken ölçümleri durdurur, görünürken hemen tazeleyip sürdürür.
    pub fn set_idle(&self, idle: bool) {
        if self.idle.swap(idle, Ordering::SeqCst) && !idle {
            let _ = self.probe_now.send(());
        }
    }

    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    pub fn save_window(&self, place: Place) {
        let mut settings = lock(&self.settings);
        if settings.window != Some(place) {
            settings.window = Some(place);
            if let Err(e) = write_json(&self.home.join("data/settings.json"), &*settings) {
                eprintln!("cannot save the window place: {e}");
            }
        }
    }

    pub fn save_settings(&self, mut new: Settings) -> Result<(), String> {
        if !Path::new(&new.models_dir).is_absolute() {
            return Err(say!("e_models_path"));
        }
        if !THEMES.contains(&new.theme.as_str()) {
            return Err(say!("e_theme"));
        }
        if !LANGUAGES.contains(&new.language.as_str()) {
            return Err(say!("e_language"));
        }
        if !new.comfy_dir.is_empty() && new.comfy_dir != self.settings().comfy_dir {
            let dir = engine::find_in(Path::new(&new.comfy_dir)).ok_or_else(|| say!("e_comfy_path"))?;
            new.comfy_dir = dir.to_string_lossy().into_owned();
        }
        {
            let mut settings = lock(&self.settings);
            // Arayüzdeki kopya eski olabilir; pencerenin yerini yalnızca `save_window` değiştirir.
            new.window = settings.window;
            write_json(&self.home.join("data/settings.json"), &new)?;
            *settings = new.clone();
        }
        let written = self.share_choices(&new, true);
        self.changed();
        let _ = self.probe_now.send(());
        written
    }

    fn save_store(&self, store: &Store) {
        if let Err(e) = write_json(&self.home.join("data/state.json"), store) {
            eprintln!("cannot save state: {e}");
        }
    }

    fn changed(&self) {
        (self.emit)("changed", Value::Null);
    }

    fn catalog(&self) -> Catalog {
        Catalog::load(&self.root).0
    }

    // ---- Paketler --------------------------------------------------------

    pub fn use_packages(&self, dir: PathBuf) {
        *lock(&self.packages) = Some(dir);
        self.changed();
    }

    /// Uygulamaların derlendiği bilgisayar mı? Orada kaynak `builds` klasörleridir, paketlere bakılmaz.
    fn has_builds(&self) -> bool {
        self.home.join("builds").is_dir()
            || self.catalog().apps.iter().any(|a| matches!(&a.install, Some(Install::Nsis { builds, .. }) if self.root.join(builds).is_dir()))
    }

    fn index(&self) -> Result<Index, String> {
        match lock(&self.packages).clone() {
            Some(dir) if !self.has_builds() => Index::read(&dir),
            _ => Ok(Index::default()),
        }
    }

    fn package(&self, id: &str, pattern: &str) -> Option<Package> {
        let local = self.index().ok().and_then(|i| i.find(id, pattern));
        // Deneme adıyla kurulan kopya gerçek yayınla güncellenmez.
        let online = lock(&self.online).find(id).cloned().filter(|_| id != SELF_ID || PRODUCT == "Stippla Studio" || cfg!(feature = "fake-github"));
        let online = online.filter(|_| !self.has_builds());
        // Paket klasöründen kurulan bilgisayar da sonraki sürümleri internetten alır.
        match (local, online) {
            (Some(l), Some(o)) if version::is_newer(&o.version, &l.version) => Some(o),
            (l, o) => l.or(o),
        }
    }

    /// Paketi olmayan uygulama için internetteki durum. Uygulamaların derlendiği bilgisayarda oraya hiç bakılmaz.
    fn online_state(&self, id: &str) -> Option<(&'static str, String)> {
        if self.has_builds() {
            return None;
        }
        let online = lock(&self.online);
        Some(match online.miss(id) {
            Some(Miss::Missing) => ("missing", String::new()),
            Some(Miss::Offline) => ("offline", String::new()),
            Some(Miss::Refused(e)) => ("refused", e.clone()),
            None => ("unchecked", String::new()),
        })
    }

    fn no_package(&self, app: &App) -> Stop {
        let miss = lock(&self.online).miss(&app.id).map(Miss::message);
        Stop::Failed(miss.unwrap_or_else(|| say!("e_no_package", name = app.name)))
    }

    /// İlk ekranda bulunanlar yeniden sorulmasın.
    pub fn use_online(&self, online: Online) {
        let _ = write_json(&self.home.join("data/online.json"), &online);
        *lock(&self.online) = online;
        self.changed();
    }

    /// GitHub'daki yayınlara bakar.
    fn look_online(&self) {
        let before = lock(&self.online).clone();
        self.use_online(before.refresh(&self.net, now()));
    }

    fn is_due(&self) -> bool {
        // `builds` klasörleri her an okunur; orada yalnız bileşenler için bakılır.
        let due = if self.has_builds() { now().saturating_sub(lock(&self.store).last_check) >= online::DAY } else { lock(&self.online).is_due(now(), !self.idle.load(Ordering::SeqCst)) };
        self.settings().check_on_start && due
    }

    /// Kendiliğinden denetim: günde en çok bir kez, bağlantı yoksa biraz sonra yeniden. Pencere gizliyken de çalışır.
    pub fn check_if_due(&self) {
        if self.is_due() {
            let turn = lock(&self.looking);
            // Beklerken başkası bakmış olabilir.
            if self.is_due() {
                // Eksik kalan yayınlar sorulurken bileşenlere günde birden çok bakılmaz.
                if self.has_builds() || now().saturating_sub(lock(&self.store).last_check) >= online::DAY {
                    self.look_for_updates(turn);
                } else {
                    self.look_online();
                }
            }
        }
    }

    fn setup_of(&self, id: &str, builds: &str, pattern: &str) -> Option<Setup> {
        newest_build(&self.root.join(builds), pattern).map(|(v, p)| Setup::Build(v, p)).or_else(|| self.package(id, pattern).map(Setup::Package))
    }

    /// Paketi doğrulayıp `cache/packages` içine koyar.
    fn collect(&self, id: u64, package: &Package, control: &Control) -> Result<PathBuf, Stop> {
        let dir = self.home.join("cache/packages");
        let online = matches!(package.source, Source::Online(_));
        // Yayınlardaki dosya adı sürümden sürüme aynıdır: yarım kalan eski sürüm yenisiyle karışmasın.
        let name = if online { format!("{}-{}", &package.sha256[..12], package.name) } else { package.name.clone() };
        let dest = dir.join(&name);
        if online {
            for old in fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()) {
                let file = old.file_name().unwrap_or_default().to_string_lossy();
                if file.contains(&package.name) && !file.starts_with(&name) {
                    let _ = fs::remove_file(&old);
                }
            }
        }
        // Kopya ve açılmış program için.
        let need = package.size.saturating_mul(4);
        if let Some((free, _)) = system::disk_space(&dest).filter(|d| d.0 < need) {
            return Err(Stop::Failed(say!("e_disk_full", need = need, free = free)));
        }
        self.update_job(id, |j| {
            j.step = if online { say!("step_downloading") } else { say!("step_checking") };
            j.total = package.size;
        });
        let mut last = Instant::now();
        let result = packages::collect(&self.net, package, &dest, control, |n| {
            if last.elapsed() > Duration::from_millis(250) {
                last = Instant::now();
                self.update_job(id, |j| j.done = n);
            }
        });
        if online && matches!(result, Err(Stop::Failed(_))) {
            // Yayın değişmiş olabilir: bilgi günü beklemeden yenilensin.
            lock(&self.online).checked = 0;
        }
        result?;
        self.update_job(id, |j| (j.done, j.total) = (0, 0));
        Ok(dest)
    }

    // ---- Durum -----------------------------------------------------------

    pub(crate) fn installed(&self, product: &str) -> Option<system::Installed> {
        #[cfg(test)]
        if let Some(list) = lock(&self.fake_installed).as_ref() {
            return list.get(product).cloned();
        }
        system::installed(product)
    }

    fn app_state(&self, app: &App) -> AppState {
        let store = lock(&self.store);
        match &app.install {
            None => AppState { installed: None, latest: None, exe: None, size: None, source: false, update: false, components: vec![] },
            Some(Install::Nsis { builds, pattern, product, .. }) => {
                let found = self.installed(product);
                let installed = found.as_ref().map(|i| match store.installed.get(&app.id) {
                    // Windows yalnızca ana sürümü bilir; derleme numarası bizim kaydımızdan gelir.
                    Some(full) if full.split('+').next() == Some(i.version.as_str()) => full.clone(),
                    _ => i.version.clone(),
                });
                let setup = self.setup_of(&app.id, builds, pattern);
                let size = match &setup {
                    Some(Setup::Package(p)) => Some(p.size),
                    _ => None,
                };
                let latest = setup.map(|s| s.version().to_string());
                let update = matches!((&installed, &latest), (Some(i), Some(l)) if version::is_newer(l, i));
                AppState { source: latest.is_some(), size, exe: found.map(|i| i.exe), installed, latest, update, components: vec![] }
            }
            Some(Install::Script { script, exe, other_exes, version_file, components, package, workdir, .. }) => {
                let exe = std::iter::once(exe).chain(other_exes).map(|e| self.root.join(e)).find(|p| p.is_file());
                let version = fs::read_to_string(self.root.join(version_file)).ok().and_then(|t| {
                    regex::Regex::new(r#"(?m)^__version__\s*=\s*["']([^"']+)"#).ok()?.captures(&t).map(|c| c[1].to_string())
                });
                let components: Vec<_> = components
                    .iter()
                    .map(|c| (c.clone(), read_trimmed(&self.root.join(&c.stamp)), store.latest.get(&c.id).cloned()))
                    .collect();
                let package = self.package(&app.id, package).filter(|_| !self.from_source(workdir));
                let newer = matches!((&package, &version), (Some(p), Some(v)) if version::is_newer(&p.version, v));
                let update = exe.is_some()
                    && (newer || components.iter().any(|(_, have, new)| matches!((have, new), (Some(h), Some(n)) if version::is_newer(n, h))));
                AppState {
                    installed: exe.is_some().then(|| version.clone().unwrap_or_default()),
                    latest: package.as_ref().filter(|_| newer || version.is_none()).map(|p| p.version.clone()).or(version),
                    size: package.as_ref().map(|p| p.size),
                    source: package.is_some() || self.root.join(script).is_file(),
                    exe,
                    update,
                    components,
                }
            }
        }
    }

    /// Betikle kurulan uygulamada tüm program dosyaları sayılır, ama yalnızca uygulamanın kendi klasöründekiler:
    /// kullanıcının kendi kurduğu aynı motor Retouch sanılmamalı.
    fn app_running(&self, app: &App, state: &AppState, processes: &Processes) -> bool {
        let Some(Install::Script { exe, other_exes, workdir, .. }) = &app.install else {
            return state.exe.as_ref().is_some_and(|e| is_running(processes, e));
        };
        let home = self.root.join(workdir);
        processes.iter().any(|(name, path)| {
            std::iter::once(exe).chain(other_exes).any(|e| e.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case(name)))
                && path.as_ref().is_some_and(|p| is_under(p, &home))
        })
    }

    fn addon_dirs(&self, addon: &Addon) -> Vec<PathBuf> {
        match addon.location.as_str() {
            "folio-tessdata" => {
                std::env::var_os("LOCALAPPDATA").map(|d| Path::new(&d).join("OpenPDFStudio").join("tessdata")).into_iter().collect()
            }
            _ => {
                let s = self.settings();
                let mut dirs = vec![PathBuf::from(&s.models_dir)];
                if !s.comfy_dir.is_empty() {
                    dirs.push(Path::new(&s.comfy_dir).join("models"));
                }
                dirs
            }
        }
    }

    /// Dosyanın durumu ve (varsa bulunduğu, yoksa indirileceği) yer.
    fn locate(dirs: &[PathBuf], file: &AddonFile) -> Option<(FileState, PathBuf)> {
        let mut different = None;
        for dir in dirs {
            let path = dir.join(&file.dir).join(&file.name);
            match fs::metadata(&path) {
                Ok(m) if m.len() == file.size => return Some((FileState::Present, path)),
                Ok(_) => different = different.or(Some(path)),
                Err(_) => {}
            }
        }
        match different {
            Some(p) => Some((FileState::Different, p)),
            None => dirs.first().map(|d| (FileState::Missing, d.join(&file.dir).join(&file.name))),
        }
    }

    fn app_json(&self, app: &App, processes: &Processes) -> Value {
        let s = self.app_state(app);
        let status = if app.soon || app.install.is_none() {
            "soon"
        } else if s.exe.is_some() {
            "installed"
        } else if s.source {
            "missing"
        } else {
            "unavailable"
        };
        let source = matches!(&app.install, Some(Install::Script { workdir, .. }) if self.from_source(workdir));
        let online = (status == "unavailable").then(|| self.online_state(&app.id)).flatten();
        let first = s.exe.is_some() && !source && !lock(&self.store).launched.contains(&app.id);
        json!({
            "online": online.as_ref().map(|o| o.0), "online_error": online.as_ref().map(|o| &o.1),
            "from_source": source, "note": app.note, "first_start": first.then_some(&app.first_start),
            "id": app.id, "name": app.name, "tile": app.tile, "tagline": app.tagline,
            "description": app.description, "license": app.license, "credits": app.credits, "website": app.website, "remove_text": app.remove_text,
            "status": status, "size": s.size, "version": s.installed, "latest": s.latest, "update": s.update,
            "running": self.app_running(app, &s, processes),
            "folder": s.exe.as_ref().and_then(|e| e.parent()),
            "components": s.components.iter().map(|(c, have, new)| json!({
                "name": c.name, "update_text": c.update_text, "version": have, "latest": new,
                "update": matches!((have, new), (Some(h), Some(n)) if version::is_newer(n, h)),
            })).collect::<Vec<_>>(),
        })
    }

    fn addon_json(&self, addon: &Addon) -> Value {
        let dirs = self.addon_dirs(addon);
        let downloaded = lock(&self.store).downloaded.clone();
        let mut present = 0;
        let mut have = 0;
        let mut ours = false;
        let mut conflict = Value::Null;
        for file in &addon.files {
            match Self::locate(&dirs, file) {
                Some((FileState::Present, p)) => {
                    present += 1;
                    have += file.size;
                    ours |= downloaded.contains(&p);
                }
                Some((FileState::Different, p)) => conflict = json!(p),
                _ => {}
            }
        }
        let size: u64 = addon.files.iter().map(|f| f.size).sum();
        json!({
            "id": addon.id, "app": addon.app, "kind": addon.kind, "name": addon.name, "description": addon.description,
            "license": addon.license, "website": addon.website, "size": size, "have": have,
            "status": if present == addon.files.len() { "installed" } else if present > 0 { "partial" } else { "missing" },
            "removable": ours, "conflict": conflict,
        })
    }

    /// Arayüzün ihtiyacı olan her şey. Yavaş ölçümleri beklemez, `Probe` değerlerini kullanır.
    pub fn snapshot(&self) -> Value {
        let (catalog, mut warnings) = Catalog::load(&self.root);
        let settings = self.settings();
        let comfy_dir = self.comfy_dir();
        let engine = engine::choose(&self.root, comfy_dir.clone());
        let models_linked = settings.comfy_dir.is_empty() || matches!(engine, Some(engine::Engine::Own(_))) || {
            let inside = Path::new(&settings.comfy_dir).join("models").to_string_lossy().into_owned();
            let mut known = engine::base_paths(Path::new(&settings.comfy_dir));
            known.push(inside);
            known.iter().any(|p| system::same_path(p, &settings.models_dir))
        };
        let disk = |space: Option<(u64, u64)>| space.map(|(free, total)| json!({ "free": free, "total": total }));
        let (apps, root_disk, models_disk, comfy, card) = {
            let probe = lock(&self.probe);
            // Betikle kurulan bir uygulamanın ne kendisi ne paketi varsa burada hiç kurulamaz; yayınına bakılmadıysa gösterilmez.
            let shown = |a: &&App, v: &Value| v["status"] != "unavailable" || !matches!(a.install, Some(Install::Script { .. })) || !(v["online"].is_null() || v["online"] == "unchecked");
            let apps: Vec<_> = catalog.apps.iter().map(|a| (a, self.app_json(a, &probe.processes))).filter(|(a, v)| shown(a, v)).map(|x| x.1).collect();
            (apps, disk(probe.disk), disk(probe.models_disk), probe.comfy, probe.card)
        };
        let machine = engine::Machine { running: comfy == Some(true), engine: engine.as_ref(), comfy: comfy_dir.as_deref(), models: &settings.models_dir, card };
        let addons: Vec<_> = catalog.addons.iter().map(|a| {
            // Create, uygulaması burada kurulamayan modelleri de kullanır; Eklentiler sayfası onları göstermez.
            let usable = |id: &&String| apps.iter().any(|x| x["id"] == id.as_str() && (x["status"] != "unavailable" || x["online"].is_null()));
            let users: Vec<_> = std::iter::once(&a.app).chain(&a.also).filter(usable).collect();
            let mut v = self.addon_json(a);
            v["listed"] = json!(!users.is_empty());
            v["apps"] = json!(users);
            v["note"] = json!(machine.pack_note(a));
            v
        }).collect();
        let limits = machine.limits();
        let own = self.own_update();
        let index = self.index();
        let packages = json!({
            "used": !self.has_builds(),
            "dir": *lock(&self.packages),
            "error": index.as_ref().err(),
        });
        warnings.extend(index.map(|i| i.warnings).unwrap_or_default());
        let store = lock(&self.store);
        json!({
            "version": VERSION,
            "credits": Self::own_credits(),
            "own_update": own.map(|o| o.version().to_string()),
            "packages": packages,
            "root": self.root,
            "disk": root_disk,
            "models_disk": models_disk,
            "settings": settings,
            "start_with_windows": system::autostart(),
            "apps": apps,
            "addons": addons,
            "engine": { "running": comfy, "startable": engine.is_some(), "models_linked": models_linked, "dir": comfy_dir, "limits": limits },
            "jobs": store.jobs.iter().filter(|j| !catalog.ignored.contains(&j.target)).map(|j| {
                // Geçmişte adın eski ya da kısa hâli yazılı olabilir.
                let app = catalog.apps.iter().find(|a| a.id == j.target);
                Job { title: app.map_or_else(|| j.title.clone(), |a| a.name.clone()), ..j.clone() }
            }).collect::<Vec<_>>(),
            // İlk ekran da yayınlara bakar.
            "last_check": store.last_check.max(lock(&self.online).looked()),
            "warnings": warnings.iter().map(|(name, error)| json!({ "name": name, "error": error })).collect::<Vec<_>>(),
        })
    }

    /// Bildirim alanı için: kurulu uygulamalar (kimlik, ad) ve bekleyen güncelleme sayısı.
    pub fn tray_info(&self) -> (Vec<(String, String)>, usize) {
        let language = self.settings().language;
        let mut updates = usize::from(self.own_update().is_some());
        let mut apps = Vec::new();
        for app in self.catalog().apps {
            let state = self.app_state(&app);
            updates += usize::from(state.update);
            if state.exe.is_some() && !app.soon {
                apps.push((app.id, app.name.pick(&language)));
            }
        }
        (apps, updates)
    }

    // ---- Güncelleme denetimi ---------------------------------------------

    fn latest_of(&self, c: &ComponentSpec, installed: &str) -> Result<String, String> {
        if c.source == "kde-krita" {
            let page = self.get_text("https://download.kde.org/stable/krita/")?;
            let re = regex::Regex::new(r#"href="(\d+(?:\.\d+)+)/""#).map_err(|e| e.to_string())?;
            // Ana sürüm atlaması eklentileri bozabilir; yalnızca aynı ana sürüm önerilir.
            let mut found: Vec<String> = re
                .captures_iter(&page)
                .map(|m| m[1].to_string())
                .filter(|v| version::major(v) == version::major(installed))
                .collect();
            found.sort_by(|a, b| version::compare(b, a));
            // Klasör, Windows paketi yayınlanmadan önce açılabilir.
            return found
                .into_iter()
                .take(3)
                .find(|v| version::compare(v, installed).is_eq() || self.krita_sha(v).is_ok())
                .ok_or_else(|| say!("e_no_version"));
        }
        let Some(repo) = c.source.strip_prefix("github:") else { return Err(say!("e_source", source = c.source)) };
        let response = self
            .agent
            .get(format!("https://github.com/{repo}/releases/latest"))
            .config()
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .call()
            .map_err(|e| e.to_string())?;
        response
            .headers()
            .get("location")
            .and_then(|l| l.to_str().ok())
            .and_then(|l| l.split("/tag/").nth(1))
            .map(|t| t.trim_start_matches('v').to_string())
            .filter(|t| t.chars().next().is_some_and(|c| c.is_ascii_digit()))
            .ok_or_else(|| say!("e_no_version"))
    }

    fn get_text(&self, url: &str) -> Result<String, String> {
        self.agent.get(url).call().map_err(|e| e.to_string())?.into_body().read_to_string().map_err(|e| e.to_string())
    }

    /// KDE'nin yayınladığı Windows zip özeti.
    fn krita_sha(&self, v: &str) -> Result<String, String> {
        let text = self.get_text(&format!("https://download.kde.org/stable/krita/{v}/krita-x64-{v}.zip.sha256"))?;
        text.split_whitespace()
            .next()
            .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
            .map(str::to_lowercase)
            .ok_or_else(|| say!("e_sha_unreadable"))
    }

    /// İnternetteki bileşen sürümlerine bakar. Ulaşılamayanların listesini döndürür.
    pub fn check_updates(&self) -> Vec<Value> {
        self.look_for_updates(lock(&self.looking))
    }

    fn look_for_updates(&self, _turn: MutexGuard<()>) -> Vec<Value> {
        let mut errors = Vec::new();
        let apps = self.catalog().apps;
        if !self.has_builds() {
            self.look_online();
            let online = lock(&self.online);
            let names = apps.iter().map(|a| (a.id.as_str(), json!(a.name))).chain([(SELF_ID, json!("Stippla Studio"))]);
            let missed: Vec<_> = names.filter_map(|(id, name)| Some((name, online.miss(id)?))).collect();
            if missed.iter().any(|m| *m.1 == Miss::Offline) {
                errors.push(json!({ "name": "GitHub", "error": Miss::Offline.message() }));
            }
            errors.extend(missed.iter().filter(|m| matches!(m.1, Miss::Refused(_))).map(|(name, m)| json!({ "name": name, "error": m.message() })));
        }
        for app in &apps {
            for (c, have, _) in self.app_state(app).components.into_iter().filter(|c| !c.0.source.is_empty()) {
                let Some(have) = have else { continue };
                match self.latest_of(&c, &have) {
                    Ok(v) => {
                        lock(&self.store).latest.insert(c.id, v);
                    }
                    Err(e) => errors.push(json!({ "name": c.name, "error": e })),
                }
            }
        }
        let mut store = lock(&self.store);
        store.last_check = now();
        self.save_store(&store);
        drop(store);
        self.changed();
        errors
    }

    /// Daha yeni Stippla Studio: `Launcher/builds` klasöründeki exe ya da paketlerdeki kurulum dosyası.
    fn own_update(&self) -> Option<Setup> {
        let setup = match newest_build(&self.home.join("builds"), r"^Stippla Studio_(\d+(?:\.\d+)+)\.exe$") {
            Some((v, path)) => Setup::Build(v, path),
            None => Setup::Package(self.package(SELF_ID, &format!(r"^{PRODUCT}_(\d+(?:\.\d+)+)_x64-setup\.exe$"))?),
        };
        version::is_newer(setup.version(), VERSION).then_some(setup)
    }

    /// Bu süreç kapanınca kurulum dosyası yeni sürümü koyup açacak.
    pub fn handed_over(&self) -> bool {
        self.handed_over.load(Ordering::SeqCst)
    }

    // ---- Açma ve motor ---------------------------------------------------

    pub fn launch(&self, id: &str) -> Result<(), String> {
        self.launch_with(id, None)
    }

    /// Uygulamayı açar; dosya verilirse onunla.
    pub fn launch_with(&self, id: &str, file: Option<&Path>) -> Result<(), String> {
        let catalog = self.catalog();
        let app = catalog.apps.iter().find(|a| a.id == id).ok_or_else(|| say!("e_app_missing"))?;
        let exe = self.app_state(app).exe.ok_or_else(|| say!("e_not_installed", name = app.name))?;
        let mut command = std::process::Command::new(&exe);
        match &app.install {
            Some(Install::Script { args, workdir, .. }) => {
                command.args(args).current_dir(self.root.join(workdir));
            }
            _ => {
                command.current_dir(exe.parent().unwrap_or(&self.root));
            }
        }
        command.args(file);
        command.spawn().map_err(|e| say!("e_launch", name = app.name, error = e.to_string()))?;
        let _ = self.probe_now.send(());
        let mut store = lock(&self.store);
        if app.first_start != Text::default() && store.launched.insert(id.into()) {
            self.save_store(&store);
        }
        Ok(())
    }

    pub fn folder_of(&self, id: &str) -> Result<PathBuf, String> {
        match id {
            "root" => return Ok(self.root.clone()),
            "models" => return Ok(self.settings().models_dir.into()),
            _ => {}
        }
        let catalog = self.catalog();
        let app = catalog.apps.iter().find(|a| a.id == id).ok_or_else(|| say!("e_app_missing"))?;
        self.app_state(app).exe.and_then(|e| e.parent().map(Path::to_path_buf)).ok_or_else(|| say!("e_folder"))
    }

    /// Stippla Studio'nun kendisinde kullanılanlar; uygulamalarınki katalogdadır.
    fn own_credits() -> [Credit; 6] {
        [
            ("Unbounded", "OFL-1.1", "https://github.com/googlefonts/unbounded"),
            ("Google Fonts", "OFL-1.1, Apache-2.0, UFL-1.0", "https://fonts.google.com"),
            ("Poly Haven", "CC0-1.0", "https://polyhaven.com"),
            ("Feather", "MIT", "https://github.com/feathericons/feather"),
            ("Lucide", "ISC, MIT", "https://github.com/lucide-icons/lucide"),
            ("Tabler Icons", "MIT", "https://github.com/tabler/tabler-icons"),
        ]
        .map(|(name, license, website)| Credit { name: name.into(), license: license.into(), website: website.into() })
    }

    /// Katalogdaki ya da kendi lisans listemizdeki adreslerden biri mi? Arayüz yalnızca bunları açabilir.
    pub fn is_known_url(&self, url: &str) -> bool {
        let c = self.catalog();
        Self::own_credits().iter().any(|x| x.website == url) || self.shelf.is_known_url(url) || url.starts_with("https://") && c.apps.iter().flat_map(|a| std::iter::once(&a.website).chain(a.credits.iter().map(|x| &x.website))).chain(c.addons.iter().map(|a| &a.website)).any(|u| u == url)
    }

    /// Ayardaki ComfyUI klasörü; ayar boşsa kullanıcı klasöründeki. Orada değilse yok.
    fn comfy_dir(&self) -> Option<PathBuf> {
        let dir = self.settings().comfy_dir;
        if dir.is_empty() { default_comfy() } else { Some(PathBuf::from(dir)).filter(|d| engine::is_comfy(d)) }
    }

    /// Motoru başlatır. Dönen süreç bitmişse motor da kapanmıştır; zaten çalışıyorsa süreç yoktur.
    pub fn start_engine(&self) -> Result<Option<std::process::Child>, String> {
        if comfy_running() {
            return Ok(None);
        }
        let engine = engine::choose(&self.root, self.comfy_dir()).ok_or_else(|| say!("e_engine_command"))?;
        let kinds = self.catalog().addons.iter().filter(|a| a.location == "models").flat_map(|a| a.files.iter().map(|f| f.dir.clone())).collect();
        let mut command = engine.command(&self.home, COMFY_URL, &self.settings().models_dir, &kinds)?;
        command.spawn().map(Some).map_err(|e| say!("e_engine", error = e.to_string()))
    }

    // ---- İşler -----------------------------------------------------------

    pub fn has_active_jobs(&self) -> bool {
        self.shelf.is_busy() || lock(&self.store).jobs.iter().any(|j| j.status.active())
    }

    /// Shelf işinin ilerlemesini arayüze bildirir; saniyede en çok on kez.
    pub fn shelf_progress(&self, key: &str) -> impl Fn(u64, u64) + '_ {
        let (key, last) = (key.to_string(), std::cell::Cell::new(None::<Instant>));
        move |done, total| {
            if done == total || last.get().is_none_or(|t| t.elapsed() > Duration::from_millis(100)) {
                last.set(Some(Instant::now()));
                (self.emit)("shelf", json!({ "key": key, "done": done, "total": total }));
            }
        }
    }

    pub fn start_job(&self, target: &str, action: Action) -> Result<u64, String> {
        let catalog = self.catalog();
        let app = catalog.apps.iter().find(|a| a.id == target);
        let addon = catalog.addons.iter().find(|a| a.id == target);
        let title = match (app, addon) {
            (Some(a), _) => a.name.clone(),
            (_, Some(a)) => a.name.clone(),
            _ if target == SELF_ID => Text::Plain("Stippla Studio".into()),
            _ => return Err(say!("e_target")),
        };
        let mut store = lock(&self.store);
        if store.jobs.iter().any(|j| j.target == target && j.status.active()) {
            return Err(say!("e_busy", name = title));
        }
        let download = addon.is_some() && action != Action::Remove;
        // Aynı hedefin eski, bitmemiş kaydının yerine yenisi geçer.
        store.jobs.retain(|j| j.target != target || j.status == Status::Done);
        // Vazgeçilen işin numarası sırada kalmış olabilir; yeniden kullanılmaz.
        let id = store.jobs.iter().map(|j| j.id).max().unwrap_or(0).max(self.last_job.load(Ordering::SeqCst)) + 1;
        self.last_job.store(id, Ordering::SeqCst);
        store.jobs.insert(
            0,
            Job {
                id,
                target: target.into(),
                title,
                action,
                status: Status::Queued,
                step: say!("step_queued"),
                done: 0,
                total: addon.filter(|_| download).map(|a| a.files.iter().map(|f| f.size).sum()).unwrap_or(0),
                speed: 0,
                error: String::new(),
                download,
                can_cancel: true,
                time: now(),
            },
        );
        store.jobs.truncate(HISTORY);
        self.save_store(&store);
        drop(store);
        self.enqueue(id, download)?;
        Ok(id)
    }

    fn enqueue(&self, id: u64, download: bool) -> Result<(), String> {
        lock(&self.controls).insert(id, Arc::default());
        let queue = if download { &self.download_queue } else { &self.setup_queue };
        queue.send(id).map_err(|_| say!("e_queue"))?;
        self.emit_job(id);
        self.changed();
        Ok(())
    }

    pub fn pause_job(&self, id: u64) -> Result<(), String> {
        let job = self.job(id).ok_or_else(|| say!("e_job_missing"))?;
        if !job.download || !job.status.active() {
            return Err(say!("e_no_pause"));
        }
        if self.leave_queue(id, Status::Paused) {
            self.finish(id, Status::Paused, String::new());
        } else if let Some(c) = lock(&self.controls).get(&id) {
            c.pause();
        }
        Ok(())
    }

    pub fn resume_job(&self, id: u64) -> Result<(), String> {
        let job = self.job(id).ok_or_else(|| say!("e_job_missing"))?;
        if !job.download || !matches!(job.status, Status::Paused | Status::Failed) {
            return Err(say!("e_no_resume"));
        }
        self.update_job(id, |j| {
            j.status = Status::Queued;
            j.step = say!("step_queued");
            j.error.clear();
        });
        self.enqueue(id, true)
    }

    pub fn cancel_job(&self, id: u64) -> Result<(), String> {
        let job = self.job(id).ok_or_else(|| say!("e_job_missing"))?;
        if job.status.active() {
            if !job.can_cancel {
                return Err(say!("e_no_cancel"));
            }
            // Sıradaki iş hiç başlamadan biter. Sıradan alan iş parçacığı da durumu aynı kilitle değiştirir.
            if !self.leave_queue(id, Status::Cancelled) {
                if let Some(c) = lock(&self.controls).get(&id) {
                    c.cancel();
                }
                return Ok(());
            }
        }
        // Sıradaki, duraklatılmış ya da başarısız indirme: yarım dosyaları temizle.
        if job.download && job.status != Status::Done {
            self.discard_parts(&job.target);
        }
        self.finish(id, Status::Cancelled, String::new());
        Ok(())
    }

    pub fn clear_history(&self) {
        let mut store = lock(&self.store);
        store.jobs.retain(|j| j.status.active() || j.status == Status::Paused);
        self.save_store(&store);
        drop(store);
        self.changed();
    }

    fn discard_parts(&self, target: &str) {
        let catalog = self.catalog();
        let Some(addon) = catalog.addons.iter().find(|a| a.id == target) else { return };
        for (state, path) in addon.files.iter().filter_map(|f| Self::locate(&self.addon_dirs(addon), f)) {
            if state == FileState::Missing {
                let _ = fs::remove_file(download::part_path(&path));
            }
        }
    }

    fn job(&self, id: u64) -> Option<Job> {
        lock(&self.store).jobs.iter().find(|j| j.id == id).cloned()
    }

    fn update_job(&self, id: u64, f: impl FnOnce(&mut Job)) {
        if let Some(job) = lock(&self.store).jobs.iter_mut().find(|j| j.id == id) {
            f(job);
        }
        self.emit_job(id);
    }

    /// Hâlâ sıradaysa durumunu değiştirir.
    fn leave_queue(&self, id: u64, status: Status) -> bool {
        let mut store = lock(&self.store);
        let job = store.jobs.iter_mut().find(|j| j.id == id && j.status == Status::Queued);
        job.map(|j| j.status = status).is_some()
    }

    fn emit_job(&self, id: u64) {
        if let Some(job) = self.job(id) {
            (self.emit)("job", json!(job));
        }
    }

    fn finish(&self, id: u64, status: Status, error: String) {
        self.update_job(id, |j| {
            j.status = status;
            j.error = error;
            j.speed = 0;
            j.can_cancel = true;
            j.time = now();
            j.step.clear();
            if status == Status::Done {
                j.done = j.total;
            }
        });
        lock(&self.controls).remove(&id);
        self.save_store(&lock(&self.store));
        self.changed();
    }

    fn run_job(&self, id: u64) {
        let (Some(job), Some(control)) = (self.job(id), lock(&self.controls).get(&id).cloned()) else { return };
        // Sıradayken vazgeçilen iş çoktan bitti.
        if control.check().is_ok() && !self.leave_queue(id, Status::Running) {
            return;
        }
        let result = control.check().and_then(|()| {
            self.update_job(id, |j| j.step = say!("step_preparing"));
            self.perform(&job, &control)
        });
        match result {
            Ok(()) => self.finish(id, Status::Done, String::new()),
            Err(Stop::Paused) => self.finish(id, Status::Paused, String::new()),
            Err(Stop::Cancelled) => {
                if job.download {
                    self.discard_parts(&job.target);
                }
                self.finish(id, Status::Cancelled, String::new());
            }
            Err(Stop::Failed(e)) => self.finish(id, Status::Failed, self.neutral_error(&job.target, e)),
        }
    }

    /// Kurulum betiğinin hatasında temel programın adı ya da yolu geçebilir. Öyleyse ayrıntı dosyaya yazılır, arayüze genel bir metin gider.
    fn neutral_error(&self, target: &str, error: String) -> String {
        let catalog = self.catalog();
        let Some(app) = catalog.apps.iter().find(|a| a.id == target) else { return error };
        let lower = error.to_lowercase();
        if !app.credits.iter().any(|c| lower.contains(&c.name.to_lowercase())) {
            return error;
        }
        let path = self.home.join("data/last-error.txt");
        let _ = fs::write(&path, &error);
        say!("e_details", name = app.name, path = path)
    }

    fn perform(&self, job: &Job, control: &Control) -> Result<(), Stop> {
        if job.target == SELF_ID {
            return self.update_self(job.id, control);
        }
        let catalog = self.catalog();
        if let Some(addon) = catalog.addons.iter().find(|a| a.id == job.target) {
            return match job.action {
                Action::Remove => self.remove_addon(addon, &catalog.addons).map_err(Stop::Failed),
                _ => self.download_addon(job.id, addon, control),
            };
        }
        let app = catalog.apps.iter().find(|a| a.id == job.target).ok_or_else(|| Stop::Failed(say!("e_app_missing")))?;
        let state = self.app_state(app);
        if self.app_running(app, &state, &system::processes()) {
            return Err(Stop::Failed(say!("e_running", name = app.name)));
        }
        match (&app.install, job.action) {
            (None, _) => Err(Stop::Failed(say!("e_not_ready"))),
            (Some(Install::Nsis { .. }), Action::Remove) => self.remove_nsis(job.id, app, control),
            (Some(Install::Nsis { .. }), _) => self.install_nsis(job.id, app, control),
            (Some(Install::Script { .. }), Action::Remove) => self.remove_script(job.id, app, control),
            (Some(Install::Script { .. }), action) => self.install_script(job.id, app, &state, action, control),
        }
    }

    fn install_nsis(&self, id: u64, app: &App, control: &Control) -> Result<(), Stop> {
        let Some(Install::Nsis { builds, pattern, product, target }) = &app.install else { unreachable!() };
        let have = self.app_state(app).installed;
        let (v, setup, copy) = match self.setup_of(&app.id, builds, pattern) {
            // Paket kaynağı geriden gelebilir; kurulu olanın yerine eskisi konmaz.
            Some(Setup::Package(p)) if have.as_ref().is_some_and(|h| version::is_newer(h, &p.version)) => {
                return Err(Stop::Failed(say!("e_older", name = app.name, version = p.version)));
            }
            Some(Setup::Build(v, path)) => (v, path, false),
            Some(Setup::Package(p)) => (p.version.clone(), self.collect(id, &p, control)?, true),
            None if self.has_builds() => return Err(Stop::Failed(say!("e_no_setup", path = self.root.join(builds)))),
            None => return Err(self.no_package(app)),
        };
        // NSIS yolda "/" kabul etmez, sessizce atar; components() hepsini "\" yapar.
        // Kurulu olanı yerinde güncelle; ilk kurulumda Stippla Studio klasörüne kur.
        let dir = self.installed(product).map(|i| i.dir).unwrap_or_else(|| self.root.join(target).components().collect());
        self.update_job(id, |j| {
            j.step = say!("step_installing");
            j.can_cancel = false;
        });
        // NSIS: /D en sonda ve tırnaksız olmalı.
        let run = self.run_installer(&setup, &format!("/S /D={}", dir.display()), control);
        if copy {
            let _ = fs::remove_file(&setup);
        }
        run?;
        let ok = self.installed(product).is_some_and(|i| Some(i.version.as_str()) == v.split('+').next());
        if !ok {
            return Err(Stop::Failed(say!("e_setup_result", name = app.name)));
        }
        let mut store = lock(&self.store);
        store.installed.insert(app.id.clone(), v);
        self.save_store(&store);
        Ok(())
    }

    fn remove_nsis(&self, id: u64, app: &App, control: &Control) -> Result<(), Stop> {
        let Some(Install::Nsis { product, .. }) = &app.install else { unreachable!() };
        let found = self.installed(product).ok_or_else(|| Stop::Failed(say!("e_not_installed", name = app.name)))?;
        self.update_job(id, |j| {
            j.step = say!("step_removing");
            j.can_cancel = false;
        });
        self.run_installer(&found.dir.join("uninstall.exe"), "/S", control)?;
        // NSIS kaldırıcısı kendini kopyalayıp hemen döner; asıl işin bitmesini bekle.
        let start = Instant::now();
        while self.installed(product).is_some_and(|i| i.dir == found.dir) {
            if start.elapsed() > Duration::from_secs(90) {
                return Err(Stop::Failed(say!("e_remove_unfinished")));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let mut store = lock(&self.store);
        store.installed.remove(&app.id);
        self.save_store(&store);
        Ok(())
    }

    /// Yönetici iznini gerekiyorsa kurulum dosyasının kendisi ister; kullanıcıya özel kurulumlar izinsiz çalışır.
    fn run_installer(&self, exe: &Path, args: &str, control: &Control) -> Result<(), Stop> {
        // Yalnız deneme derlemesi: gerçek GitHub'dan ineni çalıştırmadan, çalıştırılacak olanı yazar.
        #[cfg(feature = "fake-github")]
        if let Some(note) = std::env::var_os("STIPPLA_NO_INSTALL") {
            let sum = fs::read(exe).map(|b| format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(b))).unwrap_or_default();
            let _ = fs::write(note, format!("{}\n{args}\n{sum}", exe.display()));
            return Err(Stop::Failed("installer not started".into()));
        }
        system::powershell(
            "try { $p = Start-Process -FilePath $env:ST_EXE -ArgumentList $env:ST_ARGS -Wait -PassThru } \
             catch { \
             if ($_.Exception.Message.Contains((New-Object ComponentModel.Win32Exception 1223).Message)) { throw '{\"t\":\"e_refused\"}' } \
             throw $_.Exception.Message } \
             if ($p.ExitCode -ne 0) { throw ('{\"t\":\"e_setup_code\",\"code\":' + $p.ExitCode + '}') }",
            &[("ST_EXE", exe.display().to_string()), ("ST_ARGS", args.into())],
            control,
            |_| {},
        )
    }

    /// Uygulama bu bilgisayarda kendi kaynak klasöründen mi çalışıyor? Orada paket açılmaz, hiçbir şey silinmez.
    fn from_source(&self, workdir: &str) -> bool {
        let dir = self.root.join(workdir);
        dir.join(".git").exists() || fs::symlink_metadata(&dir).is_ok_and(|m| m.is_symlink()) || self.has_builds()
    }

    /// Betiğin ortak ayarlarını kullandığı program, uygulamanın kendi klasörü dışından da açık olabilir.
    fn refuse_shared_running(&self, app: &App) -> Result<(), Stop> {
        let Some(Install::Script { exe, other_exes, .. }) = &app.install else { return Ok(()) };
        let open = |n: &str| std::iter::once(exe).chain(other_exes).any(|e| e.rsplit('/').next().is_some_and(|x| x.eq_ignore_ascii_case(n)));
        match system::processes().iter().any(|(name, _)| open(name)) {
            true => Err(Stop::Failed(say!("e_shared_open", name = app.name))),
            false => Ok(()),
        }
    }

    fn drive_format(&self) -> Option<String> {
        #[cfg(test)]
        if let Some(format) = lock(&self.fake_format).clone() {
            return Some(format);
        }
        system::drive_format(&self.root)
    }

    fn install_script(&self, id: u64, app: &App, state: &AppState, action: Action, control: &Control) -> Result<(), Stop> {
        let Some(Install::Script { script, steps, workdir, package, space, .. }) = &app.install else { unreachable!() };
        let have = state.installed.as_deref().unwrap_or_default();
        let source = self.from_source(workdir);
        let home = self.root.join(workdir);
        let fresh = !home.exists();
        let package = self.package(&app.id, package).filter(|p| !source && (!self.root.join(script).is_file() || version::is_newer(&p.version, have)));
        if !source {
            self.refuse_shared_running(app)?;
            if self.drive_format().is_some_and(|f| !f.eq_ignore_ascii_case("NTFS")) {
                return Err(Stop::Failed(say!("e_ntfs", name = app.name, path = self.root)));
            }
        }
        if let Some(p) = &package {
            if let Some((free, _)) = system::disk_space(&self.root).filter(|d| d.0 < *space) {
                return Err(Stop::Failed(say!("e_disk_full", need = space, free = free)));
            }
            let zip = self.collect(id, p, control)?;
            self.update_job(id, |j| j.step = say!("step_unpacking"));
            let unpacked = self.unpack(&zip, workdir);
            let _ = fs::remove_file(&zip);
            if let Err(e) = unpacked {
                if fresh {
                    let _ = fs::remove_dir_all(&home);
                }
                return Err(Stop::Failed(e));
            }
        }
        let result = self.run_setup(id, app, state, action, package.is_some(), source, *steps, control);
        // Yarım kalan ilk kurulum iz bırakmasın: ayarlar geri alınabildiyse az önce açılan klasör de gider.
        if result.is_err() && fresh && package.is_some() && self.undo_script(app, &Control::default()).is_ok() {
            let _ = fs::remove_dir_all(&home);
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn run_setup(&self, id: u64, app: &App, state: &AppState, action: Action, unpacked: bool, source: bool, steps: u32, control: &Control) -> Result<(), Stop> {
        let Some(Install::Script { script, .. }) = &app.install else { unreachable!() };
        let mut params = serde_json::Map::new();
        let mut offline = !source;
        // Betiğin varsayılan sürümleri, daha önce güncellenmiş bir bileşeni geri düşürmesin. Yeni açılan paket kendi sürümlerini getirir.
        for (c, have, latest) in state.components.iter().filter(|c| !unpacked && !c.0.param.is_empty()) {
            let newer = latest.as_ref().filter(|n| have.as_ref().is_some_and(|h| version::is_newer(n, h)));
            let newer = newer.filter(|_| action == Action::Update);
            offline &= newer.is_none();
            let Some(v) = newer.or(have.as_ref()) else { continue };
            params.insert(c.param.clone(), json!(v));
            if let (Some(p), "kde-krita") = (&c.sha_param, c.source.as_str()) {
                match self.krita_sha(v) {
                    Ok(sha) => drop(params.insert(p.clone(), json!(sha))),
                    // İnternetsiz onarım: betik kendi bildiği sürümü kendi değeriyle doğrular.
                    Err(_) if !source && newer.is_none() => {}
                    Err(e) => return Err(Stop::Failed(e)),
                }
            }
        }
        if !source {
            if offline {
                params.insert("Offline".into(), json!(true));
            }
            let comfy = self.settings().comfy_dir;
            if !comfy.is_empty() && Path::new(&comfy).join("main.py").is_file() {
                params.insert("ComfyUiDir".into(), json!(comfy));
            }
        }
        let mut env = self.script_env(script);
        env.push(("ST_PARAMS", Value::Object(params).to_string()));
        self.update_job(id, |j| j.total = u64::from(steps));
        system::powershell(
            "$h = @{}; ($env:ST_PARAMS | ConvertFrom-Json).PSObject.Properties | ForEach-Object { $h[$_.Name] = $_.Value }; \
             & $env:ST_SCRIPT @h 6>&1",
            &env,
            control,
            |line| {
                // Betik adımlarını "3) Açıklama" diye yazar; açıklama tek dilde olduğu için yalnızca numara gösterilir.
                let Some(n) = line.split_once(") ").and_then(|(n, _)| n.parse::<u64>().ok()) else { return };
                self.update_job(id, |j| {
                    j.done = n.saturating_sub(1).min(j.total);
                    j.step = say!("step_of", n = n, total = j.total.max(n));
                });
            },
        )?;
        if self.app_state(app).exe.is_none() {
            return Err(Stop::Failed(say!("e_setup_result", name = app.name)));
        }
        Ok(())
    }

    fn script_env(&self, script: &str) -> Vec<(&'static str, String)> {
        let tmp = self.home.join("cache/tmp").display().to_string();
        vec![("ST_SCRIPT", self.root.join(script).display().to_string()), ("TEMP", tmp.clone()), ("TMP", tmp)]
    }

    /// Zip'i köke açar; içinde yalnızca `workdir` klasörü olabilir. Windows'un kendi `tar` programı dışarı yazan kayıtları ayrıca reddeder.
    fn unpack(&self, zip: &Path, workdir: &str) -> Result<(), String> {
        let tar = Path::new(&std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into())).join(r"System32\tar.exe");
        let run = |mode: &str, args: &[&std::ffi::OsStr]| {
            let out = system::hidden(&tar).arg(mode).arg(zip).args(args).output().map_err(|e| say!("e_unpack", error = e.to_string()))?;
            match out.status.success() {
                true => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
                false => Err(say!("e_unpack", error = String::from_utf8_lossy(&out.stderr).trim())),
            }
        };
        let names = run("-tf", &[])?;
        let mut names = names.lines().map(|n| n.trim_end_matches(['\r', '/'])).filter(|n| !n.is_empty()).peekable();
        let inside = |n: &str| crate::catalog::is_inside(n) && !n.contains('\\') && n.split('/').next() == Some(workdir);
        if names.peek().is_none() || !names.all(inside) {
            return Err(say!("e_unpack_outside"));
        }
        run("-xf", &["-C".as_ref(), self.root.as_os_str()]).map(drop)
    }

    /// Betiğin uygulama klasörü dışında değiştirdiklerini geri alır.
    fn undo_script(&self, app: &App, control: &Control) -> Result<(), Stop> {
        let Some(Install::Script { uninstall, .. }) = &app.install else { unreachable!() };
        if uninstall.is_empty() {
            return Ok(());
        }
        let failed = |e: String| Stop::Failed(say!("e_undo", name = app.name, error = self.neutral_error(&app.id, e)));
        if !self.root.join(uninstall).is_file() {
            return Err(failed(say!("e_undo_missing")));
        }
        let done = system::powershell(
            "$global:LASTEXITCODE = 0; & $env:ST_SCRIPT 6>&1; \
             if ($LASTEXITCODE) { throw ('{\"t\":\"e_process_code\",\"code\":' + $LASTEXITCODE + '}') }",
            &self.script_env(uninstall),
            control,
            |_| {},
        );
        done.map_err(|e| match e {
            Stop::Failed(e) => failed(e),
            other => other,
        })
    }

    /// Yalnızca paketten gelen ve kurulumun yazdığı dosyaları siler; kullanıcının klasöre koyduğu başka bir şey kalır.
    fn remove_script(&self, id: u64, app: &App, control: &Control) -> Result<(), Stop> {
        let Some(Install::Script { remove, workdir, .. }) = &app.install else { unreachable!() };
        if self.from_source(workdir) {
            return Err(Stop::Failed(say!("e_from_source", name = app.name)));
        }
        self.refuse_shared_running(app)?;
        self.update_job(id, |j| {
            j.step = say!("step_removing");
            j.can_cancel = false;
        });
        self.undo_script(app, control)?;
        for item in remove {
            let path = self.root.join(item);
            let gone = match fs::symlink_metadata(&path) {
                Ok(m) if m.is_dir() => fs::remove_dir_all(&path),
                Ok(_) => fs::remove_file(&path),
                Err(_) => continue,
            };
            gone.map_err(|e| Stop::Failed(say!("e_delete", path = path, error = e.to_string())))?;
        }
        // Boş değilse kalır.
        let _ = fs::remove_dir(self.root.join(workdir));
        let mut store = lock(&self.store);
        store.launched.remove(&app.id);
        self.save_store(&store);
        Ok(())
    }

    fn download_addon(&self, id: u64, addon: &Addon, control: &Control) -> Result<(), Stop> {
        let dirs = self.addon_dirs(addon);
        let mut todo = Vec::new();
        let mut finished = 0;
        let mut needed = 0;
        for file in &addon.files {
            match Self::locate(&dirs, file) {
                None => return Err(Stop::Failed(say!("e_no_target"))),
                Some((FileState::Present, _)) => finished += file.size,
                Some((FileState::Different, p)) => {
                    return Err(Stop::Failed(say!("e_conflict", path = p)))
                }
                Some((FileState::Missing, p)) => {
                    let part = fs::metadata(download::part_path(&p)).map(|m| m.len()).unwrap_or(0);
                    needed += file.size.saturating_sub(part);
                    todo.push((file, p));
                }
            }
        }
        if let Some((free, _)) = todo.first().and_then(|(_, p)| system::disk_space(p)) {
            if needed + DISK_RESERVE > free {
                return Err(Stop::Failed(say!("e_disk_full", need = needed + DISK_RESERVE, free = free)));
            }
        }
        for (i, (file, path)) in todo.iter().enumerate() {
            let step = format!("{} ({}/{})", file.name, i + 1, todo.len());
            self.update_job(id, |j| j.step = step);
            let mut last = (Instant::now(), None::<u64>);
            download::fetch(&self.agent, &file.url, path, file.size, &file.sha256, control, |n| {
                let elapsed = last.0.elapsed();
                if last.1.is_none() || elapsed >= Duration::from_millis(500) || n == file.size {
                    let speed = match last.1 {
                        Some(b) if elapsed.as_millis() > 100 => Some((n.saturating_sub(b) as f64 / elapsed.as_secs_f64()) as u64),
                        _ => None,
                    };
                    self.update_job(id, |j| {
                        j.done = finished + n;
                        if let Some(s) = speed {
                            // Göstergenin zıplamaması için yumuşat.
                            j.speed = if j.speed == 0 { s } else { (j.speed * 3 + s) / 4 };
                        }
                    });
                    last = (Instant::now(), Some(n));
                }
            })?;
            finished += file.size;
            let mut store = lock(&self.store);
            store.downloaded.insert(path.clone());
            self.save_store(&store);
        }
        Ok(())
    }

    /// Yalnızca bu uygulamanın indirdiği ve başka kurulu bir paketin kullanmadığı dosyaları siler.
    fn remove_addon(&self, addon: &Addon, all: &[Addon]) -> Result<(), String> {
        let present = |a: &Addon| -> Option<Vec<PathBuf>> {
            let dirs = self.addon_dirs(a);
            a.files.iter().map(|f| Self::locate(&dirs, f).filter(|l| l.0 == FileState::Present).map(|l| l.1)).collect()
        };
        let shared: BTreeSet<PathBuf> = all.iter().filter(|a| a.id != addon.id).filter_map(present).flatten().collect();
        let dirs = self.addon_dirs(addon);
        for (state, path) in addon.files.iter().filter_map(|f| Self::locate(&dirs, f)) {
            let ours = lock(&self.store).downloaded.contains(&path);
            if state == FileState::Present && ours && !shared.contains(&path) {
                fs::remove_file(&path).map_err(|e| say!("e_delete", path = path, error = e.to_string()))?;
                lock(&self.store).downloaded.remove(&path);
            }
        }
        Ok(())
    }

    fn update_self(&self, id: u64, control: &Control) -> Result<(), Stop> {
        match self.own_update().ok_or_else(|| Stop::Failed(say!("e_no_own_update")))? {
            Setup::Build(_, exe) => self.replace_self(&exe).map_err(Stop::Failed),
            Setup::Package(p) => {
                let setup = self.collect(id, &p, control)?;
                // Yeni sürüm açılınca siler; hâlâ eskisi açılıyorsa kurulum tamamlanmamıştır.
                lock(&self.store).installed.insert(SELF_ID.into(), p.version);
                system::hand_over(&setup, self.idle.load(Ordering::SeqCst)).map_err(Stop::Failed)?;
                self.handed_over.store(true, Ordering::SeqCst);
                Ok(())
            }
        }
    }

    /// Çalışan exe'nin yerine yenisini koyar. Windows açık bir exe'nin adını değiştirmeye izin verir.
    fn replace_self(&self, new: &Path) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        if exe.parent() != Some(self.home.join("app").as_path()) {
            return Err(say!("e_own_place", path = self.home.join("app")));
        }
        let (old, fresh) = (exe.with_extension("old"), exe.with_extension("new"));
        fs::copy(new, &fresh).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(&old);
        fs::rename(&exe, &old).map_err(|e| e.to_string())?;
        fs::rename(&fresh, &exe).map_err(|e| {
            let _ = fs::rename(&old, &exe);
            e.to_string()
        })
    }
}

/// Ölçümleri `Core` yaşadığı sürece tazeler. İlk ölçüm ve istenen ölçümler arayüze haber verir.
fn probe_loop(core: Weak<Core>, now: mpsc::Receiver<()>) {
    let mut announce = true;
    while let Some(core) = core.upgrade() {
        core.refresh_probe();
        if announce {
            core.changed();
        }
        let idle = core.idle.load(Ordering::SeqCst);
        drop(core);
        let next = if idle { now.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected) } else { now.recv_timeout(PROBE_EVERY) };
        announce = match next {
            Ok(()) => true,
            Err(mpsc::RecvTimeoutError::Timeout) => false,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
    }
}

pub(crate) fn is_running(processes: &Processes, exe: &Path) -> bool {
    let name = exe.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    processes.iter().any(|(n, path)| *n == name && path.as_ref().is_none_or(|p| system::same_path(&p.to_string_lossy(), &exe.to_string_lossy())))
}

fn is_under(path: &Path, dir: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('\\', "/").to_lowercase();
    norm(path).starts_with(&format!("{}/", norm(dir).trim_end_matches('/')))
}

fn comfy_running() -> bool {
    COMFY_URL.parse().is_ok_and(|a| std::net::TcpStream::connect_timeout(&a, Duration::from_millis(250)).is_ok())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::online::tests::{info, Answer, Fake, FILE_URL};

    pub(crate) fn core(name: &str) -> Arc<Core> {
        let root = crate::test_dir(name);
        let core = Core::new(root.clone(), Box::new(|_, _| {})).unwrap();
        let settings = Settings { models_dir: root.join("Models").display().to_string(), ..Settings::default() };
        core.save_settings(settings).unwrap();
        core
    }

    /// Küçük bir model paketi olan uygulama klasörü ekler; adres hiç açılmaz.
    fn small_pack(core: &Core) {
        let dir = core.root.join("Retouch");
        fs::create_dir_all(dir.join("scripts")).unwrap();
        fs::write(dir.join("scripts/setup.ps1"), "").unwrap();
        let file = |n: &str| json!({ "dir": "vae", "name": n, "size": 3, "sha256": "0".repeat(64), "url": "https://127.0.0.1:1/x" });
        let pack = |id: &str, files: Value| json!({ "id": id, "app": "retouch", "kind": "ai", "name": id, "location": "models", "files": files });
        let v = json!({ "addons": [pack("a", json!([file("one"), file("shared")])), pack("b", json!([file("shared")]))] });
        fs::write(dir.join("stippla-app.json"), v.to_string()).unwrap();
        fs::create_dir_all(core.root.join("Models/vae")).unwrap();
    }

    fn addon(core: &Core, id: &str) -> Value {
        core.snapshot()["addons"].as_array().unwrap().iter().find(|a| a["id"] == id).unwrap().clone()
    }

    pub(crate) fn wait(core: &Core, id: u64) -> Job {
        for _ in 0..1500 {
            let job = core.job(id).unwrap();
            if !job.status.active() {
                return job;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("job did not finish");
    }

    #[test]
    fn stays_in_the_background_unless_switched_off() {
        let root = crate::test_dir("keep-running");
        fs::create_dir_all(root.join("Launcher/data")).unwrap();
        // 0.1.6'nın yazdığı dosya
        fs::write(root.join("Launcher/data/settings.json"), r#"{ "close_to_tray": false, "theme": "dark" }"#).unwrap();
        let core = Core::new(root.clone(), Box::new(|_, _| {})).unwrap();
        assert!(core.settings().keep_running);
        assert_eq!(core.settings().theme, "dark");
        let settings = Settings { keep_running: false, models_dir: root.join("Models").display().to_string(), ..core.settings() };
        core.save_settings(settings).unwrap();
        drop(core);
        assert!(!Core::new(root, Box::new(|_, _| {})).unwrap().settings().keep_running);
    }

    #[test]
    fn hidden_window_stops_the_probe() {
        let core = core("idle");
        let mark = || lock(&core.probe).processes = vec![("mark".into(), None)];
        let marked = || lock(&core.probe).processes.iter().any(|p| p.0 == "mark");
        core.set_idle(true);
        // Süren bekleme en çok bir ölçüm daha yapar; meşgul bilgisayarda o ölçüm geç bitebilir.
        // Düzenli ölçüm sürseydi işaret her turda silinirdi.
        let quiet = (0..4).any(|_| {
            mark();
            std::thread::sleep(PROBE_EVERY + Duration::from_secs(2));
            marked()
        });
        assert!(quiet, "probe ran while hidden");
        core.set_idle(false);
        // Meşgul bilgisayarda ölçüm uzun sürebilir.
        let start = Instant::now();
        while marked() && start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!marked(), "probe did not run after showing");
    }

    #[test]
    fn tray_lists_installed_apps_and_updates() {
        let core = core("tray");
        let dir = core.root.join("Demo");
        fs::create_dir_all(&dir).unwrap();
        for f in ["demo.exe", "setup.ps1"] {
            fs::write(dir.join(f), "").unwrap();
        }
        fs::write(dir.join("version.py"), "__version__ = \"1.0\"").unwrap();
        fs::write(dir.join("part.txt"), "1.0").unwrap();
        let install = json!({ "type": "script", "script": "Demo/setup.ps1", "exe": "Demo/demo.exe", "workdir": "Demo", "version_file": "Demo/version.py", "steps": 1, "remove": [],
            "components": [{ "id": "part", "name": "Part", "stamp": "Demo/part.txt", "source": "", "param": "" }] });
        let v = json!({ "apps": [{ "id": "demo", "name": { "en": "Demo", "tr": "Deneme" }, "install": install }] });
        fs::write(dir.join("stippla-app.json"), v.to_string()).unwrap();
        let demo = |core: &Core| core.tray_info().0.into_iter().find(|a| a.0 == "demo").map(|a| a.1);
        assert_eq!(demo(&core).as_deref(), Some("Stippla Demo"));
        let before = core.tray_info().1;
        lock(&core.store).latest.insert("part".into(), "1.1".into());
        assert_eq!(core.tray_info().1, before + 1);
        core.save_settings(Settings { language: "tr".into(), ..core.settings() }).unwrap();
        assert_eq!(demo(&core).as_deref(), Some("Stippla Deneme"));
        fs::remove_file(dir.join("demo.exe")).unwrap();
        assert_eq!(demo(&core), None);
    }

    #[test]
    fn newest_build_uses_build_number() {
        let dir = crate::test_dir("builds");
        for f in ["Stippla Folio_2026.51.7_x64-setup.exe", "Stippla Folio_2026.51.7_x64-setup-2.exe", "Stippla Folio_2026.9.1_x64-setup-9.exe", "x.exe"] {
            fs::write(dir.join(f), "").unwrap();
        }
        let Some(Install::Nsis { pattern, .. }) = Catalog::builtin().apps[0].install.clone() else { panic!() };
        let (v, path) = newest_build(&dir, &pattern).unwrap();
        assert_eq!(v, "2026.51.7+2");
        assert!(path.ends_with("Stippla Folio_2026.51.7_x64-setup-2.exe"));
    }

    #[test]
    fn trace_builds_ignore_the_test_folder() {
        let dir = crate::test_dir("trace-builds");
        fs::create_dir_all(dir.join("test")).unwrap();
        for f in ["Stippla Trace_0.1.0_x64-setup.exe", "test/Stippla Trace_0.2.0_x64-setup.exe", "Stippla Trace_0.3.0_x64-setup.exe.part"] {
            fs::write(dir.join(f), "").unwrap();
        }
        let trace = Catalog::builtin().apps.into_iter().find(|a| a.id == "trace").unwrap();
        let Some(Install::Nsis { pattern, .. }) = trace.install else { panic!() };
        assert_eq!(newest_build(&dir, &pattern).unwrap().0, "0.1.0");
        fs::write(dir.join("Stippla Trace_0.1.0_x64-setup-2.exe"), "").unwrap();
        assert_eq!(newest_build(&dir, &pattern).unwrap().0, "0.1.0+2");
    }

    /// Trace'in kaldırılması yalnızca program klasöründe çalışır, yanındaki veri klasörü olduğu gibi kalır.
    #[test]
    fn a_neighbour_folder_with_the_same_start_is_not_inside() {
        let apps = Path::new(r"D:\Stippla Studio\Apps");
        assert!(is_under(&apps.join("Trace/Stippla Trace.exe"), &apps.join("Trace")));
        assert!(!is_under(&apps.join("Trace-data/window.json"), &apps.join("Trace")));
        assert!(!is_under(&apps.join("Trace-data"), &apps.join("Trace")));
    }

    /// Paket klasörü olan, `builds` klasörü olmayan kök.
    fn with_packages(name: &str, packages: Value) -> Arc<Core> {
        let core = core(name);
        let dir = core.root.join("packages");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(packages::INDEX), json!({ "schema": 1, "packages": packages }).to_string()).unwrap();
        let app = json!({ "apps": [{ "id": "demo", "name": "Demo", "install": { "type": "nsis", "builds": "Demo-builds",
            "pattern": "^Demo_(\\d+(?:\\.\\d+)+)_x64-setup\\.exe$", "product": "Stippla Test Demo", "target": "Apps/Demo" } }] });
        fs::create_dir_all(core.root.join("Demo")).unwrap();
        fs::write(core.root.join("Demo/stippla-app.json"), app.to_string()).unwrap();
        core.use_packages(dir);
        core
    }

    fn entry(id: &str, version: &str, file: &str) -> Value {
        json!({ "id": id, "version": version, "file": file, "size": 5, "sha256": "0".repeat(64) })
    }

    fn shown(core: &Core, id: &str) -> Option<Value> {
        core.snapshot()["apps"].as_array().unwrap().iter().find(|a| a["id"] == id).cloned()
    }

    #[test]
    fn packages_are_offered_and_checked_before_running() {
        let core = with_packages("packages", json!([entry("demo", "1.2", "Demo_1.2_x64-setup.exe"), entry("demo", "9.0", "../Demo_9.0_x64-setup.exe")]));
        let demo = shown(&core, "demo").unwrap();
        assert_eq!((&demo["status"], &demo["latest"], &demo["size"]), (&json!("missing"), &json!("1.2"), &json!(5)));
        assert_eq!(core.snapshot()["warnings"].as_array().unwrap().len(), 1);
        // Boyutu tutan ama özeti tutmayan dosya çalıştırılmaz ve geride kopya kalmaz.
        fs::write(core.root.join("packages/Demo_1.2_x64-setup.exe"), "wrong").unwrap();
        let job = wait(&core, core.start_job("demo", Action::Install).unwrap());
        assert_eq!((job.status, job.error), (Status::Failed, say!("e_package", name = "Demo_1.2_x64-setup.exe")));
        assert!(fs::read_dir(core.home.join("cache/packages")).unwrap().next().is_none());
        // Paketi olmayan uygulama açıkça söylenir.
        fs::write(core.root.join("packages").join(packages::INDEX), r#"{ "schema": 1, "packages": [] }"#).unwrap();
        let job = wait(&core, core.start_job("demo", Action::Install).unwrap());
        assert_eq!(job.error, say!("e_no_package", name = Text::Plain("Stippla Demo".into())));
    }

    #[test]
    fn build_folders_come_before_packages() {
        let core = with_packages("builds-first", json!([entry("demo", "1.2", "Demo_1.2_x64-setup.exe"), entry("studio", "99.0", &format!("{PRODUCT}_99.0_x64-setup.exe"))]));
        assert_eq!(core.snapshot()["own_update"], "99.0");
        assert_eq!(core.snapshot()["packages"]["used"], true);
        fs::create_dir_all(core.root.join("Demo-builds")).unwrap();
        fs::write(core.root.join("Demo-builds/Demo_1.0_x64-setup.exe"), "").unwrap();
        assert_eq!(shown(&core, "demo").unwrap()["latest"], "1.0");
        assert_eq!(core.snapshot()["own_update"], Value::Null);
        assert_eq!(core.snapshot()["packages"]["used"], false);
    }

    /// `builds` klasörü olmayan, internetteki yayınlara yerel sunucudan bakan kök. Bu bilgisayarda kurulu olanlar görünmez.
    fn with_online(name: &str) -> (Arc<Core>, Fake) {
        let (core, fake) = (core(name), Fake::new());
        *core.net.via.lock().unwrap() = Some(fake.address.clone());
        *lock(&core.fake_installed) = Some(BTreeMap::new());
        (core, fake)
    }

    /// Sıradaki iş ve bağlantısı donmuş iş vazgeçilince hemen biter.
    #[test]
    fn cancelling_does_not_wait() {
        let (core, fake) = with_online("cancel-now");
        let (trace, vertex) = (vec![7; 400_000], b"x".to_vec());
        fake.release("trace", &release_of("trace", "Stippla Trace", "Stippla-Trace-setup.exe", "1.2", 0, &trace).1);
        fake.release("vertex", &release_of("vertex", "Stippla Vertex", "Stippla-Vertex-setup.exe", "1.0", 0, &vertex).1);
        core.check_updates();
        let url = |id: &str| match lock(&core.online).find(id).unwrap().source.clone() {
            packages::Source::Online(url) => url,
            _ => unreachable!(),
        };
        fake.put(&url("trace"), online::tests::Answer::Stall(trace, 150_000));
        let running = core.start_job("trace", Action::Install).unwrap();
        while core.job(running).unwrap().total == 0 {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(500));
        let queued = core.start_job("vertex", Action::Install).unwrap();
        let status = |id| core.job(id).unwrap().status;
        assert_eq!((status(running), status(queued)), (Status::Running, Status::Queued));
        core.cancel_job(queued).unwrap();
        assert_eq!((status(running), status(queued)), (Status::Running, Status::Cancelled));
        // Aynı uygulama yeniden istenince yeni bir iştir; sırada kalan eski kayıt onu etkilemez.
        let again = core.start_job("vertex", Action::Install).unwrap();
        assert!(again > queued);
        assert_eq!(status(again), Status::Queued);
        let begin = Instant::now();
        core.cancel_job(running).unwrap();
        assert_eq!(wait(&core, running).status, Status::Cancelled);
        assert!(begin.elapsed() < Duration::from_secs(1), "{:?}", begin.elapsed());
        let left: Vec<_> = fs::read_dir(core.home.join("cache/packages")).into_iter().flatten().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().contains("Trace")).collect();
        assert!(left.is_empty(), "{left:?}");
        // Dosyası yayında olmadığı için başarısız olur, vazgeçilmiş sayılmaz.
        assert_eq!(wait(&core, again).status, Status::Failed);
    }

    /// Sıradaki eklenti hemen duraklar, yarım dosyası kalır; sürdürülünce sırası gelince iner.
    #[test]
    fn pausing_in_the_queue_does_not_wait() {
        let core = core("pause-queued");
        small_pack(&core);
        // Bağlantıyı kabul eder ama hiç yanıt vermez: ilk iş donar.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let file = core.root.join("Retouch/stippla-app.json");
        let text = fs::read_to_string(&file).unwrap().replace("127.0.0.1:1/", &format!("{}/", silent.local_addr().unwrap()));
        fs::write(&file, text).unwrap();
        let part = core.root.join("Models/vae/shared.part");
        fs::write(&part, "xy").unwrap();
        let status = |id| core.job(id).unwrap().status;
        let until = |id, s| {
            let begin = Instant::now();
            while status(id) != s {
                assert!(begin.elapsed() < Duration::from_secs(5), "{:?}", status(id));
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let first = core.start_job("a", Action::Install).unwrap();
        until(first, Status::Running);
        let second = core.start_job("b", Action::Install).unwrap();
        // İki kez: sırada kalan eski kayıtlar işi yeniden başlatmaz.
        for _ in 0..2 {
            assert_eq!(status(second), Status::Queued);
            core.pause_job(second).unwrap();
            assert_eq!((status(first), status(second), part.exists()), (Status::Running, Status::Paused, true));
            core.resume_job(second).unwrap();
        }
        core.pause_job(second).unwrap();
        core.pause_job(first).unwrap();
        until(first, Status::Paused);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!((status(second), part.exists()), (Status::Paused, true));
        core.resume_job(second).unwrap();
        until(second, Status::Running);
        core.cancel_job(second).unwrap();
        until(second, Status::Cancelled);
        assert!(!part.exists());
    }

    /// İlk ekranın bakışı da son denetimdir; hiçbir şey bulunamadıysa denetlenmiş sayılmaz.
    #[test]
    fn the_first_look_counts_as_a_check() {
        let (core, fake) = with_online("first-look");
        assert_eq!(core.snapshot()["last_check"], 0);
        core.use_online(Online::default().refresh(&core.net, now()));
        assert_eq!(core.snapshot()["last_check"], 0);
        fake.release("vertex", &release_of("vertex", "Stippla Vertex", "Stippla-Vertex-setup.exe", "1.0", 0, b"x").1);
        let begin = now();
        core.use_online(Online::default().refresh(&core.net, begin));
        assert_eq!(core.snapshot()["last_check"], begin);
    }

    /// Studio'nun yayındaki kendisi: bu sürümden yeniyse bulunur ve denetlenerek iner. Kurulum çalıştırılmaz.
    #[test]
    #[ignore]
    fn the_real_studio_update_is_found() {
        let core = core("real-own-update");
        *core.net.via.lock().unwrap() = Some("https:/".into());
        *lock(&core.fake_installed) = Some(BTreeMap::new());
        println!("errors {:?}", core.check_updates());
        println!("{} finds {}", crate::VERSION, core.snapshot()["own_update"]);
        if let Some(Setup::Package(p)) = core.own_update() {
            let dest = core.home.join("cache/packages").join(&p.name);
            packages::collect(&core.net, &p, &dest, &Control::default(), |_| {}).unwrap();
            println!("{} {} {} {}", p.version, p.name, fs::metadata(&dest).unwrap().len(), p.sha256);
        }
    }

    #[test]
    fn apps_come_from_their_releases() {
        let (core, fake) = with_online("online-apps");
        assert_eq!(shown(&core, "trace").unwrap()["online"], "unchecked");
        assert!(shown(&core, "retouch").is_none());
        fake.release("trace", &info(b"the setup"));
        let mut studio = info(b"x");
        for (key, value) in [("id", "studio"), ("product", "Stippla Studio"), ("version", "99.0"), ("file", "Stippla-Studio-setup.exe"), ("url", "https://github.com/goktugbr/stippla-studio/releases/download/v99.0/Stippla-Studio-setup.exe")] {
            studio[key] = json!(value);
        }
        fake.release("studio", &studio);
        core.check_if_due();
        let asked = fake.seen.lock().unwrap().len();
        let trace = shown(&core, "trace").unwrap();
        assert_eq!((&trace["status"], &trace["latest"], &trace["size"]), (&json!("missing"), &json!("1.2+3"), &json!(9)));
        assert_eq!((&shown(&core, "folio").unwrap()["status"], &shown(&core, "folio").unwrap()["online"]), (&json!("unavailable"), &json!("missing")));
        assert_eq!(shown(&core, "retouch").unwrap()["online"], "missing");
        assert!(core.snapshot()["addons"].as_array().unwrap().iter().all(|a| a["listed"] == false));
        assert_eq!(core.snapshot()["own_update"], "99.0+3");
        // Aynı gün kendiliğinden yeniden sorulmaz, elle sorulur; yayını olmayan uygulama hata sayılmaz.
        core.check_if_due();
        assert_eq!(fake.seen.lock().unwrap().len(), asked);
        assert!(core.check_updates().is_empty());
        assert!(fake.seen.lock().unwrap().len() > asked);
        // Yeniden açılışta bilinenler durur.
        let again = Core::new(core.root.clone(), Box::new(|_, _| {})).unwrap();
        assert_eq!(again.package("trace", "x").unwrap().version, "1.2+3");
    }

    #[test]
    fn a_wrong_download_is_never_run() {
        let (core, fake) = with_online("online-wrong");
        fake.release("trace", &info(b"the setup"));
        core.check_if_due();
        fake.put(FILE_URL, Answer::Data(b"bad setup".to_vec()));
        let job = wait(&core, core.start_job("trace", Action::Install).unwrap());
        assert_eq!((job.status, job.error), (Status::Failed, say!("e_hash")));
        assert!(fs::read_dir(core.home.join("cache/packages")).unwrap().next().is_none());
        let job = wait(&core, core.start_job("folio", Action::Install).unwrap());
        assert_eq!(job.error, say!("e_online_missing"));
    }

    #[test]
    fn an_older_release_is_not_installed() {
        let (core, fake) = with_online("online-older");
        fake.release("trace", &info(b"the setup"));
        core.check_if_due();
        let have = |v: &str| {
            let exe = core.root.join("Apps/Trace/unit-test-trace.exe");
            *lock(&core.fake_installed) = Some([("Stippla Trace".to_string(), system::Installed { version: v.into(), dir: exe.parent().unwrap().into(), exe })].into());
            shown(&core, "trace").unwrap()["update"].clone()
        };
        assert_eq!(have("1.1"), true);
        assert_eq!(have("1.3"), false);
        let asked = fake.seen.lock().unwrap().len();
        let job = wait(&core, core.start_job("trace", Action::Repair).unwrap());
        assert_eq!(job.error, say!("e_older", name = Text::Plain("Stippla Trace".into()), version = "1.2+3"));
        assert_eq!(fake.seen.lock().unwrap().len(), asked);
    }

    /// `v1.2+3` yayınının bilgisini başka uygulama, sürüm ve dosya için yazar.
    fn release_of(id: &str, product: &str, file: &str, version: &str, build: u64, data: &[u8]) -> (String, Value) {
        let url = format!("https://github.com/goktugbr/stippla-{id}/releases/download/v{version}-{build}/{file}");
        let mut v = info(data);
        for (key, value) in [("id", json!(id)), ("product", json!(product)), ("version", json!(version)), ("build", json!(build)), ("file", json!(file)), ("url", json!(url))] {
            v[key] = value;
        }
        (url, v)
    }

    /// Hatalı yayının yerine daha büyük numara konur; Folio'da yalnızca derleme numarası artabilir. Geri alınan yayın kurulu olanı düşürmez.
    #[test]
    fn a_higher_number_reaches_people_and_a_lower_one_does_nothing() {
        let (core, fake) = with_online("online-updates");
        let put = |version: &str, build: u64| {
            fake.release("folio", &release_of("folio", "Stippla Folio", "Stippla-Folio-setup.exe", version, build, b"x").1);
            core.check_updates();
            let app = shown(&core, "folio").unwrap();
            (app["version"].as_str().unwrap_or_default().to_string(), app["update"] == true)
        };
        let exe = core.root.join("Apps/Folio/unit-test-folio.exe");
        *lock(&core.fake_installed) = Some([("Stippla Folio".to_string(), system::Installed { version: "2026.51.7".into(), dir: exe.parent().unwrap().into(), exe })].into());
        // Studio'nun kurmadığı kopyanın derleme numarası bilinmez: bir kez güncelleme sunulur.
        assert_eq!(put("2026.51.7", 15), ("2026.51.7".into(), true));
        lock(&core.store).installed.insert("folio".into(), "2026.51.7+15".into());
        assert_eq!(put("2026.51.7", 15), ("2026.51.7+15".into(), false));
        assert_eq!(put("2026.51.7", 16), ("2026.51.7+15".into(), true));
        assert_eq!(put("2026.52.0", 0), ("2026.51.7+15".into(), true));
        // Yayın geri alındı, "latest" eskisini gösteriyor.
        assert_eq!(put("2026.51.7", 14), ("2026.51.7+15".into(), false));
        assert!(wait(&core, core.start_job("folio", Action::Repair).unwrap()).error.contains("e_older"));
    }

    #[test]
    fn new_releases_are_found_within_a_day_without_a_window() {
        let (core, fake) = with_online("online-daily");
        core.set_idle(true);
        for (id, name, ending) in [("folio", "Folio", "-setup.exe"), ("retouch", "Retouch", ".zip"), ("trace", "Trace", "-setup.exe"), ("matter", "Matter", "-setup.exe"), ("vertex", "Vertex", "-setup.exe"), ("spread", "Spread", "-setup.exe"), ("studio", "Studio", "-setup.exe")] {
            fake.release(id, &release_of(id, &format!("Stippla {name}"), &format!("Stippla-{name}{ending}"), "0.0.1", 0, b"x").1);
        }
        core.check_if_due();
        let asked = fake.seen.lock().unwrap().len();
        let (_, studio) = release_of("studio", "Stippla Studio", "Stippla-Studio-setup.exe", "99.0", 0, b"x");
        fake.release("studio", &studio);
        lock(&core.online).checked = now() - online::DAY + 60;
        core.check_if_due();
        assert_eq!((fake.seen.lock().unwrap().len(), core.tray_info().1), (asked, 0));
        lock(&core.online).checked = now() - online::DAY;
        core.check_if_due();
        assert_eq!((core.snapshot()["own_update"].clone(), core.tray_info().1), (json!("99.0"), 1));
        // Bağlantı yoksa bilinen kaybolmaz, on dakika sonra yeniden sorulur.
        *core.net.via.lock().unwrap() = None;
        lock(&core.online).checked = now() - online::DAY;
        core.check_if_due();
        assert_eq!(core.snapshot()["own_update"], "99.0");
        assert!(!core.is_due());
        lock(&core.online).checked = now() - 10 * 60;
        assert!(core.is_due());
    }

    /// Yeni yayından hemen sonra GitHub kısa süre 404 verir: kurulu uygulama ve bilinen paket bundan etkilenmez.
    #[test]
    fn a_missing_answer_is_only_temporary() {
        let (core, fake) = with_online("online-404");
        let exe = core.root.join("Apps/Trace/unit-test-trace.exe");
        *lock(&core.fake_installed) = Some([("Stippla Trace".to_string(), system::Installed { version: "1.2".into(), dir: exe.parent().unwrap().into(), exe })].into());
        lock(&core.store).installed.insert("trace".into(), "1.2+3".into());
        let (_, vertex) = release_of("vertex", "Stippla Vertex", "Stippla-Vertex-setup.exe", "1.0", 0, b"x");
        fake.release("trace", &info(b"the setup"));
        fake.release("vertex", &vertex);
        core.check_if_due();
        fake.pages.lock().unwrap().clear();
        assert!(core.check_updates().is_empty());
        let trace = shown(&core, "trace").unwrap();
        assert_eq!([&trace["status"], &trace["version"], &trace["latest"], &trace["update"], &trace["online"]], [&json!("installed"), &json!("1.2+3"), &json!("1.2+3"), &json!(false), &Value::Null]);
        assert_eq!((&shown(&core, "vertex").unwrap()["status"], &shown(&core, "vertex").unwrap()["latest"]), (&json!("missing"), &json!("1.0")));
        assert_eq!((&shown(&core, "folio").unwrap()["status"], &shown(&core, "folio").unwrap()["online"]), (&json!("unavailable"), &json!("missing")));
        // Dosyanın kendisi 404: yeniden denemesi söylenir, bilgi de hemen yeniden sorulur.
        let job = wait(&core, core.start_job("vertex", Action::Install).unwrap());
        assert_eq!((job.status, job.error), (Status::Failed, say!("e_online_file")));
        fake.release("folio", &release_of("folio", "Stippla Folio", "Stippla-Folio-setup.exe", "2.0", 0, b"x").1);
        core.check_if_due();
        assert_eq!(shown(&core, "folio").unwrap()["latest"], "2.0");
        // Eksik varken pencere açıksa beş dakikada, gizliyken saatte bir; bileşenlere yine günde bir kez bakılır.
        let last = lock(&core.store).last_check;
        assert!(!core.is_due());
        lock(&core.online).checked = now() - 5 * 60;
        assert!(core.is_due());
        core.set_idle(true);
        assert!(!core.is_due());
        lock(&core.online).checked = now() - 60 * 60;
        lock(&core.store).last_check = last - 7;
        core.check_if_due();
        assert_eq!(lock(&core.store).last_check, last - 7);
        assert!(!core.is_due());
    }

    /// Kurulum dosyası yeni sürümü koyamadıysa eski sürüm açılır ve bunu geçmişte söyler.
    #[test]
    fn a_self_update_that_did_not_happen_is_told() {
        let core = core("self-update-failed");
        let title = |v: &str, expected: &str| {
            let job = json!({ "id": 7, "target": "studio", "title": "Stippla Studio", "action": "update", "status": "done", "step": "",
                "done": 0, "total": 0, "speed": 0, "error": "", "download": false, "can_cancel": true, "time": 1 });
            fs::write(core.home.join("data/state.json"), json!({ "jobs": [job], "installed": { "studio": v } }).to_string()).unwrap();
            let again = Core::new(core.root.clone(), Box::new(|_, _| {})).unwrap();
            assert_eq!(again.job(7).unwrap().error, expected);
            assert!(!lock(&again.store).installed.contains_key(SELF_ID));
        };
        title("99.0", &say!("e_self_update", version = "99.0"));
        title(VERSION, "");
    }

    /// Bozuk inen yeni paket hiçbir şeyi değiştirmez; sağlamı kurulu olanın yerine geçer, kişinin dosyaları kalır.
    #[test]
    fn retouch_is_updated_from_a_newer_release() {
        let core = retouch_pack("rt-online", "Retouch", FAKE_SETUP, "");
        let fake = Fake::new();
        *core.net.via.lock().unwrap() = Some(fake.address.clone());
        assert_eq!(run(&core, Action::Install).status, Status::Done);
        fs::write(core.root.join("Retouch/My picture.png"), "x").unwrap();
        let (_, zip) = retouch_zip(&core, "Retouch", "1.1", FAKE_SETUP, "");
        let (url, info) = release_of("retouch", "Stippla Retouch", "Stippla-Retouch.zip", "1.1", 0, &zip);
        fake.release("retouch", &info);
        core.check_updates();
        let state = || { let a = shown(&core, "retouch").unwrap(); (a["version"].clone(), a["update"].clone(), a["status"].clone()) };
        assert_eq!(state(), (json!("1.0"), json!(true), json!("installed")));
        let mut bad = zip.clone();
        *bad.last_mut().unwrap() ^= 1;
        fake.put(&url, Answer::Data(bad));
        assert_eq!(run(&core, Action::Update).error, say!("e_hash"));
        assert_eq!(state(), (json!("1.0"), json!(true), json!("installed")));
        fake.put(&url, Answer::Data(zip));
        let job = run(&core, Action::Update);
        assert_eq!((job.status, job.error.as_str()), (Status::Done, ""));
        assert_eq!(state(), (json!("1.1"), json!(false), json!("installed")));
        assert!(core.root.join("Retouch/My picture.png").is_file());
    }

    #[test]
    fn no_connection_is_shown_on_the_app() {
        let (core, fake) = with_online("online-off");
        *core.net.via.lock().unwrap() = None;
        core.check_if_due();
        assert_eq!(shown(&core, "trace").unwrap()["online"], "offline");
        let errors = core.check_updates();
        assert_eq!(errors, [json!({ "name": "GitHub", "error": say!("e_online_offline") })]);
        // Kapatılan otomatik denetim kendiliğinden sormaz.
        *core.net.via.lock().unwrap() = Some(fake.address.clone());
        core.save_settings(Settings { check_on_start: false, ..core.settings() }).unwrap();
        *lock(&core.online) = Online::default();
        core.check_if_due();
        assert!(fake.seen.lock().unwrap().is_empty());
    }

    /// Uygulamaların derlendiği bilgisayarda internete hiç bakılmaz, bilinen yayın da kullanılmaz.
    #[test]
    fn build_folders_keep_the_internet_out() {
        let (core, fake) = with_online("online-builds");
        fake.release("trace", &info(b"the setup"));
        core.check_if_due();
        let asked = fake.seen.lock().unwrap().len();
        fs::create_dir_all(core.root.join("Vertex-builds")).unwrap();
        lock(&core.online).checked = 0;
        core.check_if_due();
        core.check_updates();
        assert_eq!(fake.seen.lock().unwrap().len(), asked);
        let trace = shown(&core, "trace").unwrap();
        assert_eq!((&trace["status"], &trace["online"]), (&json!("unavailable"), &Value::Null));
    }

    #[test]
    fn a_packages_folder_is_used_until_the_internet_has_something_newer() {
        let (core, fake) = with_online("online-order");
        fake.release("trace", &info(b"the setup"));
        core.check_if_due();
        let dir = core.root.join("packages");
        fs::create_dir_all(&dir).unwrap();
        let offer = |v: &str| fs::write(dir.join(packages::INDEX), json!({ "schema": 1, "packages": [entry("trace", v, &format!("Stippla Trace_{v}_x64-setup.exe"))] }).to_string()).unwrap();
        offer("1.0");
        core.use_packages(dir.clone());
        assert_eq!(shown(&core, "trace").unwrap()["latest"], "1.2+3");
        offer("2.0");
        assert_eq!(shown(&core, "trace").unwrap()["latest"], "2.0");
    }

    #[test]
    fn retouch_is_shown_only_with_a_package() {
        let core = with_packages("retouch-package", json!([]));
        assert!(shown(&core, "retouch").is_none());
        assert!(core.snapshot()["addons"].as_array().unwrap().iter().all(|a| !a["apps"].as_array().unwrap().iter().any(|x| x == "retouch")));
        let list = json!({ "schema": 1, "packages": [entry("retouch", "1.0", "StipplaRetouch-1.0-offline.zip")] });
        fs::write(core.root.join("packages").join(packages::INDEX), list.to_string()).unwrap();
        assert_eq!(shown(&core, "retouch").unwrap()["status"], "missing");
    }

    /// Küçük bir Retouch paketi: gerçek `tar` ve PowerShell çalışır, betikler yalnızca deneme klasörüne yazar.
    fn retouch_pack(name: &str, top: &str, setup: &str, undo: &str) -> Arc<Core> {
        use sha2::{Digest, Sha256};
        let core = with_packages(name, json!([]));
        // Bu bilgisayarda açık olan gerçek program sonucu değiştirmesin.
        let mut catalog: Value = serde_json::from_str(include_str!("../catalog.json")).unwrap();
        let mut app = catalog["apps"].as_array_mut().unwrap().iter_mut().find(|a| a["id"] == "retouch").unwrap().take();
        app["install"]["exe"] = json!("Retouch/app/krita/bin/stippla-unit-test.exe");
        app["install"]["other_exes"] = json!([]);
        fs::write(core.root.join("Demo/stippla-app.json"), json!({ "apps": [app] }).to_string()).unwrap();
        let (file, bytes) = retouch_zip(&core, top, "1.0", setup, undo);
        fs::write(core.root.join("packages").join(&file), &bytes).unwrap();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let list = json!({ "schema": 1, "packages": [{ "id": "retouch", "version": "1.0", "file": file, "size": bytes.len(), "sha256": hash }] });
        fs::write(core.root.join("packages").join(packages::INDEX), list.to_string()).unwrap();
        core
    }

    fn retouch_zip(core: &Core, top: &str, version: &str, setup: &str, undo: &str) -> (String, Vec<u8>) {
        let src = core.root.join("make");
        let dir = src.join(top);
        for d in ["scripts", "src/pykrita/stippla_retouch", "_downloads"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        fs::write(dir.join("scripts/setup.ps1"), format!("param([string]$ComfyUiDir, [switch]$Offline)\n$R = Split-Path $PSScriptRoot\n{setup}")).unwrap();
        fs::write(dir.join("scripts/uninstall.ps1"), format!("$R = Split-Path $PSScriptRoot\n{undo}")).unwrap();
        fs::write(dir.join("src/pykrita/stippla_retouch/__init__.py"), format!("__version__ = \"{version}\"\n")).unwrap();
        fs::write(dir.join("LICENSE"), "x").unwrap();
        let file = format!("StipplaRetouch-{version}-offline.zip");
        let zip = src.join(&file);
        let tar = Path::new(&std::env::var_os("SystemRoot").unwrap()).join(r"System32\tar.exe");
        assert!(system::hidden(tar).args(["-a", "-cf"]).arg(&zip).arg("-C").arg(&src).arg(top).status().unwrap().success());
        (file, fs::read(&zip).unwrap())
    }

    const FAKE_SETUP: &str = "Write-Host '1) a'\n\
        New-Item -ItemType Directory -Force \"$R\\app\\krita\\bin\", \"$R\\profile\", \"$R\\config\" | Out-Null\n\
        Set-Content \"$R\\app\\krita\\bin\\stippla-unit-test.exe\" x\n\
        Set-Content \"$R\\config\\args.txt\" \"$Offline|$ComfyUiDir\"\nWrite-Host '6) b'";

    fn run(core: &Core, action: Action) -> Job {
        let id = core.start_job("retouch", action).unwrap();
        for _ in 0..1500 {
            let job = core.job(id).unwrap();
            if !job.status.active() {
                return job;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("job did not finish");
    }

    #[test]
    fn retouch_package_installs_and_removes() {
        let core = retouch_pack("rt-ok", "Retouch", FAKE_SETUP, "Set-Content \"$(Split-Path $R)\\undone.txt\" x");
        let comfy = core.root.join("My Comfy");
        fs::create_dir_all(&comfy).unwrap();
        fs::write(comfy.join("main.py"), "").unwrap();
        core.save_settings(Settings { comfy_dir: comfy.display().to_string(), ..core.settings() }).unwrap();
        let job = run(&core, Action::Install);
        assert_eq!((job.status, job.error.as_str()), (Status::Done, ""));
        let home = core.root.join("Retouch");
        let app = shown(&core, "retouch").unwrap();
        assert_eq!((&app["status"], &app["version"], &app["update"], &app["from_source"]), (&json!("installed"), &json!("1.0"), &json!(false), &json!(false)));
        assert!(app["first_start"]["en"].is_string());
        assert_eq!(fs::read_to_string(home.join("config/args.txt")).unwrap().trim(), format!("True|{}", comfy.display()));
        assert!(fs::read_dir(core.home.join("cache/packages")).unwrap().next().is_none());
        // Bağlantı silinir, gösterdiği klasör silinmez. Kullanıcının koyduğu resim kalır.
        let outside = core.root.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep.txt"), "x").unwrap();
        let link = home.join("profile/link");
        assert!(system::hidden("cmd.exe").args(["/c", "mklink", "/J"]).arg(&link).arg(&outside).stdout(std::process::Stdio::null()).status().unwrap().success());
        fs::write(home.join("My picture.png"), "x").unwrap();
        let job = run(&core, Action::Remove);
        assert_eq!((job.status, job.error.as_str()), (Status::Done, ""));
        assert!(core.root.join("undone.txt").is_file() && outside.join("keep.txt").is_file());
        assert_eq!(fs::read_dir(&home).unwrap().flatten().map(|e| e.file_name()).collect::<Vec<_>>(), ["My picture.png"]);
        assert_eq!(shown(&core, "retouch").unwrap()["status"], "missing");
    }

    #[test]
    fn retouch_package_problems_leave_nothing_behind() {
        let left = |core: &Core| core.root.join("Retouch").exists() || fs::read_dir(core.home.join("cache/packages")).is_ok_and(|mut d| d.next().is_some());
        // Sürücü biçimi ve boş yer, paket kopyalanmadan önce söylenir.
        let core = retouch_pack("rt-exfat", "Retouch", FAKE_SETUP, "");
        *lock(&core.fake_format) = Some("exFAT".into());
        assert!(run(&core, Action::Install).error.contains("e_ntfs") && !left(&core));
        *lock(&core.fake_format) = None;
        let list = core.root.join("Demo/stippla-app.json");
        let text = fs::read_to_string(&list).unwrap();
        fs::write(&list, text.replace("\"space\":1800000000", "\"space\":900000000000000000")).unwrap();
        assert!(run(&core, Action::Install).error.contains("e_disk_full") && !left(&core));
        fs::write(&list, text).unwrap();
        // Bozuk paket açılmaz.
        let zip = core.root.join("packages/StipplaRetouch-1.0-offline.zip");
        let good = fs::read(&zip).unwrap();
        let mut bad = good.clone();
        *bad.last_mut().unwrap() ^= 1;
        fs::write(&zip, bad).unwrap();
        assert!(run(&core, Action::Install).error.contains("e_package") && !left(&core));
        // Başka klasöre yazan paket açılmaz.
        let core = retouch_pack("rt-outside", "Launcher2", FAKE_SETUP, "");
        assert!(run(&core, Action::Install).error.contains("e_unpack_outside") && !left(&core));
        assert!(!core.root.join("Launcher2").exists());
        // Yarım kalan kurulum: ayarlar geri alınır, klasör gider, neden görünür.
        let core = retouch_pack("rt-fail", "Retouch", &format!("{FAKE_SETUP}\nthrow 'no luck'"), "Set-Content \"$(Split-Path $R)\\undone.txt\" x");
        let job = run(&core, Action::Install);
        assert_eq!((job.status, job.error.as_str()), (Status::Failed, "no luck"));
        assert!(!left(&core) && core.root.join("undone.txt").is_file());
        assert_eq!(shown(&core, "retouch").unwrap()["status"], "missing");
    }

    #[test]
    fn failed_undo_deletes_nothing() {
        for (name, undo) in [("rt-undo-throw", "throw 'locked'"), ("rt-undo-exit", "exit 1")] {
            let core = retouch_pack(name, "Retouch", FAKE_SETUP, undo);
            assert_eq!(run(&core, Action::Install).status, Status::Done);
            let job = run(&core, Action::Remove);
            assert_eq!(job.status, Status::Failed);
            assert!(job.error.contains("e_undo") && (job.error.contains("locked") || job.error.contains("e_process_code")), "{}", job.error);
            assert!(core.root.join("Retouch/app/krita/bin/stippla-unit-test.exe").is_file() && core.root.join("Retouch/LICENSE").is_file());
            fs::remove_file(core.root.join("Retouch/scripts/uninstall.ps1")).unwrap();
            assert!(run(&core, Action::Remove).error.contains("e_undo_missing"));
            assert!(core.root.join("Retouch/LICENSE").is_file());
        }
    }

    /// Kaynak klasöründen çalışan Retouch'a paket sunulmaz ve kaldırma hiçbir şeye dokunmaz.
    #[test]
    fn retouch_source_folder_is_never_removed_or_replaced() {
        let core = retouch_pack("rt-source", "Retouch", FAKE_SETUP, "Set-Content \"$(Split-Path $R)\\undone.txt\" x");
        let home = core.root.join("Retouch");
        for d in [".git", "scripts", "app/krita/bin", "src/pykrita/stippla_retouch"] {
            fs::create_dir_all(home.join(d)).unwrap();
        }
        for (f, text) in [("app/krita/bin/stippla-unit-test.exe", "x"), ("scripts/setup.ps1", ""), ("scripts/uninstall.ps1", "throw 'must not run'"), ("src/pykrita/stippla_retouch/__init__.py", "__version__ = \"0.5\"\n")] {
            fs::write(home.join(f), text).unwrap();
        }
        let app = shown(&core, "retouch").unwrap();
        assert_eq!((&app["status"], &app["update"], &app["latest"], &app["size"], &app["from_source"]), (&json!("installed"), &json!(false), &json!("0.5"), &Value::Null, &json!(true)));
        assert_eq!(app["first_start"], Value::Null);
        let job = run(&core, Action::Remove);
        assert_eq!(job.error, say!("e_from_source", name = Text::Plain("Stippla Retouch".into())));
        for f in [".git", "app/krita/bin/stippla-unit-test.exe", "scripts/uninstall.ps1", "src/pykrita/stippla_retouch/__init__.py"] {
            assert!(home.join(f).exists(), "{f}");
        }
        assert!(!core.root.join("undone.txt").exists());
    }

    #[test]
    fn addon_status_follows_files_on_disk() {
        let core = core("status");
        small_pack(&core);
        assert_eq!(addon(&core, "a")["status"], "missing");
        fs::write(core.root.join("Models/vae/shared"), "abc").unwrap();
        assert_eq!(addon(&core, "a")["status"], "partial");
        assert_eq!(addon(&core, "b")["status"], "installed");
        fs::write(core.root.join("Models/vae/one"), "too long").unwrap();
        assert!(addon(&core, "a")["conflict"].is_string());
        let job = wait(&core, core.start_job("a", Action::Install).unwrap());
        assert_eq!(job.status, Status::Failed);
        assert_eq!(fs::read_to_string(core.root.join("Models/vae/one")).unwrap(), "too long");
    }

    #[test]
    fn remove_keeps_foreign_and_shared_files() {
        let core = core("remove");
        small_pack(&core);
        let (one, shared) = (core.root.join("Models/vae/one"), core.root.join("Models/vae/shared"));
        fs::write(&one, "abc").unwrap();
        fs::write(&shared, "abc").unwrap();
        // Bizim indirmediğimiz dosyalar silinmez.
        wait(&core, core.start_job("a", Action::Remove).unwrap());
        assert!(one.exists() && shared.exists());
        lock(&core.store).downloaded.extend([one.clone(), shared.clone()]);
        let job = wait(&core, core.start_job("a", Action::Remove).unwrap());
        assert_eq!(job.status, Status::Done);
        assert!(!one.exists());
        assert!(shared.exists(), "package b still uses it");
    }

    #[test]
    fn retouch_is_found_by_its_own_and_its_old_program() {
        let core = core("retouch");
        let app = Catalog::builtin().apps.into_iter().find(|a| a.id == "retouch").unwrap();
        let bin = core.root.join("Retouch/app/krita/bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(core.root.join("Retouch/app/krita/.stippla-version"), "6.0.5\r\n").unwrap();
        assert!(core.app_state(&app).exe.is_none());
        fs::write(bin.join("krita.exe"), "").unwrap();
        assert!(core.app_state(&app).exe.unwrap().ends_with("krita.exe"));
        fs::write(bin.join("StipplaRetouch.exe"), "").unwrap();
        let state = core.app_state(&app);
        assert!(state.exe.as_ref().unwrap().ends_with("StipplaRetouch.exe"));
        assert_eq!(state.components[0].1.as_deref(), Some("6.0.5"));
        let running = |name: &str, path: Option<PathBuf>| core.app_running(&app, &state, &vec![(name.into(), path)]);
        assert!(running("stipplaretouch.exe", Some(bin.join("StipplaRetouch.exe"))));
        assert!(running("krita.exe", Some(bin.join("krita.exe"))));
        assert!(!running("krita.exe", Some(r"C:\Program Files\Krita (x64)\bin\krita.exe".into())));
        assert!(!running("krita.exe", Some(core.root.join("Retouch2/krita.exe"))));
        assert!(!running("krita.exe", None));
        assert!(!running("ffmpeg.exe", Some(bin.join("ffmpeg.exe"))));
    }

    #[test]
    fn window_place_survives_restart_and_other_settings() {
        let core = core("window");
        let stale = core.settings();
        let place = Place { x: -1060, y: 200, width: 1040, height: 760, maximized: true };
        core.save_window(place);
        core.save_settings(Settings { theme: "dark".into(), ..stale }).unwrap();
        let again = Core::new(core.root.clone(), Box::new(|_, _| {})).unwrap();
        assert_eq!((again.settings().window, again.settings().theme.as_str()), (Some(place), "dark"));
    }

    #[test]
    fn theme_is_checked_and_shared() {
        let core = core("theme");
        let mode = || read_json::<Value>(&core.root.join("theme.json"))["mode"].clone();
        assert_eq!(mode(), "system");
        core.save_settings(Settings { theme: "light".into(), ..core.settings() }).unwrap();
        assert_eq!(mode(), "light");
        let error = core.save_settings(Settings { theme: "blue".into(), ..core.settings() }).unwrap_err();
        assert_eq!(error, say!("e_theme"));
        assert_eq!(core.settings().theme, "light");
        assert_eq!(mode(), "light");
        // Silinen dosya bir sonraki açılışta ayardan yeniden oluşur.
        fs::remove_file(core.root.join("theme.json")).unwrap();
        let _again = Core::new(core.root.clone(), Box::new(|_, _| {})).unwrap();
        assert_eq!(mode(), "light");
    }

    #[test]
    fn language_is_english_unless_chosen() {
        let root = crate::test_dir("language");
        fs::create_dir_all(root.join("Launcher/data")).unwrap();
        // 0.1.2 ayarlarında dil alanı yoktu.
        fs::write(root.join("Launcher/data/settings.json"), r#"{"theme":"dark"}"#).unwrap();
        let core = Core::new(root.clone(), Box::new(|_, _| {})).unwrap();
        let shared = || read_json::<Value>(&root.join("language.json"));
        assert_eq!((core.settings().language.as_str(), core.settings().theme.as_str()), ("en", "dark"));
        assert_eq!(shared(), json!({ "language": "en" }));
        let base = Settings { models_dir: root.join("Models").display().to_string(), ..core.settings() };
        core.save_settings(Settings { language: "de".into(), ..base.clone() }).unwrap();
        assert_eq!(shared(), json!({ "language": "de" }));
        assert_eq!(core.save_settings(Settings { language: "fr".into(), ..base }).unwrap_err(), say!("e_language"));
        assert_eq!(core.settings().language, "de");
        let again = Core::new(root.clone(), Box::new(|_, _| {})).unwrap();
        assert_eq!(again.settings().language, "de");
    }

    #[test]
    fn old_history_with_plain_text_still_loads() {
        let root = crate::test_dir("old-history");
        fs::create_dir_all(root.join("Launcher/data")).unwrap();
        let old = json!({ "jobs": [{ "id": 1, "target": "retouch", "title": "Retouch", "action": "install", "status": "failed", "step": "",
            "done": 0, "total": 6, "speed": 0, "error": "Disk dolu", "download": false, "can_cancel": true, "time": 1 }] });
        fs::write(root.join("Launcher/data/state.json"), old.to_string()).unwrap();
        let core = Core::new(root, Box::new(|_, _| {})).unwrap();
        let job = &core.snapshot()["jobs"][0];
        assert_eq!((&job["title"], &job["error"]), (&json!("Stippla Retouch"), &json!("Disk dolu")));
    }

    #[test]
    fn unfinished_jobs_survive_restart() {
        let first = core("restart");
        {
            let mut store = lock(&first.store);
            let job = |id, download| Job {
                id, target: format!("t{id}"), title: Text::default(), action: Action::Install, status: Status::Running, step: String::new(),
                done: 1, total: 2, speed: 9, error: String::new(), download, can_cancel: true, time: 0,
            };
            store.jobs = vec![job(1, true), job(2, false)];
            first.save_store(&store);
        }
        let again = Core::new(first.root.clone(), Box::new(|_, _| {})).unwrap();
        assert_eq!(again.job(1).unwrap().status, Status::Paused);
        assert_eq!(again.job(2).unwrap().status, Status::Failed);
    }

    #[test]
    fn comfyui_folder_is_checked_when_it_changes() {
        let core = core("comfy-setting");
        let set = |dir: &Path| core.save_settings(Settings { comfy_dir: dir.display().to_string(), ..core.settings() });
        assert_eq!(set(&core.root), Err(say!("e_comfy_path")));
        // Taşınabilir sürümün üst klasörü de seçilebilir.
        let inner = core.root.join("Portable/ComfyUI");
        fs::create_dir_all(&inner).unwrap();
        fs::write(inner.join("main.py"), "").unwrap();
        set(&core.root.join("Portable")).unwrap();
        assert!(system::same_path(&core.settings().comfy_dir, &inner.to_string_lossy()));
        assert_eq!(core.snapshot()["engine"]["startable"], true);
        // Sonradan silinen klasör başka bir ayarın kaydedilmesini engellemez.
        fs::remove_file(inner.join("main.py")).unwrap();
        core.save_settings(Settings { check_on_start: false, ..core.settings() }).unwrap();
        let engine = &core.snapshot()["engine"];
        assert_eq!((&engine["startable"], &engine["dir"], &engine["limits"]["qwen"]["always"]), (&json!(false), &Value::Null, &json!(!comfy_running())));
    }

    #[test]
    fn reads_comfy_model_paths() {
        let dir = crate::test_dir("comfy");
        fs::write(dir.join("extra_model_paths.yaml"), "x:\n    base_path: \"D:/Shared models/\"\n    vae: vae\n").unwrap();
        assert!(system::same_path(&engine::base_paths(&dir)[0], "D:\\Shared models"));
    }

    /// Gerçek bir kullanıcıya özel NSIS kurulumunu dener. STIPPLA_TEST_ROOT içinde "Test-builds" (1.0.0) ve
    /// "Test-next" (1.0.0-2) klasörleri ile "Stippla Deneme" ürününü tanımlayan bir stippla-app.json gerekir.
    #[test]
    #[ignore]
    fn per_user_installer_round_trip() {
        let Some(root) = std::env::var_os("STIPPLA_TEST_ROOT").map(PathBuf::from) else { return };
        let core = Core::new(root.clone(), Box::new(|_, _| {})).unwrap();
        let app = || core.snapshot()["apps"].as_array().unwrap().iter().find(|a| a["id"] == "deneme").unwrap().clone();
        let run = |action| {
            let id = core.start_job("deneme", action).unwrap();
            while core.job(id).unwrap().status.active() {
                std::thread::sleep(Duration::from_millis(50));
            }
            let job = core.job(id).unwrap();
            assert_eq!(job.status, Status::Done, "{}", job.error);
        };
        assert_eq!(app()["status"], "missing");
        run(Action::Install);
        assert_eq!((app()["status"].clone(), app()["version"].clone()), (json!("installed"), json!("1.0.0")));
        let dir = system::installed("Stippla Deneme").unwrap().dir;
        assert!(system::same_path(&dir.to_string_lossy(), &root.join("Apps/Kucuk Deneme").to_string_lossy()));
        for file in fs::read_dir(root.join("Test-next")).unwrap().flatten() {
            fs::copy(file.path(), root.join("Test-builds").join(file.file_name())).unwrap();
        }
        assert_eq!(app()["update"], true);
        run(Action::Update);
        assert_eq!((app()["version"].clone(), app()["update"].clone()), (json!("1.0.0+2"), json!(false)));
        run(Action::Remove);
        assert_eq!(app()["status"], "missing");
        // Başlatılamayan dosyanın gerçek hatası görünür, "izin verilmedi" denmez.
        let broken = root.join("bozuk.exe");
        fs::write(&broken, "not an exe").unwrap();
        let Err(Stop::Failed(e)) = core.run_installer(&broken, "/S", &Control::default()) else { panic!() };
        println!("{e}");
        assert!(!e.contains("e_refused"));
    }

    /// Retouch'ın gerçek kurulum betiğini yalıtılmış bir kökte dener. STIPPLA_SCRIPT_ROOT içinde betiğin, ayarlarının ve
    /// indirilmiş paketlerin kopyası olmalı; APPDATA ve LOCALAPPDATA da geçici klasörleri göstermeli.
    #[test]
    #[ignore]
    fn retouch_script_round_trip() {
        let Some(root) = std::env::var_os("STIPPLA_SCRIPT_ROOT").map(PathBuf::from) else { return };
        let steps = Arc::new(Mutex::new(Vec::new()));
        let seen = steps.clone();
        let core = Core::new(root.clone(), Box::new(move |event, job| {
            if event == "job" && !job["step"].as_str().unwrap_or("").is_empty() {
                lock(&seen).push(job["step"].as_str().unwrap().to_string());
            }
        })).unwrap();
        let app = || core.snapshot()["apps"].as_array().unwrap().iter().find(|a| a["id"] == "retouch").unwrap().clone();
        let run = |action| {
            lock(&steps).clear();
            let id = core.start_job("retouch", action).unwrap();
            while core.job(id).unwrap().status.active() {
                std::thread::sleep(Duration::from_millis(50));
            }
            let job = core.job(id).unwrap();
            assert_eq!(job.status, Status::Done, "{}", job.error);
            let mut done = lock(&steps).clone();
            done.dedup();
            println!("{action:?}: {done:?}");
            for n in 1..=6 {
                assert!(done.contains(&say!("step_of", n = n, total = 6)), "step {n}");
            }
        };
        let versions = || app()["components"].as_array().unwrap().iter().map(|c| c["version"].as_str().unwrap_or("-").to_string()).collect::<Vec<_>>();
        let current = ["6.0.5", "2.0.1", "3.0.0"];
        let bin = root.join("Retouch/app/krita/bin");
        let plugins = root.join("Retouch/profile/resources/pykrita");
        assert_eq!(app()["status"], "missing");
        run(Action::Install);
        assert_eq!((app()["status"].clone(), versions()), (json!("installed"), current.map(String::from).to_vec()));
        assert!(bin.join("StipplaRetouch.exe").is_file() && bin.join("krita.exe").is_file());
        // Eski bileşenler: AI eklentisini başlatıcı, Vision Tools'u betiğin kendisi yeniler.
        fs::write(plugins.join("ai_diffusion/.stippla-version"), "2.0.0").unwrap();
        fs::write(plugins.join("vision_tools/.stippla-version"), "2.9.0").unwrap();
        lock(&core.store).latest.insert("ai-diffusion".into(), "2.0.1".into());
        assert_eq!(app()["update"], true);
        run(Action::Update);
        assert_eq!((app()["update"].clone(), versions()), (json!(false), current.map(String::from).to_vec()));
        fs::remove_file(bin.join("StipplaRetouch.exe")).unwrap();
        assert_eq!(app()["status"], "installed");
        run(Action::Repair);
        assert!(bin.join("StipplaRetouch.exe").is_file());
        assert_eq!(versions(), current);
    }

    /// Bu bilgisayarın listesini penceresiz yazdırır; hiçbir işe başlamaz. `STIPPLA_LIST_ROOT` kök klasör, `STIPPLA_LIST_OUT` çıktı dosyası.
    #[test]
    #[ignore]
    fn print_the_real_list() {
        let (Some(root), Some(out)) = (std::env::var_os("STIPPLA_LIST_ROOT"), std::env::var_os("STIPPLA_LIST_OUT")) else { return };
        let core = Core::new(root.into(), Box::new(|_, _| {})).unwrap();
        core.refresh_probe();
        let v = core.snapshot();
        let apps: Vec<_> = v["apps"].as_array().unwrap().iter().map(|a| json!([a["id"], a["status"], a["version"], a["latest"], a["update"], a["folder"]])).collect();
        fs::write(out, json!({ "apps": apps, "tray": core.tray_info(), "jobs": v["jobs"], "own_update": v["own_update"], "engine": v["engine"], "start": format!("{:?}", engine::choose(&core.root, core.comfy_dir())), "addons": v["addons"], "warnings": v["warnings"] }).to_string()).unwrap();
    }

    /// Gerçek paket, taklit Windows kullanıcısıyla. `STIPPLA_PACKAGE_ROOT` kök klasör (içinde `packages`), `STIPPLA_PACKAGE_VERSION` paketin sürümü, kullanıcı klasörleri de onun yanındaki `user` olmalı.
    #[test]
    #[ignore]
    fn real_retouch_package_round_trip() {
        let Some(root) = std::env::var_os("STIPPLA_PACKAGE_ROOT").map(PathBuf::from) else { return };
        let user = root.parent().unwrap().join("user");
        for name in ["USERPROFILE", "LOCALAPPDATA", "APPDATA"] {
            assert!(Path::new(&std::env::var_os(name).unwrap()).starts_with(&user), "{name} is not the pretend user");
        }
        let steps = Arc::new(Mutex::new(Vec::new()));
        let seen = steps.clone();
        let core = Core::new(root.clone(), Box::new(move |event, job| {
            if event == "job" {
                lock(&seen).push(job["step"].as_str().unwrap_or("").to_string());
            }
        })).unwrap();
        let expected = std::env::var("STIPPLA_PACKAGE_VERSION").unwrap();
        let zip = fs::read_dir(root.join("packages")).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "zip")).unwrap();
        // `STIPPLA_PACKAGE_ONLINE`: aynı paket, GitHub'ın yerine geçen yerel sunucudan "Stippla-Retouch.zip" olarak.
        let fake = Fake::new();
        let online = std::env::var_os("STIPPLA_PACKAGE_ONLINE").is_some();
        // `STIPPLA_PACKAGE_FROM` ("sürüm|dosya"): önce bu eski paket kurulur, sonra yenisine güncellenir (yalnızca çevrimiçi).
        let from = std::env::var("STIPPLA_PACKAGE_FROM").ok();
        let from = from.as_deref().and_then(|v| v.split_once('|'));
        let publish = |version: &str, zip: &Path| {
            let data = fs::read(zip).unwrap();
            let url = format!("https://github.com/goktugbr/stippla-retouch/releases/download/v{version}/Stippla-Retouch.zip");
            let mut v = info(&data);
            for (key, value) in [("id", json!("retouch")), ("product", json!("Stippla Retouch")), ("version", json!(version)), ("build", json!(0)), ("file", json!("Stippla-Retouch.zip")), ("url", json!(url))] {
                v[key] = value;
            }
            fake.release("retouch", &v);
            fake.put(&url, Answer::To("https://release-assets.githubusercontent.com/retouch?sig=x".into()));
            fake.put("https://release-assets.githubusercontent.com/retouch?sig=x", Answer::Data(data));
        };
        if online {
            match from {
                Some((version, zip)) => publish(version, Path::new(zip)),
                None => publish(&expected, &zip),
            }
            *core.net.via.lock().unwrap() = Some(fake.address.clone());
            core.check_if_due();
        } else {
            core.use_packages(root.join("packages"));
        }
        let kept = ["kritarc", "kritashortcutsrc"].map(|f| user.join("AppData/Local").join(f));
        let before = kept.clone().map(|f| fs::read(f).unwrap());
        let finish = |action| {
            let start = Instant::now();
            lock(&steps).clear();
            let id = core.start_job("retouch", action).unwrap();
            while core.job(id).unwrap().status.active() {
                std::thread::sleep(Duration::from_millis(100));
            }
            let job = core.job(id).unwrap();
            let mut done = lock(&steps).clone();
            done.dedup();
            println!("{action:?} {:?} {:.0}s {} {done:?}", job.status, start.elapsed().as_secs_f32(), job.error);
            assert_eq!(job.status, Status::Done, "{}", job.error);
        };
        let app = || shown(&core, "retouch").unwrap();
        assert_eq!(app()["status"], "missing");
        finish(Action::Install);
        if let Some((version, _)) = from {
            assert_eq!((&app()["status"], &app()["version"]), (&json!("installed"), &json!(version)));
            // Kişinin değiştirdikleri: ayar dosyaları, düzeni uygulanmış durum dosyası, resimler.
            let roaming = user.join("AppData/Roaming/krita");
            let jsons = [root.join("Retouch/config/retouch.json"), roaming.join("ai_diffusion/settings.json"), roaming.join("stippla_retouch_state.json")];
            for file in &jsons {
                let mut v = fs::read(file).map_or(json!({}), |b| serde_json::from_slice(b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&b)).unwrap());
                v["my_own"] = json!("kept");
                fs::write(file, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
            }
            let mut rc = fs::read_to_string(&kept[0]).unwrap();
            rc.push_str("\n[MyPanels]\nState=AAAA\n");
            fs::write(&kept[0], rc).unwrap();
            let pictures = [root.join("Retouch/Old picture.png"), user.join("Pictures/Old.kra")];
            for p in &pictures {
                fs::write(p, "x").unwrap();
            }
            let settings = [&jsons[..], &kept[..]].concat();
            let read = || settings.iter().map(|f| fs::read(f).unwrap()).collect::<Vec<_>>();
            let mine = read();
            publish(&expected, &zip);
            assert_eq!(core.check_updates(), Vec::<String>::new());
            assert_eq!((&app()["update"], &app()["latest"]), (&json!(true), &json!(expected)));
            finish(Action::Update);
            for ((file, old), new) in settings.iter().zip(mine).zip(read()) {
                println!("{} {}", file.display(), if old == new { "unchanged" } else { "REWRITTEN" });
                let text = String::from_utf8_lossy(&new).into_owned();
                assert!(text.contains("my_own") || text.contains("mine=Ctrl+9") || text.contains("State=AAAA"), "{}", file.display());
            }
            assert!(pictures.iter().all(|p| p.is_file()));
            fs::remove_file(&pictures[0]).unwrap();
        }
        println!("{}", app());
        assert_eq!((&app()["status"], &app()["version"], &app()["update"]), (&json!("installed"), &json!(expected), &json!(false)));
        assert_ne!(kept.clone().map(|f| fs::read(f).unwrap()), before);
        assert!(fs::read_dir(core.home.join("cache/packages")).unwrap().next().is_none());
        assert!(root.join("Retouch/app/krita/bin/StipplaRetouch.exe").is_file() && user.join("Desktop/Stippla Retouch.lnk").is_file());
        finish(Action::Repair);
        fs::write(root.join("Retouch/My picture.png"), "x").unwrap();
        fs::write(user.join("Pictures/Mine.kra"), "x").unwrap();
        finish(Action::Remove);
        assert_eq!(fs::read_dir(root.join("Retouch")).unwrap().count(), 1);
        assert_eq!(kept.map(|f| fs::read(f).unwrap()), before);
        assert!(user.join("Pictures/Mine.kra").is_file() && !user.join("Desktop/Stippla Retouch.lnk").exists());
        assert_eq!(app()["status"], "missing");
    }

    #[test]
    fn base_program_names_stay_out_of_errors() {
        let core = core("neutral");
        fs::create_dir_all(core.home.join("data")).unwrap();
        let raw = "download failed: https://download.kde.org/stable/krita/6.0.5/krita-x64-6.0.5.zip";
        let shown = core.neutral_error("retouch", raw.into());
        assert!(shown.contains("e_details") && !shown.to_lowercase().contains("krita"), "{shown}");
        assert_eq!(fs::read_to_string(core.home.join("data/last-error.txt")).unwrap(), raw);
        assert_eq!(core.neutral_error("retouch", "disk full".into()), "disk full");
        assert!(core.is_known_url("https://github.com/Acly/krita-vision-tools"));
        assert!(core.is_known_url("https://github.com/googlefonts/unbounded"));
    }

    /// İnternet ister: `cargo test -- --ignored`
    #[test]
    #[ignore]
    fn finds_latest_components_online() {
        let core = core("online");
        for app in &Catalog::builtin().apps {
            for (c, ..) in core.app_state(app).components.into_iter().filter(|c| !c.0.source.is_empty()) {
                let have = if c.id == "krita" { "6.0.0" } else { "1.0.0" };
                let v = core.latest_of(&c, have).unwrap();
                println!("{} {v}", c.id);
                assert!(version::is_newer(&v, have));
            }
        }
        let ocr = Catalog::builtin().addons.into_iter().find(|a| a.id == "ocr-tur").unwrap();
        let (file, dest) = (&ocr.files[0], core.root.join("tur.traineddata"));
        download::fetch(&core.agent, &file.url, &dest, file.size, &file.sha256, &Control::default(), |_| {}).unwrap();
        assert_eq!(fs::metadata(dest).unwrap().len(), file.size);
        assert!(core.krita_sha("6.0.5").unwrap().starts_with("94e980e5"));
    }
}
