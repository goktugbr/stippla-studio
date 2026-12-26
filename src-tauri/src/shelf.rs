//! Shelf bölümü: ücretsiz fontlar ile CC0 dokular, HDRI'lar ve 3D modeller. Tauri'den bağımsızdır.
//!
//! Font listesi `fonts.json` içinde uygulamayla gelir (adres, boyut, SHA-256). Fontlar yalnızca bu kullanıcı için,
//! Windows'un kendi kullanıcı klasörüne kurulur; yönetici izni gerekmez.
//! Dokular, HDRI'lar ve modeller Poly Haven'ın açık API'sinden gelir ve `<kök>/Shelf` klasörüne iner.

use crate::catalog::is_inside;
use crate::download::{self, Control, Stop};
use crate::i18n::say;
use crate::system;
use md5::Md5;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime};

const FONT_HOST: &str = "https://fonts.gstatic.com/s/";
const API: &str = "https://api.polyhaven.com";
const FILE_HOST: &str = "https://dl.polyhaven.org/";
const IMAGE_HOST: &str = "https://cdn.polyhaven.com/";
const KINDS: [(&str, &str); 3] = [("textures", "Textures"), ("hdris", "HDRIs"), ("models", "Models")];
/// Listelerin internetten yeniden okunma aralığı.
const LIST_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// Önizleme önbelleğinin üst sınırı.
const CACHE_LIMIT: u64 = 300 << 20;
/// İndirmeden sonra diskte kalması gereken boş alan.
const DISK_RESERVE: u64 = 1 << 30;

// ---- Font listesi ----------------------------------------------------------

/// (kalınlık, eğik mi, adresin sonu, boyut, SHA-256, tam ad, PostScript adı)
#[derive(Debug, Clone, Deserialize)]
struct Style(u16, u8, String, u64, String, String, String);

#[derive(Debug, Clone, Deserialize)]
struct Family {
    id: String,
    name: String,
    kind: String,
    license: String,
    designer: String,
    turkish: bool,
    rank: u32,
    files: Vec<Style>,
}

fn families() -> &'static [Family] {
    static LIST: OnceLock<Vec<Family>> = OnceLock::new();
    LIST.get_or_init(|| serde_json::from_str(include_str!("../fonts.json")).expect("fonts.json must be valid"))
}

fn family(id: &str) -> Result<&'static Family, String> {
    families().iter().find(|f| f.id == id).ok_or_else(|| say!("e_shelf_missing"))
}

fn font_page(f: &Family) -> String {
    format!("https://fonts.google.com/specimen/{}", f.name.replace(' ', "+"))
}

// ---- Kayıtlar --------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct FontFile {
    name: String,
    path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Copy {
    resolution: String,
    format: String,
    /// `Shelf` klasörüne göre.
    dir: String,
    files: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// "fonts/rubik", "models/chair" gibi.
    favourites: BTreeSet<String>,
    /// Buradan kurulan fontlar; yalnızca bunlar kaldırılabilir.
    fonts: BTreeMap<String, Vec<FontFile>>,
    /// Başka bir program kullandığı için silinemeyen dosyalar; sonraki açılışta silinir.
    leftovers: BTreeSet<PathBuf>,
    assets: BTreeMap<String, Vec<Copy>>,
}

/// Fontların kurulduğu yer. Testler gerçek kayıtlara dokunmaz.
struct Place {
    dir: PathBuf,
    key: String,
}

impl Place {
    fn windows() -> Self {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        Self { dir: local.join("Microsoft").join("Windows").join("Fonts"), key: system::FONT_KEY.into() }
    }
}

pub struct Shelf {
    root: PathBuf,
    cache: PathBuf,
    data: PathBuf,
    agent: ureq::Agent,
    place: Place,
    saved: Mutex<Saved>,
    /// Süren işler: anahtar -> durdurma bayrağı.
    busy: Mutex<HashMap<String, Arc<Control>>>,
    /// Şu an inen dosyalar; aynı dosya iki kez yazılmasın.
    fetching: Mutex<BTreeSet<String>>,
    lists: Mutex<HashMap<String, Arc<BTreeMap<String, Value>>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Süren işin kaydı; iş nasıl biterse bitsin silinir.
struct Busy<'a>(&'a Shelf, String, Arc<Control>);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        lock(&self.0.busy).remove(&self.1);
    }
}

struct Fetching<'a>(&'a Shelf, String);

impl Drop for Fetching<'_> {
    fn drop(&mut self) {
        lock(&self.0.fetching).remove(&self.1);
    }
}

type Progress<'a> = &'a dyn Fn(u64, u64);

fn stopped(stop: Stop) -> String {
    match stop {
        Stop::Failed(e) => e,
        // Arayüz bunu hata olarak göstermez.
        _ => "cancelled".into(),
    }
}

impl Shelf {
    pub fn new(root: &Path, agent: ureq::Agent) -> Self {
        Self::at(root, agent, Place::windows())
    }

