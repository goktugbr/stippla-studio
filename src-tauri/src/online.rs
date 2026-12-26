//! İnternetteki kaynak: her uygulamanın kendi GitHub deposundaki son yayını. Yayında kurulum dosyasının
//! yanında küçük bir bilgi dosyası durur; dosya adresi, boyutu ve SHA-256 değeri oradan okunur.
//! Yalnızca https ve GitHub'ın kendi adresleri açılır, yönlendirmeler de tek tek denetlenir.
//! İsteklerde hesap, anahtar ya da bilgisayara ait bir bilgi yoktur.

use crate::download::{self, Control, Fault, Stop};
use crate::i18n::say;
use crate::packages::{Package, Source};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use ureq::http::{Response, Uri};

pub const INFO: &str = "stippla-package.json";
const OWNER: &str = "goktugbr";
const SCHEMA: u64 = 1;
/// Bilgi dosyası birkaç yüz bayttır.
const INFO_LIMIT: u64 = 16 * 1024;
/// GitHub'ın bir yayın dosyası için sınırı.
const SIZE_LIMIT: u64 = 2 * 1024 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

/// Yayını aranabilecek uygulamalar. Depo ve dosya adı buradan türetilir; katalog dosyaları değiştiremez.
const RELEASES: [(&str, &str, &str); 7] = [
    ("folio", "Stippla Folio", "-setup.exe"),
    ("retouch", "Stippla Retouch", ".zip"),
    ("trace", "Stippla Trace", "-setup.exe"),
    ("matter", "Stippla Matter", "-setup.exe"),
    ("vertex", "Stippla Vertex", "-setup.exe"),
    ("spread", "Stippla Spread", "-setup.exe"),
    ("studio", "Stippla Studio", "-setup.exe"),
];

#[derive(Clone, Copy)]
struct Release {
    id: &'static str,
    product: &'static str,
    ending: &'static str,
}

impl Release {
    fn of(id: &str) -> Option<Self> {
        RELEASES.iter().find(|r| r.0 == id).map(|&(id, product, ending)| Self { id, product, ending })
    }

    fn repo(self) -> String {
        self.product.to_lowercase().replace(' ', "-")
    }

    fn file(self) -> String {
        format!("{}{}", self.product.replace(' ', "-"), self.ending)
    }

    fn info_url(self) -> String {
        format!("https://github.com/{OWNER}/{}/releases/latest/download/{INFO}", self.repo())
    }
}

/// Uygulama neden indirilemiyor?
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "why", content = "error")]
pub enum Miss {
    /// Yayını yok (404).
    Missing,
    /// İnternet yok ya da sunucuya ulaşılamadı.
    Offline,
    /// Bilgi dosyası ya da adresi denetimden geçmedi.
    Refused(String),
}

impl Miss {
    pub fn message(&self) -> String {
        match self {
            Miss::Missing => say!("e_online_missing"),
            Miss::Offline => say!("e_online_offline"),
            Miss::Refused(e) => e.clone(),
        }
    }
}

#[derive(Deserialize)]
struct Info {
    schema: u64,
    id: String,
    product: String,
    version: String,
    #[serde(default)]
    build: u64,
    file: String,
    size: u64,
    sha256: String,
    url: String,
}

/// Adres bu uygulamanın kendi yayınlarından mı ya da GitHub'ın dosya sunucusundan mı?
fn allowed(url: &str, repo: &str) -> bool {
    let Ok(uri) = url.parse::<Uri>() else { return false };
    // `authority` kullanıcı adı ve bağlantı noktası da içerir; ikisi de olmamalı.
    let (Some("https"), Some(host)) = (uri.scheme_str(), uri.authority().map(|a| a.as_str().to_ascii_lowercase())) else { return false };
    let own = uri.path().starts_with(&format!("/{OWNER}/{repo}/releases/")) && !uri.path().contains("..") && !uri.path().contains('%');
    let store = host.strip_suffix(".githubusercontent.com").is_some_and(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.'));
    (host == "github.com" && own) || store
}

/// `.../releases/download/<etiket>/<dosya>`: belirli bir yayın. "latest" adresi dosya ile özeti ayrı sürümlerden getirebilirdi.
fn is_fixed(url: &str, release: Release) -> bool {
    let rest = url.strip_prefix(&format!("https://github.com/{OWNER}/{}/releases/download/", release.repo()));
    let Some((tag, file)) = rest.and_then(|r| r.split_once('/')) else { return false };
    let sound = |c: char| c.is_ascii_alphanumeric() || "._-+".contains(c);
    file == release.file() && tag.len() <= 80 && tag.starts_with(|c: char| c.is_ascii_alphanumeric()) && tag.chars().all(sound) && !tag.contains("..")
}

fn is_version(v: &str) -> bool {
    let parts: Vec<_> = v.split('.').collect();
    (2..=5).contains(&parts.len()) && parts.iter().all(|p| (1..=9).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit()))
}

