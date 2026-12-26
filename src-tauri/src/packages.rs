//! Paket dizini: hangi uygulamanın hangi sürümü, hangi dosyada. Dizinde olmayan ya da boyutu ile
//! SHA-256 özeti tutmayan hiçbir dosya çalıştırılmaz.

use crate::catalog::is_inside;
use crate::download::{self, Control, Stop};
use crate::i18n::say;
use crate::online::Net;
use crate::version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const INDEX: &str = "stippla-packages.json";
const SCHEMA: u64 = 1;

#[derive(Deserialize)]
struct Listing {
    schema: u64,
    packages: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    version: String,
    #[serde(default)]
    build: u64,
    /// Dizine göre yol.
    file: String,
    size: u64,
    sha256: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    File(PathBuf),
    /// Denetlenmiş yayın adresi (`online.rs`).
    Online(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    pub id: String,
    /// Derleme numarasıyla: "2026.51.7+2"
    pub version: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub source: Source,
}

#[derive(Debug, Default)]
pub struct Index {
    packages: Vec<Package>,
    /// Kullanılmayan kayıtlar: (ad, neden).
    pub warnings: Vec<(String, String)>,
}

fn check(entry: Entry, dir: &Path) -> Result<Package, String> {
    let sound = entry.size > 0 && entry.sha256.len() == 64 && entry.sha256.chars().all(|c| c.is_ascii_hexdigit());
    if !sound || !is_inside(&entry.file) {
        return Err(say!("e_index_entry"));
    }
    let source = Source::File(dir.join(&entry.file).components().collect());
    let name = entry.file.rsplit(['/', '\\']).next().unwrap_or_default().to_string();
    let version = if entry.build > 0 { format!("{}+{}", entry.version, entry.build) } else { entry.version };
    Ok(Package { id: entry.id, version, name, size: entry.size, sha256: entry.sha256, source })
}

impl Index {
    pub fn parse(text: &str, dir: &Path) -> Result<Self, String> {
        let listing: Listing = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| say!("e_index", error = e.to_string()))?;
        if listing.schema != SCHEMA {
            return Err(say!("e_index_schema"));
        }
        let mut index = Self::default();
        for entry in listing.packages {
            let name = entry.file.clone();
            match check(entry, dir) {
                Ok(p) => index.packages.push(p),
                Err(e) => index.warnings.push((name, e)),
            }
        }
        Ok(index)
    }

    pub fn read(dir: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(dir.join(INDEX)).map_err(|_| say!("e_no_index", path = dir))?;
        Self::parse(&text, dir)
    }

    /// `id` uygulamasının en yeni paketi. Dosyanın adı da uygulamanın desenine ve kayıttaki sürüme uymalı.
    pub fn find(&self, id: &str, pattern: &str) -> Option<Package> {
        let re = regex::Regex::new(pattern).ok()?;
        self.packages
            .iter()
            .filter(|p| p.id == id && version::of_file(&re, &p.name).as_deref() == Some(p.version.as_str()))
            .max_by(|a, b| version::compare(&a.version, &b.version))
            .cloned()
    }
}

/// Seçilen klasörde ya da içindeki `packages` klasöründe dizin varsa, dizinin klasörü.
pub fn folder_of(dir: &Path) -> Option<PathBuf> {
    [dir.to_path_buf(), dir.join("packages")].into_iter().find(|d| d.join(INDEX).is_file())
}