    fn at(root: &Path, agent: ureq::Agent, place: Place) -> Self {
        let home = root.join("Launcher");
        let data = home.join("data/shelf.json");
        let saved = crate::core::read_json(&data);
        let shelf = Self {
            root: root.join("Shelf"),
            cache: home.join("cache/shelf"),
            data,
            agent,
            place,
            saved: Mutex::new(saved),
            busy: Mutex::default(),
            fetching: Mutex::default(),
            lists: Mutex::default(),
        };
        shelf.sweep();
        shelf
    }

    pub fn is_busy(&self) -> bool {
        !lock(&self.busy).is_empty()
    }

    fn begin(&self, key: &str) -> Result<Busy<'_>, String> {
        let mut busy = lock(&self.busy);
        if busy.contains_key(key) {
            return Err(say!("e_shelf_busy"));
        }
        let control = Arc::new(Control::default());
        busy.insert(key.into(), control.clone());
        Ok(Busy(self, key.into(), control))
    }

    pub fn cancel(&self, key: &str) {
        if let Some(c) = lock(&self.busy).get(key) {
            c.cancel();
        }
    }

    fn save(&self, saved: &Saved) -> Result<(), String> {
        crate::core::write_json(&self.data, saved)
    }

    pub fn favourite(&self, key: &str, on: bool) -> Result<(), String> {
        let mut saved = lock(&self.saved);
        if on {
            saved.favourites.insert(key.into());
        } else {
            saved.favourites.remove(key);
        }
        self.save(&saved)
    }

    /// Arayüzün bir kez okuduğu font listesi, durumlarıyla.
    pub fn fonts(&self) -> Value {
        let known = self.registered();
        let saved = lock(&self.saved);
        let list: Vec<_> = families()
            .iter()
            .map(|f| {
                json!({
                    "id": f.id, "name": f.name, "kind": f.kind, "license": f.license, "designer": f.designer,
                    "turkish": f.turkish, "rank": f.rank, "page": font_page(f),
                    "size": f.files.iter().map(|s| s.3).sum::<u64>(),
                    "styles": f.files.iter().map(|s| json!([s.0, s.1, s.3])).collect::<Vec<_>>(),
                    "status": Self::status(f, &known), "ours": saved.fonts.contains_key(&f.id),
                    "favourite": saved.favourites.contains(&format!("fonts/{}", f.id)),
                })
            })
            .collect();
        json!(list)
    }

    fn status(f: &Family, known: &BTreeSet<String>) -> &'static str {
        match f.files.iter().filter(|s| known.contains(&s.5.to_lowercase())).count() {
            0 => "none",
            n if n == f.files.len() => "all",
            _ => "some",
        }
    }

    fn font_status(&self, f: &Family) -> Value {
        json!({ "status": Self::status(f, &self.registered()), "ours": lock(&self.saved).fonts.contains_key(&f.id) })
    }

    // ---- Font dosyaları ----------------------------------------------------

    /// Aynı dosyayı indiren başka bir iş varsa bitmesini bekler.
    fn claim(&self, name: &str, control: &Control) -> Result<Fetching<'_>, Stop> {
        loop {
            control.check()?;
            if lock(&self.fetching).insert(name.into()) {
                return Ok(Fetching(self, name.into()));
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    /// Doğrulanmış font dosyası; önbellekte yoksa indirilir.
    fn font_file(&self, style: &Style, control: &Control, progress: impl FnMut(u64)) -> Result<PathBuf, Stop> {
        let path = self.cache.join("fonts").join(format!("{}.ttf", style.4));
        let _claim = self.claim(&style.4, control)?;
        if fs::metadata(&path).is_ok_and(|m| m.len() == style.3) {
            return Ok(path);
        }
        download::fetch(&self.agent, &format!("{FONT_HOST}{}", style.2), &path, style.3, &style.4, control, progress)?;
        Ok(path)
    }

    /// Önizleme için font dosyasının içeriği.
    pub fn font_bytes(&self, id: &str, index: usize) -> Result<Vec<u8>, String> {
        let style = family(id)?.files.get(index).ok_or_else(|| say!("e_shelf_missing"))?;
        let path = self.font_file(style, &Control::default(), |_| {}).map_err(stopped)?;
        fs::read(path).map_err(|e| e.to_string())
    }

    pub fn install_font(&self, id: &str, progress: Progress) -> Result<Value, String> {
        let f = family(id)?;
        let busy = self.begin(&format!("fonts/{id}"))?;
        let known = self.registered();
        // Bilgisayarda zaten olan stillere dokunulmaz.
        let todo: Vec<_> = f.files.iter().filter(|s| !known.contains(&s.5.to_lowercase())).collect();
        let total = todo.iter().map(|s| s.3).sum();
        self.need_space(total)?;
        progress(0, total);
        // Önce hepsi iner: vazgeçilirse ya da internet kesilirse yarım bir font ailesi kalmaz.
        let mut done = 0;
        let mut ready = Vec::new();
        for style in todo {
            let path = self.font_file(style, &busy.2, |n| progress(done + n, total)).map_err(stopped)?;
            done += style.3;
            progress(done, total);
            ready.push((style, path));
        }
        fs::create_dir_all(&self.place.dir).map_err(|e| e.to_string())?;
        let mut result = Ok(());
        {
            let mut saved = lock(&self.saved);
            for (style, from) in ready {
                match self.add_font(style, &from) {
                    Ok(file) => {
                        saved.leftovers.remove(&file.path);
                        saved.fonts.entry(id.into()).or_default().push(file);
                    }
                    Err(e) => {
                        result = Err(say!("e_font_install", name = f.name, error = e));
                        break;
                    }
                }
            }
            self.save(&saved)?;
        }
        system::fonts_changed();
        self.trim_cache();
        result.map(|()| self.font_status(f))
    }

    fn add_font(&self, style: &Style, from: &Path) -> Result<FontFile, String> {
        // Aynı adda başka bir dosya varsa üzerine yazılmaz.
        let names = std::iter::once(format!("{}.ttf", style.6)).chain((1..100).map(|n| format!("{}_{n}.ttf", style.6)));
        let path = names.map(|n| self.place.dir.join(n)).find(|p| !p.exists()).ok_or("no free file name")?;
        fs::copy(from, &path).map_err(|e| e.to_string())?;
        if let Err(e) = system::add_font(&self.place.key, &style.5, &path) {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        Ok(FontFile { name: style.5.clone(), path })
    }

    pub fn remove_font(&self, id: &str) -> Result<Value, String> {
        let f = family(id)?;
        let _busy = self.begin(&format!("fonts/{id}"))?;
        {
            let mut saved = lock(&self.saved);
            let files = saved.fonts.remove(id).ok_or_else(|| say!("e_font_foreign"))?;
            let mut kept = Vec::new();
            for file in files {
                match system::remove_font(&self.place.key, &file.name, &file.path) {
                    Ok(()) => {
                        if fs::remove_file(&file.path).is_err() && file.path.exists() {
                            saved.leftovers.insert(file.path);
                        }
                    }
                    Err(e) => kept.push((file, e)),
                }
            }
            let error = kept.first().map(|(_, e)| e.clone());
            if !kept.is_empty() {
                saved.fonts.insert(id.into(), kept.into_iter().map(|k| k.0).collect());
            }
            self.save(&saved)?;
            if let Some(e) = error {
                return Err(say!("e_font_remove", name = f.name, error = e));
            }
        }
        system::fonts_changed();
        Ok(self.font_status(f))
    }

    /// Kurulu fontların tam adları, küçük harfle.
    fn registered(&self) -> BTreeSet<String> {
        system::font_names(&self.place.key).iter().flat_map(|n| font_names_of(n)).collect()
    }

    /// Geçen seferden silinemeyen font dosyalarını siler.
    fn sweep(&self) {
        let mut saved = lock(&self.saved);
        if saved.leftovers.is_empty() {
            return;
        }
        let used: BTreeSet<_> = saved.fonts.values().flatten().map(|f| f.path.clone()).collect();
        let dir = self.place.dir.clone();
        saved.leftovers.retain(|p| p.starts_with(&dir) && !used.contains(p) && fs::remove_file(p).is_err() && p.exists());
        if let Err(e) = self.save(&saved) {
            eprintln!("{e}");
        }
    }

    /// Önbellek sınırı aşarsa en eski dosyaları siler.
    fn trim_cache(&self) {
        let Ok(entries) = fs::read_dir(self.cache.join("fonts")) else { return };
        let mut files: Vec<_> = entries.flatten().filter_map(|e| e.metadata().ok().map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len(), e.path()))).collect();
        let mut size: u64 = files.iter().map(|f| f.1).sum();
        files.sort();
        for (_, len, path) in files {
            if size <= CACHE_LIMIT {
                break;
            }
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            if !lock(&self.fetching).contains(name.trim_end_matches(".ttf")) && fs::remove_file(&path).is_ok() {
                size -= len;
            }
        }
    }

    fn need_space(&self, size: u64) -> Result<(), String> {
        match system::disk_space(&self.root).filter(|d| d.0 < size + DISK_RESERVE) {
            Some((free, _)) => Err(say!("e_disk_full", need = size + DISK_RESERVE, free = free)),
            None => Ok(()),
        }
    }

    // ---- Dokular, HDRI'lar, modeller ----------------------------------------

    fn read(&self, url: &str, limit: u64) -> Result<Vec<u8>, String> {
        let body = self.agent.get(url).call().map_err(|e| say!("e_shelf_online", error = e.to_string()))?.into_body();
        body.into_with_config().limit(limit).read_to_vec().map_err(|e| say!("e_shelf_online", error = e.to_string()))
    }

    /// Türün listesi. İnternet yoksa eski kopya kullanılır.
    fn list(&self, kind: &str) -> Result<Arc<BTreeMap<String, Value>>, String> {
        if !KINDS.iter().any(|k| k.0 == kind) {
            return Err(say!("e_shelf_missing"));
        }
        let path = self.cache.join(format!("{kind}.json"));
        let fresh = fs::metadata(&path).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a < LIST_AGE));
        if let Some(list) = lock(&self.lists).get(kind).filter(|_| fresh) {
            return Ok(list.clone());
        }
        let parse = |data: &[u8]| serde_json::from_slice::<BTreeMap<String, Value>>(data).ok().filter(|l| !l.is_empty());
        let old = || fs::read(&path).ok().and_then(|d| parse(&d));
        let list = match fresh.then(old).flatten() {
            Some(list) => list,
            None => match self.read(&format!("{API}/assets?type={kind}"), 64 << 20).map(|d| (parse(&d), d)) {
                Ok((Some(list), data)) => {
                    let _ = fs::create_dir_all(&self.cache).and_then(|()| fs::write(&path, data));
                    list
                }
                Ok((None, _)) => old().ok_or_else(|| say!("e_shelf_answer"))?,
                Err(e) => old().ok_or(e)?,
            },
        };
        let list = Arc::new(list);
        lock(&self.lists).insert(kind.into(), list.clone());
        Ok(list)
    }

    pub fn assets(&self, kind: &str) -> Result<Value, String> {
        let list = self.list(kind)?;
        let saved = lock(&self.saved);
        let items: Vec<_> = list
            .iter()
            .filter(|(id, _)| safe_id(id))
            .map(|(id, v)| {
                let key = format!("{kind}/{id}");
                json!({
                    "id": id, "name": v["name"], "categories": categories(v), "tags": v["tags"],
                    "authors": v["authors"].as_object().map(|a| a.keys().collect::<Vec<_>>()).unwrap_or_default(),
                    "downloads": v["download_count"], "date": v["date_published"], "dimensions": v["dimensions"],
                    "page": asset_page(id), "favourite": saved.favourites.contains(&key), "copies": copies(saved.assets.get(&key)),
                })
            })
            .collect();
        Ok(json!(items))
    }

    /// Küçük resim (WebP ya da PNG).
    pub fn image(&self, kind: &str, id: &str, large: bool) -> Result<Vec<u8>, String> {
        let list = self.list(kind)?;
        let item = list.get(id).filter(|_| safe_id(id)).ok_or_else(|| say!("e_shelf_missing"))?;
        let path = self.cache.join("images").join(format!("{id}{}", if large { "-l" } else { "" }));
        if let Ok(data) = fs::read(&path) {
            return Ok(data);
        }
        let url = image_url(item["thumbnail_url"].as_str().unwrap_or_default(), id, large);
        let data = self.read(&url, 8 << 20)?;
        let tmp = path.with_extension(format!("{:?}.tmp", std::thread::current().id()));
        let _ = fs::create_dir_all(self.cache.join("images")).and_then(|()| fs::write(&tmp, &data)).and_then(|()| fs::rename(&tmp, &path));
        Ok(data)
    }

    fn choices(&self, kind: &str, id: &str) -> Result<Vec<Choice>, String> {
        if !safe_id(id) || !self.list(kind)?.contains_key(id) {
            return Err(say!("e_shelf_missing"));
        }
        let data = self.read(&format!("{API}/files/{id}"), 16 << 20)?;
        let tree: Value = serde_json::from_slice(&data).map_err(|_| say!("e_shelf_answer"))?;
        let list = choices(kind, &tree);
        if list.is_empty() {
            return Err(say!("e_shelf_answer"));
        }
        Ok(list)
    }

    /// İndirilebilecek çözünürlükler ve biçimler.
    pub fn options(&self, kind: &str, id: &str) -> Result<Value, String> {
        let list = self.choices(kind, id)?;
        Ok(json!(list.iter().map(|c| json!({ "resolution": c.resolution, "format": c.format, "size": c.size(), "files": c.files.len() })).collect::<Vec<_>>()))
    }

    pub fn download(&self, kind: &str, id: &str, resolution: &str, format: &str, progress: Progress) -> Result<Value, String> {
        let key = format!("{kind}/{id}");
        let busy = self.begin(&key)?;
        let choice = self.choices(kind, id)?.into_iter().find(|c| c.resolution == resolution && c.format == format).ok_or_else(|| say!("e_shelf_missing"))?;
        let total = choice.size();
        self.need_space(total)?;
        let group = KINDS.iter().find(|k| k.0 == kind).map(|k| k.1).unwrap_or_default();
        let copy = Copy {
            resolution: resolution.into(),
            format: format.into(),
            dir: format!("{group}/{id}_{resolution}_{format}"),
            files: choice.files.iter().map(|f| f.path.clone()).collect(),
        };
        let dir = self.root.join(&copy.dir);
        progress(0, total);
        let mut done = 0;
        let result = choice.files.iter().try_for_each(|file| {
            fetch_checked(&self.agent, file, &dir.join(&file.path), &busy.2, &mut |n| progress(done + n, total))?;
            done += file.size;
            Ok(())
        });
        if let Err(stop) = result {
            self.delete_copy(&copy);
            return Err(stopped(stop));
        }
        let mut saved = lock(&self.saved);
        let list = saved.assets.entry(key).or_default();
        list.retain(|c| c.dir != copy.dir);
        list.push(copy);
        let answer = copies(Some(list));
        self.save(&saved)?;
        Ok(answer)
    }

    pub fn remove_asset(&self, kind: &str, id: &str) -> Result<Value, String> {
        let key = format!("{kind}/{id}");
        let _busy = self.begin(&key)?;
        let list = lock(&self.saved).assets.get(&key).cloned().unwrap_or_default();
        let left: Vec<_> = list.into_iter().filter(|c| !self.delete_copy(c)).collect();
        let answer = copies(Some(&left));
        let mut saved = lock(&self.saved);
        let failed = !left.is_empty();
        if failed {
            saved.assets.insert(key, left);
        } else {
            saved.assets.remove(&key);
        }
        self.save(&saved)?;
        if failed {
            return Err(say!("e_shelf_open"));
        }
        Ok(answer)
    }

    /// Yalnızca buradan inen dosyaları siler; kullanıcının klasöre koyduğu başka bir şey kalır.
    fn delete_copy(&self, copy: &Copy) -> bool {
        if !is_inside(&copy.dir) {
            return true;
        }
        let dir = self.root.join(&copy.dir);
        let mut clean = true;
        let mut dirs = BTreeSet::from([dir.clone()]);
        for file in copy.files.iter().filter(|f| is_inside(f)) {
            let path = dir.join(file);
            let _ = fs::remove_file(download::part_path(&path));
            clean &= fs::remove_file(&path).is_ok() || !path.exists();
            dirs.extend(path.ancestors().skip(1).take_while(|p| p.starts_with(&dir)).map(Path::to_path_buf));
        }
        // İçtekiler önce; boş olmayan klasör kalır.
        for d in dirs.iter().rev() {
            let _ = fs::remove_dir(d);
        }
        clean
    }

    /// Açılacak klasör: fontlar, bir türün klasörü ya da inen bir öğenin son kopyası.
    pub fn folder(&self, key: &str) -> Result<PathBuf, String> {
        if key == "fonts" {
            return Ok(self.place.dir.clone());
        }
        let saved = lock(&self.saved);
        let copy = saved.assets.get(key).and_then(|c| c.last()).ok_or_else(|| say!("e_folder"))?;
        Ok(self.root.join(&copy.dir))
    }

    pub fn is_known_url(&self, url: &str) -> bool {
        if let Some(id) = url.strip_prefix(ASSET_PAGE) {
            return safe_id(id);
        }
        families().iter().any(|f| font_page(f) == url)
    }
}