/// Bilgi dosyasının bütün alanlarını denetler.
fn read(text: &str, release: Release) -> Result<Package, String> {
    let info: Info = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| say!("e_online_info"))?;
    if info.schema != SCHEMA {
        return Err(say!("e_index_schema"));
    }
    let hash = info.sha256.len() == 64 && info.sha256.chars().all(|c| c.is_ascii_hexdigit());
    let same = info.id == release.id && info.product == release.product && info.file == release.file();
    if !same || !hash || !is_version(&info.version) || info.size == 0 || info.size > SIZE_LIMIT {
        return Err(say!("e_online_info"));
    }
    if !is_fixed(&info.url, release) {
        return Err(say!("e_online_address"));
    }
    let version = if info.build > 0 { format!("{}+{}", info.version, info.build) } else { info.version };
    Ok(Package { id: info.id, version, name: info.file, size: info.size, sha256: info.sha256.to_lowercase(), source: Source::Online(info.url) })
}

/// GitHub'a giden yol. Adres denetimleri burada, her istekten ve her yönlendirmeden önce yapılır.
#[derive(Clone)]
pub struct Net {
    agent: ureq::Agent,
    /// Testte denetimden geçen `https://sunucu/yol` isteği bu yerel sunucuya `/sunucu/yol` olarak gider. Normal derlemede yoktur.
    #[cfg(any(test, feature = "fake-github"))]
    pub via: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

impl Net {
    #[cfg(not(any(test, feature = "fake-github")))]
    pub fn new(agent: ureq::Agent) -> Self {
        Self { agent }
    }

    /// Yalnız deneme derlemesi (`make-setup.ps1 -FakeGitHub`): yayınlar STIPPLA_FAKE_GITHUB adresindeki yerel sunucudan,
    /// adres verilmemişse her zamanki gibi GitHub'dan gelir.
    #[cfg(all(feature = "fake-github", not(test)))]
    pub fn new(agent: ureq::Agent) -> Self {
        let local = std::env::var("STIPPLA_FAKE_GITHUB").ok();
        let agent = if local.is_some() { ureq::Agent::config_builder().proxy(None).build().into() } else { agent };
        Self { agent, via: std::sync::Arc::new(std::sync::Mutex::new(local)) }
    }

    /// Testler internete çıkmaz: yerel sunucu verilmemişse bağlantı yoktur.
    #[cfg(test)]
    pub fn new(_: ureq::Agent) -> Self {
        Self { agent: ureq::Agent::config_builder().proxy(None).build().into(), via: Default::default() }
    }

    fn call(&self, url: &str, range: Option<u64>) -> Result<Response<ureq::Body>, Miss> {
        #[cfg(any(test, feature = "fake-github"))]
        let url = &match self.via.lock().unwrap().as_ref() {
            Some(local) => format!("{local}/{}", url.strip_prefix("https://").expect("only https gets here")),
            None if cfg!(test) => return Err(Miss::Offline),
            None => url.to_string(),
        };
        let mut request = self.agent.get(url);
        if let Some(from) = range {
            request = request.header("Range", format!("bytes={from}-"));
        }
        request.config().max_redirects(0).max_redirects_will_error(false).build().call().map_err(|e| match e {
            ureq::Error::StatusCode(404 | 410) => Miss::Missing,
            ureq::Error::StatusCode(code) => Miss::Refused(say!("e_online_status", code = code)),
            ureq::Error::RequireHttpsOnly(_) => Miss::Refused(say!("e_online_address")),
            ureq::Error::Tls(_) | ureq::Error::Rustls(_) | ureq::Error::Protocol(_) | ureq::Error::Http(_) => Miss::Refused(say!("e_download", error = e.to_string())),
            _ => Miss::Offline,
        })
    }