/// Paketi `dest` dosyasına getirir. Dosya ancak boyutu ve özeti tutuyorsa bu adı alır.
pub fn collect(net: &Net, package: &Package, dest: &Path, control: &Control, mut progress: impl FnMut(u64)) -> Result<(), Stop> {
    let path = match &package.source {
        Source::Online(url) => {
            let result = net.fetch(package, url, dest, control, progress);
            // Ağ kesildiyse yarım dosya kalır, sonraki deneme oradan sürer; vazgeçildiyse kalmaz.
            if result == Err(Stop::Cancelled) {
                let _ = fs::remove_file(download::part_path(dest));
            }
            return result;
        }
        Source::File(path) => path,
    };
    let mut from = File::open(path).map_err(|_| Stop::Failed(say!("e_package_missing", path = path)))?;
    let damaged = || Stop::Failed(say!("e_package", name = package.name));
    if from.metadata()?.len() != package.size {
        return Err(damaged());
    }
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir)?;
    }
    let part = download::part_path(dest);
    let copy = (|| {
        let mut to = File::create(&part)?;
        let (mut hash, mut done, mut buf) = (Sha256::new(), 0, vec![0; 1 << 20]);
        loop {
            control.check()?;
            let n = from.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            to.write_all(&buf[..n])?;
            done += n as u64;
            progress(done);
        }
        if done != package.size || format!("{:x}", hash.finalize()) != package.sha256.to_lowercase() {
            return Err(damaged());
        }
        Ok(())
    })();
    if let Err(stop) = copy {
        let _ = fs::remove_file(&part);
        return Err(stop);
    }
    fs::rename(&part, dest)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const PATTERN: &str = r"^Demo_(\d+(?:\.\d+)+)_x64-setup(?:-(\d+))?\.exe$";

    fn entry(file: &str, version: &str, data: &[u8]) -> Value {
        json!({ "id": "demo", "version": version, "file": file, "size": data.len(), "sha256": format!("{:x}", Sha256::digest(data)) })
    }

    fn parse(entry: Value, base: &Path) -> Index {
        Index::parse(&json!({ "schema": 1, "packages": [entry] }).to_string(), base).unwrap()
    }

    /// (paketi getirmenin sonucu, dosya oluştu mu)
    fn collected(name: &str, change: impl FnOnce(&mut Value)) -> (Result<(), Stop>, bool) {
        let dir = crate::test_dir(name);
        let file = "Demo_1.0_x64-setup.exe";
        fs::write(dir.join(file), "the setup").unwrap();
        let mut e = entry(file, "1.0", b"the setup");
        change(&mut e);
        let package = parse(e, &dir).find("demo", PATTERN).unwrap();
        let dest = dir.join("out/setup.exe");
        let result = collect(&Net::new(download::agent()), &package, &dest, &Control::default(), |_| {});
        assert!(!download::part_path(&dest).exists());
        (result, dest.exists())
    }

    #[test]
    fn a_sound_package_is_copied() {
        assert_eq!(collected("pack-ok", |_| {}), (Ok(()), true));
    }

    #[test]
    fn wrong_hash_or_size_is_refused() {
        let refused = (Err(Stop::Failed(say!("e_package", name = "Demo_1.0_x64-setup.exe"))), false);
        assert_eq!(collected("pack-hash", |e| e["sha256"] = json!("0".repeat(64))), refused);
        assert_eq!(collected("pack-size", |e| e["size"] = json!(8)), refused);
        assert_eq!(collected("pack-size2", |e| e["size"] = json!(10)), refused);
    }

    #[test]
    fn a_missing_file_is_named() {
        let dir = crate::test_dir("pack-missing");
        let p = parse(entry("Demo_1.0_x64-setup.exe", "1.0", b"x"), &dir).find("demo", PATTERN).unwrap();
        let Err(Stop::Failed(e)) = collect(&Net::new(download::agent()), &p, &dir.join("o.exe"), &Control::default(), |_| {}) else { panic!() };
        assert!(e.contains("e_package_missing"), "{e}");
    }

    #[test]
    fn paths_outside_the_folder_are_refused() {
        let base = Path::new(r"D:\packages");
        for file in ["../Demo_1.0_x64-setup.exe", r"..\Demo_1.0_x64-setup.exe", r"C:\Demo_1.0_x64-setup.exe", r"\\pc\x\Demo_1.0_x64-setup.exe", "/Demo_1.0_x64-setup.exe", "a/../../Demo_1.0_x64-setup.exe", "Demo_1.0_x64-setup.exe:x", ""] {
            let index = parse(entry(file, "1.0", b"x"), base);
            assert!(index.packages.is_empty(), "{file}");
            assert_eq!(index.warnings, [(file.to_string(), say!("e_index_entry"))]);
        }
        let index = parse(entry("sub/Demo_1.0_x64-setup.exe", "1.0", b"x"), base);
        assert_eq!(index.packages[0].source, Source::File(PathBuf::from(r"D:\packages\sub\Demo_1.0_x64-setup.exe")));
    }

    /// https ile başlayan bir indirme http'ye yönlendirilemez; ajan http adresini hiç açmaz.
    #[test]
    fn the_download_agent_refuses_http() {
        let e = download::agent().get("http://127.0.0.1:1/x").call().unwrap_err();
        assert!(matches!(e, ureq::Error::RequireHttpsOnly(_)), "{e}");
    }

    #[test]
    fn name_version_and_id_must_agree() {
        let base = Path::new(r"D:\packages");
        let found = |file: &str, version: &str| parse(entry(file, version, b"x"), base).find("demo", PATTERN).is_some();
        assert!(found("Demo_1.0_x64-setup.exe", "1.0"));
        assert!(!found("Demo_1.0_x64-setup.exe", "1.1"));
        assert!(!found("Other_1.0_x64-setup.exe", "1.0"));
        assert!(!found("Demo_1.0_x64-setup.exe.bat", "1.0"));
        assert!(parse(entry("Demo_1.0_x64-setup.exe", "1.0", b"x"), base).find("other", PATTERN).is_none());
    }

    #[test]
    fn the_newest_package_wins() {
        let mut second = entry("Demo_1.2_x64-setup-3.exe", "1.2", b"x");
        second["build"] = json!(3);
        let list = json!({ "schema": 1, "packages": [entry("Demo_1.2_x64-setup.exe", "1.2", b"x"), second, entry("Demo_1.1_x64-setup.exe", "1.1", b"x")] });
        let index = Index::parse(&list.to_string(), Path::new("D:\\p")).unwrap();
        assert_eq!(index.find("demo", PATTERN).unwrap().version, "1.2+3");
    }

    #[test]
    fn unknown_or_broken_index_is_refused() {
        let base = Path::new("D:\\p");
        assert_eq!(Index::parse(r#"{ "schema": 2, "packages": [] }"#, base).unwrap_err(), say!("e_index_schema"));
        assert!(Index::parse("{", base).unwrap_err().contains("e_index"));
        let dir = crate::test_dir("pack-find");
        assert_eq!(folder_of(&dir), None);
        fs::create_dir_all(dir.join("packages")).unwrap();
        fs::write(dir.join("packages").join(INDEX), "{}").unwrap();
        assert_eq!(folder_of(&dir), Some(dir.join("packages")));
        assert_eq!(folder_of(&dir.join("packages")), Some(dir.join("packages")));
    }
}