// ---- Yardımcılar -----------------------------------------------------------

/// "Cambria & Cambria Math (TrueType)" -> "cambria", "cambria math"
fn font_names_of(value: &str) -> Vec<String> {
    let name = match value.rfind(" (") {
        Some(at) if value.ends_with(')') => &value[..at],
        _ => value,
    };
    name.split(" & ").map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty()).collect()
}

const ASSET_PAGE: &str = "https://polyhaven.com/a/";

fn asset_page(id: &str) -> String {
    format!("{ASSET_PAGE}{id}")
}

/// Adres ve klasör adında kullanılabilecek kimlik.
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() < 120 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// API'nin eski `categories` listesi ya da yeni `category` alanı.
fn categories(v: &Value) -> Vec<String> {
    let text = |v: &Value| v.as_str().map(str::to_string);
    match v["categories"].as_array().filter(|a| !a.is_empty()) {
        Some(list) => list.iter().filter_map(text).collect(),
        None => text(&v["category"]).map(|c| c.split('/').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()).unwrap_or_default(),
    }
}

fn image_url(given: &str, id: &str, large: bool) -> String {
    let base = given.split('?').next().filter(|u| u.starts_with(IMAGE_HOST)).map(str::to_string);
    let base = base.unwrap_or_else(|| format!("{IMAGE_HOST}asset_img/thumbs/{id}.png"));
    let side = if large { 720 } else { 300 };
    format!("{base}?width={side}&height={side}")
}