    fn get(&self, url: &str, repo: &str, range: Option<u64>) -> Result<Response<ureq::Body>, Miss> {
        let refused = || Miss::Refused(say!("e_online_address"));
        let mut url = url.to_string();
        for _ in 0..=MAX_REDIRECTS {
            if !allowed(&url, repo) {
                return Err(refused());
            }
            let response = self.call(&url, range)?;
            if !response.status().is_redirection() {
                return Ok(response);
            }
            // GitHub tam adres gönderir; göreli olanı aynı sunucuda ararız.
            let to = response.headers().get("location").and_then(|l| l.to_str().ok()).ok_or_else(refused)?;
            url = match to.strip_prefix('/') {
                Some(path) if !path.starts_with('/') => format!("https://{}/{path}", url.parse::<Uri>().ok().and_then(|u| u.host().map(str::to_string)).ok_or_else(refused)?),
                _ => to.to_string(),
            };
        }
        Err(refused())
    }

    /// Bir uygulamanın son yayınının bilgi dosyası.
    fn look_up(&self, release: Release) -> Result<(Package, String), Miss> {
        let response = self.get(&release.info_url(), &release.repo(), None)?;
        let mut text = String::new();
        response.into_body().into_reader().take(INFO_LIMIT + 1).read_to_string(&mut text).map_err(|e| match e.kind() {
            std::io::ErrorKind::InvalidData => Miss::Refused(say!("e_online_info")),
            _ => Miss::Offline,
        })?;
        if text.len() as u64 > INFO_LIMIT {
            return Err(Miss::Refused(say!("e_online_info")));
        }
        read(&text, release).map(|p| (p, text)).map_err(Miss::Refused)
    }

    /// Kurulum dosyasını indirir; boyutu ve özeti tutmadan `dest` adını almaz.
    pub fn fetch(&self, package: &Package, url: &str, dest: &Path, control: &Control, progress: impl FnMut(u64)) -> Result<(), Stop> {
        let release = Release::of(&package.id).filter(|r| is_fixed(url, *r)).ok_or_else(|| Stop::Failed(say!("e_online_address")))?;
        let (net, repo, url) = (self.clone(), release.repo(), url.to_string());
        let open = move |from: u64| {
            net.get(&url, &repo, Some(from)).map_err(|m| match m {
                Miss::Offline => Fault::Again(m.message()),
                Miss::Missing => Fault::Final(say!("e_online_file")),
                _ => Fault::Final(m.message()),
            })
        };
        download::fetch_with::<sha2::Sha256>(std::sync::Arc::new(open), dest, package.size, &package.sha256, control, progress)
    }
}

/// Son bakışta bulunanlar. `data/online.json` dosyasında durur; okunurken bilgi dosyaları yeniden denetlenir.
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Online {
    /// Kendiliğinden bakışın sıradaki zamanı buna göre hesaplanır.
    #[serde(default)]
    pub checked: u64,
    #[serde(default)]
    texts: BTreeMap<String, String>,
    #[serde(default)]
    missing: BTreeMap<String, Miss>,
    #[serde(skip)]
    found: BTreeMap<String, Package>,
}

pub const DAY: u64 = 24 * 60 * 60;
/// Bağlantı kurulamadıysa bu kadar sonra yeniden denenir.
const RETRY: u64 = 10 * 60;
/// Eksik yanıt kesin değildir (yeni yayın bir dakika kadar 404 verir): pencere açıkken ve gizliyken yeniden sorma aralığı.
const SOON: u64 = 5 * 60;
const HOUR: u64 = 60 * 60;

impl Online {
    pub fn load(value: Value) -> Self {
        let mut online: Self = serde_json::from_value(value).unwrap_or_default();
        online.found = online.texts.iter().filter_map(|(id, text)| Some((id.clone(), read(text, Release::of(id)?).ok()?))).collect();
        online
    }

    /// Kendiliğinden bakma zamanı geldi mi? Her yayın bulunduysa günde bir kez, yoksa daha erken.
    pub fn is_due(&self, now: u64, open: bool) -> bool {
        let wait = match () {
            _ if self.missing.is_empty() => DAY,
            _ if self.missing.values().any(|m| *m == Miss::Offline) => RETRY,
            _ if open => SOON,
            _ => HOUR,
        };
        // Saati geri alınmış bilgisayar sonsuza dek beklemesin.
        now < self.checked || now - self.checked >= wait
    }

    pub fn find(&self, id: &str) -> Option<&Package> {
        self.found.get(id)
    }

    /// En az bir yayının bulunduğu son bakış.
    pub fn looked(&self) -> u64 {
        if self.found.is_empty() { 0 } else { self.checked }
    }

    /// Bakılıp bulunamadıysa nedeni.
    pub fn miss(&self, id: &str) -> Option<&Miss> {
        self.missing.get(id)
    }

    /// Bütün uygulamalara aynı anda bakar.
    pub fn refresh(&self, net: &Net, now: u64) -> Self {
        let mut next = Self { checked: now, ..Self::default() };
        let results = std::thread::scope(|s| {
            let jobs: Vec<_> = RELEASES.iter().filter_map(|r| Release::of(r.0)).map(|r| (r, s.spawn(move || net.look_up(r)))).collect();
            jobs.into_iter().map(|(r, j)| (r, j.join().unwrap_or(Err(Miss::Offline)))).collect::<Vec<_>>()
        });
        for (release, result) in results {
            let id = release.id.to_string();
            match result {
                Ok((package, text)) => {
                    next.texts.insert(id.clone(), text);
                    next.found.insert(id, package);
                }
                Err(miss) => {
                    // Bilinen yayın bir eksik yanıtla unutulmaz; dosya gerçekten kalktıysa indirme bunu söyler.
                    if let (Some(p), Some(t)) = (self.found.get(&id), self.texts.get(&id)) {
                        next.found.insert(id.clone(), p.clone());
                        next.texts.insert(id.clone(), t.clone());
                    }
                    next.missing.insert(id, miss);
                }
            }
        }
        next
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::packages;
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    pub const FILE_URL: &str = "https://github.com/goktugbr/stippla-trace/releases/download/v1.2/Stippla-Trace-setup.exe";
    const STORE: &str = "https://release-assets.githubusercontent.com/x/1?sig=a%2Fb";

    #[derive(Clone)]
    pub enum Answer {
        Data(Vec<u8>),
        To(String),
        Code(u16),
        /// Her bağlantıda en çok bu kadar bayt gönderip kapatır; ikinci değer kalan bağlantı sayısı, sonra hiç göndermez.
        Cut(Vec<u8>, usize, usize),
        /// Bu kadar bayt gönderip susar, bağlantıyı kapatmaz.
        Stall(Vec<u8>, usize),
    }

    type Pages = Arc<Mutex<BTreeMap<String, Answer>>>;

    /// GitHub'ın yerine geçen yerel sunucu ve gelen istekler (yol, başlıklar).
    pub struct Fake {
        pub address: String,
        pub pages: Pages,
        pub seen: Arc<Mutex<Vec<(String, String)>>>,
    }

    impl Fake {
        pub fn new() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let fake = Self { address: format!("http://{}", listener.local_addr().unwrap()), pages: Pages::default(), seen: Default::default() };
            let (pages, seen) = (fake.pages.clone(), fake.seen.clone());
            std::thread::spawn(move || {
                let mut open = Vec::new();
                for mut stream in listener.incoming().flatten() {
                    let (mut path, mut from, mut headers) = (String::new(), 0, String::new());
                    for line in BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok) {
                        if line.is_empty() {
                            break;
                        }
                        if path.is_empty() {
                            path = line.split(' ').nth(1).unwrap_or_default().to_string();
                            continue;
                        }
                        let line = line.to_lowercase();
                        if let Some(r) = line.strip_prefix("range: bytes=") {
                            from = r.trim_end_matches('-').parse().unwrap();
                        }
                        headers += &format!("{line}\n");
                    }
                    let url = format!("https:/{path}");
                    seen.lock().unwrap().push((url.clone(), headers));
                    let mut pages = pages.lock().unwrap();
                    if let Some(Answer::Stall(..)) = pages.get(&url) {
                        open.extend(stream.try_clone());
                    }
                    let (status, extra, data, most) = match pages.get_mut(&url) {
                        None => ("404 Not Found".to_string(), String::new(), vec![], 0),
                        Some(Answer::Code(c)) => (format!("{c} X"), String::new(), vec![], 0),
                        Some(Answer::To(to)) => ("302 Found".into(), format!("Location: {to}\r\n"), vec![], 0),
                        Some(Answer::Stall(d, most)) => ("206 Partial Content".into(), String::new(), d.clone(), *most),
                        Some(Answer::Data(d)) => ("206 Partial Content".into(), String::new(), d[from.min(d.len())..].to_vec(), usize::MAX),
                        Some(Answer::Cut(d, most, left)) => {
                            let most = if *left > 0 { *most } else { 0 };
                            *left = left.saturating_sub(1);
                            ("206 Partial Content".into(), String::new(), d[from.min(d.len())..].to_vec(), most)
                        }
                    };
                    let _ = write!(stream, "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n", data.len());
                    let _ = stream.write_all(&data[..data.len().min(most)]);
                }
            });
            fake
        }

        pub fn put(&self, url: &str, answer: Answer) {
            self.pages.lock().unwrap().insert(url.into(), answer);
        }