fn copies(list: Option<&Vec<Copy>>) -> Value {
    json!(list.into_iter().flatten().map(|c| json!({ "resolution": c.resolution, "format": c.format })).collect::<Vec<_>>())
}

#[derive(Debug, Clone, PartialEq)]
struct Part {
    path: String,
    url: String,
    size: u64,
    md5: String,
}

#[derive(Debug, PartialEq)]
struct Choice {
    resolution: String,
    format: String,
    files: Vec<Part>,
}

impl Choice {
    fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// API'deki dosya kaydı. Adres kendi sunucularında değilse ya da ad klasörün dışına çıkıyorsa `None`.
fn part(v: &Value, path: Option<&str>) -> Option<Part> {
    let url = v["url"].as_str().filter(|u| u.starts_with(FILE_HOST))?;
    let path = path.or_else(|| url.split('?').next()?.rsplit('/').next())?;
    let good = is_inside(path) && !path.contains(['\\', ':']);
    let md5 = v["md5"].as_str().filter(|m| m.len() == 32)?;
    good.then(|| Part { path: path.into(), url: url.into(), size: v["size"].as_u64().unwrap_or(0), md5: md5.to_lowercase() }).filter(|p| p.size > 0)
}

/// Dosya ve yanında inmesi gerekenler. Biri bile kullanılamıyorsa paket eksik olur; sunulmaz.
fn package(v: &Value) -> Option<Vec<Part>> {
    let mut files = vec![part(v, None)?];
    for (path, item) in v["include"].as_object().into_iter().flatten() {
        files.push(part(item, Some(path))?);
    }
    Some(files)
}

fn choices(kind: &str, tree: &Value) -> Vec<Choice> {
    let mut found: BTreeMap<(u32, usize), Choice> = BTreeMap::new();
    let mut add = |resolution: &str, order: usize, format: &str, files: Vec<Part>| {
        let Some(k) = resolution.strip_suffix('k').and_then(|n| n.parse().ok()) else { return };
        let choice = found.entry((k, order)).or_insert_with(|| Choice { resolution: resolution.into(), format: format.into(), files: vec![] });
        choice.files.extend(files);
    };
    let packages: &[&str] = match kind {
        "models" => &["fbx", "gltf", "blend"],
        "textures" => &["blend"],
        _ => &[],
    };
    for (order, name) in packages.iter().enumerate() {
        for (resolution, v) in tree[name].as_object().into_iter().flatten() {
            if let Some(files) = package(&v[name]) {
                add(resolution, order + 2, name, files);
            }
        }
    }
    match kind {
        "hdris" => {
            for (order, name) in ["hdr", "exr"].iter().enumerate() {
                for (resolution, v) in tree["hdri"].as_object().into_iter().flatten() {
                    if let Some(file) = part(&v[name], None) {
                        add(resolution, order, name, vec![file]);
                    }
                }
            }
        }
        "textures" => {
            // Aynı bilginin ikinci kopyaları (DirectX normali, birleşik harita) alınmaz.
            const SKIP: [&str; 7] = ["blend", "gltf", "mtlx", "usd", "fbx", "nor_dx", "arm"];
            for (order, format) in ["jpg", "png"].iter().enumerate() {
                for (_, map) in tree.as_object().into_iter().flatten().filter(|(k, _)| !SKIP.contains(&k.as_str())) {
                    for (resolution, v) in map.as_object().into_iter().flatten() {
                        if let Some(file) = part(&v[format], None) {
                            add(resolution, order, format, vec![file]);
                        }
                    }
                }
            }
        }
        _ => {}
    }
    found.into_values().collect()
}

/// Dosyayı indirir; boyutu ve MD5 özeti tutmadan son adını almaz. Kopan indirme kaldığı yerden sürer.
fn fetch_checked(agent: &ureq::Agent, file: &Part, dest: &Path, control: &Control, progress: &mut dyn FnMut(u64)) -> Result<(), Stop> {
    let open = |from: u64| agent.get(&file.url).header("Range", format!("bytes={from}-")).call().map_err(|e| download::Fault::Again(e.to_string()));
    for _ in 0..3 {
        match download::fetch_with::<Md5>(&open, dest, file.size, &file.md5, control, &mut *progress) {
            // Bozuk parça silindi: baştan bir daha.
            Err(Stop::Failed(e)) if e == say!("e_hash") => {}
            other => return other,
        }
    }
    Err(Stop::Failed(say!("e_shelf_broken", name = file.path)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;

    fn shelf(name: &str) -> Shelf {
        let root = crate::test_dir(name);
        fs::create_dir_all(root.join("Launcher/data")).unwrap();
        let place = Place { dir: root.join("Fonts"), key: format!(r"Software\StipplaStudioTest{}{name}", std::process::id()) };
        Shelf::at(&root, download::agent(), place)
    }

    /// İndirmeden denemek için önbelleğe doğru boyutta dosyalar koyar.
    fn fill(shelf: &Shelf, id: &str) {
        fs::create_dir_all(shelf.cache.join("fonts")).unwrap();
        for s in &family(id).unwrap().files {
            fs::write(shelf.cache.join("fonts").join(format!("{}.ttf", s.4)), vec![1; s.3 as usize]).unwrap();
        }
    }

    #[test]
    fn font_list_is_sound() {
        let list = families();
        assert!(list.len() > 1800, "{}", list.len());
        let (mut ids, mut names, mut files) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        for f in list {
            assert!(safe_id(&f.id) && ids.insert(&f.id), "{}", f.id);
            assert!(["OFL-1.1", "Apache-2.0", "UFL-1.0"].contains(&f.license.as_str()), "{}", f.name);
            assert!(["sans", "serif", "display", "hand", "mono"].contains(&f.kind.as_str()));
            assert!(!f.files.is_empty(), "{}", f.name);
            for s in &f.files {
                assert!(s.2.ends_with(".ttf") && !s.2.contains("..") && s.3 > 0 && s.4.len() == 64, "{}", s.5);
                assert!(names.insert(s.5.to_lowercase()), "{}", s.5);
                assert!(files.insert(s.6.to_lowercase()) && !s.6.contains(['/', '\\', ':']), "{}", s.6);
            }
        }
    }

    #[test]
    fn broken_downloads_go_on_and_are_checked() {
        let data: Vec<u8> = (0..900_000u32).map(|i| (i % 249) as u8).collect();
        let dest = crate::test_dir("shelf-resume").join("a/f.bin");
        let url = download::tests::serve(data.clone(), 250_000, true);
        let file = |md5: String| Part { path: "a/f.bin".into(), url: url.clone(), size: data.len() as u64, md5 };
        let get = |file: &Part, seen: &mut Vec<u64>| fetch_checked(&download::tests::plain_agent(), file, &dest, &Control::default(), &mut |n| seen.push(n));
        let mut seen = Vec::new();
        get(&file(format!("{:x}", Md5::digest(&data))), &mut seen).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
        // Dört bağlantı, ama hiç geri gitmeden.
        assert!(seen.is_sorted());
        fs::remove_file(&dest).unwrap();
        assert_eq!(get(&file("0".repeat(32)), &mut seen), Err(Stop::Failed(say!("e_shelf_broken", name = "a/f.bin"))));
        assert!(!dest.exists() && !download::part_path(&dest).exists());
    }

    #[test]
    fn registry_names_are_understood() {
        assert_eq!(font_names_of("Cambria & Cambria Math (TrueType)"), ["cambria", "cambria math"]);
        assert_eq!(font_names_of("Rubik Light (TrueType)"), ["rubik light"]);
        assert_eq!(font_names_of("Marlett"), ["marlett"]);
    }

    #[test]
    fn favourites_survive_restart() {
        let s = shelf("shelf-fav");
        s.favourite("fonts/rubik", true).unwrap();
        s.favourite("fonts/jost", true).unwrap();
        s.favourite("fonts/jost", false).unwrap();
        let again: Saved = crate::core::read_json(&s.data);
        assert_eq!(again.favourites, BTreeSet::from(["fonts/rubik".to_string()]));
    }

    #[cfg(windows)]
    #[test]
    fn font_round_trip() {
        let s = shelf("shelf-font");
        let key = s.place.key.clone();
        let f = family("abel").unwrap();
        fill(&s, "abel");
        // Aynı adda yabancı bir dosya korunmalı.
        fs::create_dir_all(&s.place.dir).unwrap();
        let foreign = s.place.dir.join(format!("{}.ttf", f.files[0].6));
        fs::write(&foreign, "mine").unwrap();
        assert_eq!(s.remove_font("abel"), Err(say!("e_font_foreign")));
        // Sahte dosya gerçek bir font değildir: Windows onu reddeder ve geriye bir şey kalmaz.
        assert!(s.install_font("abel", &|_, _| {}).is_err());
        assert_eq!(fs::read_dir(&s.place.dir).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(&foreign).unwrap(), "mine");
        assert_eq!(system::font_paths(&key), Vec::<String>::new());
        assert!(!s.is_busy());
        let _ = system::delete_test_key(&key);
    }

    /// İnternet ister ve bu oturuma kısa süreliğine gerçek bir font ekler.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn real_font_round_trip() {
        let s = shelf("shelf-real");
        let id = "zcool-kuaile";
        let before = s.font_status(family(id).unwrap());
        assert_eq!(before["status"], "none");
        let after = s.install_font(id, &|_, _| {}).unwrap();
        assert_eq!((after["status"].as_str(), after["ours"].as_bool()), (Some("all"), Some(true)));
        assert_eq!(fs::read_dir(&s.place.dir).unwrap().count(), 1);
        let gone = s.remove_font(id).unwrap();
        assert_eq!((gone["status"].as_str(), gone["ours"].as_bool()), (Some("none"), Some(false)));
        assert_eq!(fs::read_dir(&s.place.dir).unwrap().count(), 0);
        let _ = system::delete_test_key(&s.place.key);
    }

    fn file(path: &str) -> Value {
        json!({ "url": format!("https://dl.polyhaven.org/file/ph-assets/{path}"), "size": 10, "md5": "a".repeat(32) })
    }

    #[test]
    fn texture_choices_collect_the_maps() {
        let maps = |n: &str| json!({ "1k": { "jpg": file(&format!("{n}_1k.jpg")), "png": file(&format!("{n}_1k.png")) }, "16k": { "jpg": file(&format!("{n}_16k.jpg")) } });
        let mut blend = file("wood_1k.blend");
        blend["include"] = json!({ "textures/diff.jpg": file("diff.jpg") });
        let tree = json!({ "Diffuse": maps("diff"), "nor_gl": maps("nor_gl"), "nor_dx": maps("nor_dx"), "arm": maps("arm"), "blend": { "1k": { "blend": blend } } });
        let list = choices("textures", &tree);
        let shown: Vec<_> = list.iter().map(|c| (c.resolution.as_str(), c.format.as_str(), c.files.len())).collect();
        assert_eq!(shown, [("1k", "jpg", 2), ("1k", "png", 2), ("1k", "blend", 2), ("16k", "jpg", 2)]);
        assert_eq!(list[2].files[1].path, "textures/diff.jpg");
    }

    #[test]
    fn choices_stay_inside_the_folder_and_the_host() {
        for (path, url) in [("../x.jpg", "a.jpg"), ("C:/x.jpg", "a.jpg"), ("t/..\\x.jpg", "a.jpg")] {
            let mut fbx = file("m.fbx");
            fbx["include"] = json!({ path: file(url) });
            assert!(choices("models", &json!({ "fbx": { "1k": { "fbx": fbx } } })).is_empty(), "{path}");
        }
        let mut other = file("a.hdr");
        other["url"] = json!("https://example.com/a.hdr");
        assert!(choices("hdris", &json!({ "hdri": { "1k": { "hdr": other } } })).is_empty());
        assert_eq!(choices("hdris", &json!({ "hdri": { "2k": { "hdr": file("a_2k.hdr"), "exr": file("a_2k.exr") } } })).len(), 2);
        assert!(!safe_id("../a") && !safe_id("a/b") && safe_id("Chair_01"));
    }

    #[test]
    fn removing_keeps_foreign_files() {
        let s = shelf("shelf-asset");
        let copy = Copy { resolution: "1k".into(), format: "fbx".into(), dir: "Models/chair_1k_fbx".into(), files: vec!["chair.fbx".into(), "textures/a.jpg".into()] };
        let dir = s.root.join(&copy.dir);
        fs::create_dir_all(dir.join("textures")).unwrap();
        for f in ["chair.fbx", "textures/a.jpg", "notes.txt"] {
            fs::write(dir.join(f), "x").unwrap();
        }
        lock(&s.saved).assets.insert("models/chair".into(), vec![copy]);
        assert_eq!(s.folder("models/chair").unwrap(), dir);
        assert_eq!(s.remove_asset("models", "chair").unwrap(), json!([]));
        assert!(dir.join("notes.txt").is_file() && !dir.join("textures").exists() && !dir.join("chair.fbx").exists());
        assert!(s.folder("models/chair").is_err());
    }

    #[test]
    fn image_addresses_stay_on_the_host() {
        assert_eq!(image_url("https://cdn.polyhaven.com/asset_img/thumbs/a.png?width=256&height=256", "a", false), "https://cdn.polyhaven.com/asset_img/thumbs/a.png?width=300&height=300");
        assert_eq!(image_url("https://example.com/a.png", "a", true), "https://cdn.polyhaven.com/asset_img/thumbs/a.png?width=720&height=720");
    }

    #[test]
    fn one_job_per_item() {
        let s = shelf("shelf-busy");
        let job = s.begin("fonts/rubik").unwrap();
        assert!(s.begin("fonts/rubik").is_err() && s.begin("fonts/jost").is_ok());
        s.cancel("fonts/rubik");
        assert_eq!(job.2.check(), Err(Stop::Cancelled));
        drop(job);
        assert!(!s.is_busy());
    }

    /// İnternet ister.
    #[test]
    #[ignore]
    fn font_file_downloads_and_verifies() {
        let s = shelf("shelf-net");
        let data = s.font_bytes("abel", 0).unwrap();
        assert_eq!(data.len() as u64, family("abel").unwrap().files[0].3);
    }

    /// İnternet ister: her türden bir öğeyi en küçük boyda indirip siler.
    #[test]
    #[ignore]
    fn assets_download_online() {
        let s = shelf("shelf-online");
        for (kind, format) in [("textures", "jpg"), ("hdris", "hdr"), ("models", "fbx")] {
            let list = s.assets(kind).unwrap();
            let list = list.as_array().unwrap();
            assert!(list.len() > 100, "{kind}: {}", list.len());
            let id = list[0]["id"].as_str().unwrap();
            println!("{kind} {} {}", list.len(), list[0]);
            assert!(s.image(kind, id, false).unwrap().len() > 1000);
            println!("{}", s.options(kind, id).unwrap());
            let copies = s.download(kind, id, "1k", format, &|_, _| {}).unwrap();
            assert_eq!(copies.as_array().unwrap().len(), 1);
            assert!(s.folder(&format!("{kind}/{id}")).unwrap().is_dir());
            assert_eq!(s.remove_asset(kind, id).unwrap(), json!([]));
        }
    }
}