        /// Gerçek GitHub gibi: bilgi dosyası "latest" adresinden belirli yayına, oradan dosya sunucusuna yönlenir.
        pub fn release(&self, id: &str, info: &Value) {
            let release = Release::of(id).unwrap();
            let fixed = format!("https://github.com/{OWNER}/{}/releases/download/v1.2/{INFO}", release.repo());
            let store = format!("https://objects.githubusercontent.com/{id}.json");
            self.put(&release.info_url(), Answer::To(fixed.clone()));
            self.put(&fixed, Answer::To(store.clone()));
            self.put(&store, Answer::Data(info.to_string().into_bytes()));
        }

        fn net(&self) -> Net {
            let net = Net::new(download::agent());
            *net.via.lock().unwrap() = Some(self.address.clone());
            net
        }
    }

    pub fn info(data: &[u8]) -> Value {
        json!({ "schema": 1, "id": "trace", "product": "Stippla Trace", "version": "1.2", "build": 3, "file": "Stippla-Trace-setup.exe",
            "size": data.len(), "sha256": format!("{:x}", Sha256::digest(data)), "url": FILE_URL })
    }

    fn trace() -> Release {
        Release::of("trace").unwrap()
    }

    fn package(data: &[u8]) -> Package {
        read(&info(data).to_string(), trace()).unwrap()
    }

    /// (sonuç, dosya oluştu mu, yarım dosya kaldı mı)
    fn fetched(name: &str, fake: &Fake, package: &Package, control: &Control) -> (Result<(), Stop>, bool, bool) {
        let dest = crate::test_dir(name).join("out/setup.exe");
        let result = packages::collect(&fake.net(), package, &dest, control, |_| {});
        (result, dest.exists(), download::part_path(&dest).exists())
    }

    fn failed(key: &str) -> Result<(), Stop> {
        Err(Stop::Failed(json!({ "t": key }).to_string()))
    }

    #[test]
    fn the_latest_release_is_found_and_downloaded() {
        let fake = Fake::new();
        fake.release("trace", &info(b"the setup"));
        let (found, _) = fake.net().look_up(trace()).unwrap();
        assert_eq!((found.version.as_str(), found.name.as_str(), found.size), ("1.2+3", "Stippla-Trace-setup.exe", 9));
        fake.put(FILE_URL, Answer::To(STORE.into()));
        fake.put(STORE, Answer::Data(b"the setup".to_vec()));
        assert_eq!(fetched("online-ok", &fake, &found, &Control::default()), (Ok(()), true, false));
        // İsteklerde yalnızca sıradan başlıklar vardır.
        for (_, headers) in fake.seen.lock().unwrap().iter() {
            for line in headers.lines() {
                let (name, value) = line.split_once(':').unwrap();
                assert!(["host", "user-agent", "accept", "accept-encoding", "range", "connection"].contains(&name), "{line}");
                assert!(name != "user-agent" || !value.contains(char::is_whitespace) || value.trim().starts_with("ureq/"), "{line}");
            }
        }
    }

    #[test]
    fn wrong_hash_or_size_is_never_kept() {
        let fake = Fake::new();
        fake.put(FILE_URL, Answer::Data(b"bad setup".to_vec()));
        assert_eq!(fetched("online-hash", &fake, &package(b"the setup"), &Control::default()), (failed("e_hash"), false, false));
        fake.put(FILE_URL, Answer::Data(b"the setup and more".to_vec()));
        let (result, there, _) = fetched("online-long", &fake, &package(b"the setup"), &Control::default());
        assert!(matches!(result, Err(Stop::Failed(_))) && !there);
    }

    #[test]
    fn only_the_apps_own_releases_are_opened() {
        let ok = |url: &str| allowed(url, "stippla-trace");
        assert!(ok(FILE_URL) && ok(STORE) && ok(&trace().info_url()));
        for url in [
            "http://github.com/goktugbr/stippla-trace/releases/download/v1/a.exe",
            "https://github.com/goktugbr/stippla-folio/releases/download/v1/a.exe",
            "https://github.com/other/stippla-trace/releases/download/v1/a.exe",
            "https://github.com/goktugbr/stippla-trace/releases/../../../other/x/releases/a.exe",
            "https://github.com/goktugbr/stippla-trace/releases/%2e%2e/a.exe",
            "https://github.com/goktugbr/stippla-trace/raw/main/a.exe",
            "https://github.com.example.org/goktugbr/stippla-trace/releases/download/v1/a.exe",
            "https://github.com@example.org/goktugbr/stippla-trace/releases/download/v1/a.exe",
            "https://user:x@github.com/goktugbr/stippla-trace/releases/download/v1/a.exe",
            "https://github.com:8443/goktugbr/stippla-trace/releases/download/v1/a.exe",
            "https://githubusercontent.com/a.exe",
            "https://.githubusercontent.com/a.exe",
            "https://evilgithubusercontent.com/a.exe",
            "https://objects.githubusercontent.com.example.org/a.exe",
            "https://user@objects.githubusercontent.com/a.exe",
            "https://127.0.0.1/a.exe",
            "file:///C:/a.exe",
            "",
        ] {
            assert!(!ok(url), "{url}");
        }
    }

    #[test]
    fn a_redirect_to_another_place_is_not_followed() {
        for to in ["https://example.org/a.exe", "http://objects.githubusercontent.com/a.exe", "https://github.com/goktugbr/stippla-folio/releases/download/v1/a.exe", "//example.org/a.exe", "a.exe"] {
            let fake = Fake::new();
            fake.put(FILE_URL, Answer::To(to.into()));
            assert_eq!(fetched("online-redirect", &fake, &package(b"x"), &Control::default()), (failed("e_online_address"), false, false), "{to}");
            // İkinci adıma hiç gidilmedi.
            assert_eq!(fake.seen.lock().unwrap().len(), 1, "{to}");
            // Bilgi dosyasında da aynısı.
            fake.put(&trace().info_url(), Answer::To(to.into()));
            assert_eq!(fake.net().look_up(trace()).unwrap_err(), Miss::Refused(say!("e_online_address")), "{to}");
        }
        // İzinli bir adresten sonra gelen yabancı adres de açılmaz; sonsuz yönlendirme biter.
        let fake = Fake::new();
        fake.put(FILE_URL, Answer::To(STORE.into()));
        fake.put(STORE, Answer::To("https://example.org/a.exe".into()));
        assert_eq!(fetched("online-redirect2", &fake, &package(b"x"), &Control::default()).0, failed("e_online_address"));
        fake.put(STORE, Answer::To(STORE.into()));
        assert_eq!(fetched("online-redirect3", &fake, &package(b"x"), &Control::default()).0, failed("e_online_address"));
    }

    #[test]
    fn a_wrong_info_file_is_refused() {
        let with = |key: &str, value: Value| {
            let mut v = info(b"x");
            v[key] = value;
            read(&v.to_string(), trace())
        };
        assert!(with("build", json!(0)).is_ok_and(|p| p.version == "1.2"));
        for (key, value) in [
            ("id", json!("folio")),
            ("product", json!("Stippla Folio")),
            ("file", json!("Stippla-Folio-setup.exe")),
            ("file", json!("../Stippla-Trace-setup.exe")),
            ("file", json!("x/Stippla-Trace-setup.exe")),
            ("size", json!(0)),
            ("size", json!(SIZE_LIMIT + 1)),
            ("size", json!(-1)),
            ("sha256", json!("abc")),
            ("sha256", json!("g".repeat(64))),
            ("version", json!("1.2/..")),
            ("version", json!("latest")),
            ("version", json!("")),
        ] {
            assert_eq!(with(key, value.clone()).unwrap_err(), say!("e_online_info"), "{key} {value}");
        }
        assert_eq!(with("schema", json!(2)).unwrap_err(), say!("e_index_schema"));
        let base = "https://github.com/goktugbr/stippla-trace/releases";
        for url in [
            format!("{base}/latest/download/Stippla-Trace-setup.exe"),
            format!("{base}/download/v1/other.exe"),
            format!("{base}/download/v1/x/Stippla-Trace-setup.exe"),
            format!("{base}/download/../Stippla-Trace-setup.exe"),
            format!("{base}/download//Stippla-Trace-setup.exe"),
            format!("{base}/download/v1/Stippla-Trace-setup.exe?x=1"),
            FILE_URL.replace("https", "http"),
            FILE_URL.replace("stippla-trace", "stippla-folio"),
            FILE_URL.replace("goktugbr", "other"),
            FILE_URL.replace("github.com", "example.org"),
            STORE.into(),
        ] {
            assert_eq!(with("url", json!(url)).unwrap_err(), say!("e_online_address"), "{url}");
        }
        let fake = Fake::new();
        fake.put(&trace().info_url(), Answer::Data(vec![b' '; INFO_LIMIT as usize + 1]));
        assert_eq!(fake.net().look_up(trace()).unwrap_err(), Miss::Refused(say!("e_online_info")));
        fake.put(&trace().info_url(), Answer::Data(b"<html>".to_vec()));
        assert_eq!(fake.net().look_up(trace()).unwrap_err(), Miss::Refused(say!("e_online_info")));
    }

    #[test]
    fn missing_offline_and_busy_are_told_apart() {
        let fake = Fake::new();
        assert_eq!(fake.net().look_up(trace()).unwrap_err(), Miss::Missing);
        fake.put(&trace().info_url(), Answer::Code(503));
        assert_eq!(fake.net().look_up(trace()).unwrap_err(), Miss::Refused(say!("e_online_status", code = 503)));
        let net = Net::new(download::agent());
        assert_eq!(net.look_up(trace()).unwrap_err(), Miss::Offline);
        *net.via.lock().unwrap() = Some("http://127.0.0.1:1".into());
        assert_eq!(net.look_up(trace()).unwrap_err(), Miss::Offline);
        // Yayından kalkan dosya beş kez denenmez.
        let start = std::time::Instant::now();
        assert_eq!(fetched("online-404", &fake, &package(b"x"), &Control::default()), (failed("e_online_file"), false, false));
        assert!(start.elapsed().as_secs() < 2);
    }

    #[test]
    fn a_cut_off_download_goes_on_or_fails_clearly() {
        let data: Vec<u8> = (0..500_000u32).map(|i| (i % 251) as u8).collect();
        let fake = Fake::new();
        fake.put(FILE_URL, Answer::Cut(data.clone(), 200_000, 9));
        assert_eq!(fetched("online-cut", &fake, &package(&data), &Control::default()), (Ok(()), true, false));
        // Yarıda kalırsa kurulum dosyasının adı hiç oluşmaz.
        fake.put(FILE_URL, Answer::Cut(data.clone(), 200_000, 1));
        let (result, there, _) = fetched("online-cut2", &fake, &package(&data), &Control::default());
        assert!(matches!(&result, Err(Stop::Failed(e)) if e.contains("e_download")), "{result:?}");
        assert!(!there);
    }

    #[test]
    fn cancelling_removes_the_half_file() {
        let data = vec![7; 3_000_000];
        let fake = Fake::new();
        fake.put(FILE_URL, Answer::Data(data.clone()));
        let dest = crate::test_dir("online-cancel").join("setup.exe");
        let control = Control::default();
        let result = packages::collect(&fake.net(), &package(&data), &dest, &control, |n| if n > 0 { control.cancel() });
        assert_eq!(result, Err(Stop::Cancelled));
        assert!(!dest.exists() && !download::part_path(&dest).exists());
    }

    #[test]
    fn looks_once_a_day_and_keeps_what_it_knew() {
        let fake = Fake::new();
        fake.release("trace", &info(b"x"));
        let first = Online::default();
        assert!(first.is_due(1_000_000, true));
        let online = first.refresh(&fake.net(), 1_000_000);
        assert_eq!(fake.seen.lock().unwrap().len(), RELEASES.len() + 2);
        assert_eq!(online.find("trace").unwrap().version, "1.2+3");
        assert_eq!(online.miss("folio"), Some(&Miss::Missing));
        // Eksik yayın varken bir gün beklenmez; hepsi bulunduysa beklenir.
        assert!(!online.is_due(1_000_000 + SOON - 1, true) && online.is_due(1_000_000 + SOON, true) && online.is_due(5, true));
        assert!(!online.is_due(1_000_000 + HOUR - 1, false) && online.is_due(1_000_000 + HOUR, false));
        let all = Online { missing: BTreeMap::new(), ..online.clone() };
        assert!(!all.is_due(1_000_000 + DAY - 1, true) && all.is_due(1_000_000 + DAY, false));
        // Diskten okununca aynı bilgi; değiştirilmiş kayıt yine denetlenir.
        let mut saved = serde_json::to_value(&online).unwrap();
        assert_eq!(Online::load(saved.clone()).find("trace"), online.find("trace"));
        saved["texts"]["trace"] = json!(info(b"x").to_string().replace("goktugbr", "other"));
        assert!(Online::load(saved).find("trace").is_none());
        // İnternet kesilince bilinen sürüm kalır, yeniden deneme bir gün beklemez.
        let off = online.refresh(&Net::new(download::agent()), 2_000_000);
        assert_eq!(off.find("trace"), online.find("trace"));
        assert_eq!(off.miss("folio"), Some(&Miss::Offline));
        assert!(!off.is_due(2_000_000 + RETRY - 1, true) && off.is_due(2_000_000 + RETRY, false));
        // Tek bir 404 bilinen sürümü unutturmaz.
        fake.pages.lock().unwrap().clear();
        let gone = online.refresh(&fake.net(), 3_000_000);
        assert_eq!((gone.find("trace"), gone.miss("trace")), (online.find("trace"), Some(&Miss::Missing)));
    }

    #[test]
    fn releases_match_the_catalogue() {
        use crate::catalog::{Catalog, Install};
        for app in Catalog::builtin().apps {
            let release = Release::of(&app.id).unwrap_or_else(|| panic!("{} has no release", app.id));
            assert_eq!(release.product, app.name.pick("en"));
            match app.install.unwrap() {
                Install::Nsis { product, .. } => assert!(product == release.product && release.file().ends_with("-setup.exe")),
                Install::Script { .. } => assert_eq!(release.file(), "Stippla-Retouch.zip"),
            }
        }
        assert_eq!(Release::of("folio").unwrap().info_url(), "https://github.com/goktugbr/stippla-folio/releases/latest/download/stippla-package.json");
        assert!(Release::of("cad").is_none());
    }

    /// `make-packages.ps1` çıktısını Studio'nun kendi denetiminden geçirir: `STIPPLA_GITHUB_DIR` o klasördür.
    #[test]
    #[ignore]
    fn made_release_files_are_accepted() {
        let dir = std::path::PathBuf::from(std::env::var_os("STIPPLA_GITHUB_DIR").unwrap());
        let mut count = 0;
        for (id, ..) in RELEASES {
            let release = Release::of(id).unwrap();
            let folder = dir.join(release.repo());
            let Ok(text) = std::fs::read_to_string(folder.join("stippla-package.json")) else { continue };
            let package = read(&text, release).unwrap();
            let data = std::fs::read(folder.join(release.file())).unwrap();
            assert_eq!((package.size, &package.sha256), (data.len() as u64, &format!("{:x}", Sha256::digest(&data))), "{id}");
            println!("{id} {}", package.version);
            count += 1;
        }
        assert!(count > 0);
    }

    /// Gerçek GitHub: yayın bulunur, yönlendirmelerden geçerek iner, iptal iz bırakmaz, yarım kalan sürer. Kurulum dosyası çalıştırılmaz.
    #[test]
    #[ignore]
    fn the_real_release_downloads() {
        use std::io::{BufRead, BufReader, Write};
        let Ok(id) = std::env::var("STIPPLA_REAL_RELEASE") else { return };
        // İsteklerde ne gittiği: aynı ayarlar, yerel sunucu.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", listener.local_addr().unwrap());
        let seen = std::thread::spawn(move || {
            let mut stream = listener.accept().unwrap().0;
            let lines: Vec<_> = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").unwrap();
            lines
        });
        let agent = download::agent();
        agent.get(&url).header("Range", "bytes=5-").config().https_only(false).build().call().unwrap();
        println!("sent {:?}", seen.join().unwrap());

        let net = Net { agent, via: Arc::new(Mutex::new(Some("https:/".into()))) };
        let online = Online::default().refresh(&net, 1);
        for (id, ..) in RELEASES {
            println!("{id} {:?} {:?}", online.find(id).map(|p| (&p.version, p.size)), online.miss(id));
        }
        let package = online.find(&id).unwrap();
        let crate::packages::Source::Online(from) = &package.source else { panic!() };
        let hop = net.call(from, None).unwrap();
        println!("{} -> {}", hop.status(), hop.headers()["location"].to_str().unwrap().split('?').next().unwrap());
        let dest = crate::test_dir("real-release").join(&package.name);
        let part = download::part_path(&dest);
        let stop_half = |stop: fn(&Control)| {
            let (control, half) = (Control::default(), package.size / 2);
            crate::packages::collect(&net, package, &dest, &control, |n| if n > half { stop(&control) })
        };
        assert_eq!(stop_half(Control::cancel), Err(Stop::Cancelled));
        assert!(!part.exists() && !dest.exists());
        assert_eq!(stop_half(Control::pause), Err(Stop::Paused));
        let kept = std::fs::metadata(&part).unwrap().len();
        assert!(kept > 0 && kept < package.size);
        let mut steps = Vec::new();
        crate::packages::collect(&net, package, &dest, &Control::default(), |n| steps.push(n)).unwrap();
        let data = std::fs::read(&dest).unwrap();
        println!("continued from {kept}, {} steps, first {}, last {}", steps.len(), steps[0], steps[steps.len() - 1]);
        assert!(steps[0] >= kept && steps[steps.len() - 1] == package.size);
        assert_eq!((data.len() as u64, format!("{:x}", Sha256::digest(&data))), (package.size, package.sha256.clone()));
        println!("{id} {} {} {}", package.version, package.size, package.sha256);
    }
}
