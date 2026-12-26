//! Uygulama ve eklenti kataloğu. Yerleşik liste `catalog.json` dosyasındadır; her uygulama
//! klasöründeki `stippla-app.json` bu listeyi günceller ya da yeni uygulama ekler.

use crate::i18n::say;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path};

/// Düz yazı ya da dillere göre `{ "en": "...", "tr": "...", "de": "..." }`. Arayüz seçer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Text {
    Plain(String),
    Each(BTreeMap<String, String>),
}

impl Text {
    /// Arayüzdeki `pick` ile aynı seçim.
    pub fn pick(&self, language: &str) -> String {
        match self {
            Text::Plain(t) => t.clone(),
            Text::Each(all) => all.get(language).or_else(|| all.get("en")).or_else(|| all.values().next()).cloned().unwrap_or_default(),
        }
    }
}

impl Text {
    /// Uygulama adları her yerde tam yazılır ("Stippla Matter"); kendi `stippla-app.json` dosyasında kısa ad yazan uygulamada bile.
    fn with_brand(self) -> Self {
        let full = |t: String| if t.starts_with("Stippla ") { t } else { format!("Stippla {t}") };
        match self {
            Text::Plain(t) => Text::Plain(full(t)),
            Text::Each(all) => Text::Each(all.into_iter().map(|(l, t)| (l, full(t))).collect()),
        }
    }
}

impl Default for Text {
    fn default() -> Self {
        Text::Plain(String::new())
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Catalog {
    #[serde(default)]
    pub apps: Vec<App>,
    #[serde(default)]
    pub addons: Vec<Addon>,
    /// Studio'nun dışında tutulan uygulamalar: kendi `stippla-app.json` dosyaları olsa da listeye girmez. Yalnız yerleşik listedeki geçerlidir.
    #[serde(default)]
    pub ignored: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct App {
    pub id: String,
    pub name: Text,
    #[serde(default)]
    pub tile: String,
    #[serde(default)]
    pub tagline: Text,
    #[serde(default)]
    pub description: Text,
    #[serde(default)]
    pub license: Text,
    /// Uygulamanın üzerine kurulu olduğu açık kaynak projeler. Adları yalnızca Ayarlar'daki lisans bölümünde görünür.
    #[serde(default)]
    pub credits: Vec<Credit>,
    #[serde(default)]
    pub website: String,
    #[serde(default)]
    pub soon: bool,
    /// Kaldırma sorusundaki metin; boşsa genel metin gösterilir.
    #[serde(default)]
    pub remove_text: Text,
    /// Kurmadan önce bilinmesi gereken (ör. donanım isteği).
    #[serde(default)]
    pub note: Text,
    /// Bu bilgisayarda ilk kez açılana dek gösterilir.
    #[serde(default)]
    pub first_start: Text,
    pub install: Option<Install>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Credit {
    pub name: String,
    pub license: String,
    pub website: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Install {
    /// `builds` klasöründeki en yeni Tauri/NSIS kurulum dosyası.
    Nsis { builds: String, pattern: String, product: String, target: String },
    /// Uygulamanın kendi PowerShell kurulum betiği.
    Script {
        script: String,
        #[serde(default)]
        steps: u32,
        exe: String,
        /// Aynı uygulamanın diğer program dosyaları: `exe` yoksa ilk bulunan açılır, hepsi "çalışıyor" sayılır.
        #[serde(default)]
        other_exes: Vec<String>,
        #[serde(default)]
        args: Vec<String>,
        workdir: String,
        version_file: String,
        #[serde(default)]
        remove: Vec<String>,
        /// Paket klasöründeki zip dosyasının adı (desen). Zip'te yalnızca `workdir` klasörü bulunur.
        #[serde(default)]
        package: String,
        /// Betiğin uygulama klasörü dışında değiştirdiklerini geri alır. Başarılı olmadan hiçbir şey silinmez.
        #[serde(default)]
        uninstall: String,
        /// Kurulum boyunca gereken boş yer (bayt).
        #[serde(default)]
        space: u64,
        #[serde(default)]
        components: Vec<ComponentSpec>,
    },
}

#[derive(Debug, Clone, Deserialize)]
pub struct ComponentSpec {
    pub id: String,
    /// Arayüzde görünen, proje adı içermeyen ad.
    pub name: Text,
    /// Güncellemeler sayfasındaki "... yeni sürümü" metni; boşsa ad gösterilir.
    #[serde(default)]
    pub update_text: Text,
    pub stamp: String,
    /// Betiğe sürümü bildiren parametre. Boşsa sürümü betik seçer.
    #[serde(default)]
    pub param: String,
    #[serde(default)]
    pub sha_param: Option<String>,
    /// `kde-krita` ya da `github:sahip/depo`. Boşsa yeni sürüm aranmaz.
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Addon {
    pub id: String,
    pub app: String,
    /// Aynı paketi kullanan diğer uygulamalar: paket bir kez listelenir ve bir kez indirilir.
    #[serde(default)]
    pub also: Vec<String>,
    /// Gereken en eski ComfyUI sürümü. Doluysa ComfyUI, model klasörleri ve ekran kartı da denetlenir.
    #[serde(default)]
    pub comfy: String,
    pub kind: String,
    pub name: Text,
    #[serde(default)]
    pub description: Text,
    #[serde(default)]
    pub license: Text,
    #[serde(default)]
    pub website: String,
    /// `models` (ComfyUI model klasörü) ya da `folio-tessdata`.
    pub location: String,
    pub files: Vec<AddonFile>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AddonFile {
    pub dir: String,
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

/// Köke göre yazılmış, dışarı çıkmayan bir yol mu?
pub fn is_inside(path: &str) -> bool {
    !path.is_empty() && Path::new(path).components().all(|c| matches!(c, Component::Normal(_))) && !path.contains(':')
}

fn check_app(app: &App) -> Result<(), String> {
    let paths: Vec<&String> = match &app.install {
        None => vec![],
        Some(Install::Nsis { builds, pattern, target, .. }) => {
            regex::Regex::new(pattern).map_err(|e| format!("{}: {e}", app.id))?;
            vec![builds, target]
        }
        Some(Install::Script { script, exe, other_exes, workdir, version_file, remove, components, package, uninstall, .. }) => {
            regex::Regex::new(package).map_err(|e| format!("{}: {e}", app.id))?;
            let mut v = vec![script, exe, workdir, version_file];
            v.extend(other_exes);
            v.extend(remove);
            v.extend(Some(uninstall).filter(|u| !u.is_empty()));
            v.extend(components.iter().map(|c| &c.stamp));
            v
        }
    };
    match paths.into_iter().find(|p| !is_inside(p)) {
        Some(p) => Err(say!("e_catalog_path", id = app.id, path = p)),
        None => Ok(()),
    }
}

fn check_addon(addon: &Addon) -> Result<(), String> {
    for f in &addon.files {
        if !f.url.starts_with("https://") {
            return Err(say!("e_catalog_https", id = addon.id));
        }
        if f.sha256.len() != 64 || !is_inside(&f.name) || !(f.dir.is_empty() || is_inside(&f.dir)) {
            return Err(say!("e_catalog_file", id = addon.id, name = f.name));
        }
    }
    Ok(())
}

fn put<T>(list: &mut Vec<T>, item: T, id: impl Fn(&T) -> &str) {
    match list.iter().position(|x| id(x) == id(&item)) {
        Some(i) => list[i] = item,
        None => list.push(item),
    }
}

impl Catalog {
    pub fn builtin() -> Self {
        serde_json::from_str(include_str!("../catalog.json")).expect("catalog.json must be valid")
    }

    /// Yerleşik kataloğu, kökteki `*/stippla-app.json` dosyalarıyla birleştirir.
    /// Bozuk bir dosya diğerlerini etkilemez; (dosya, hata) uyarısı olarak döner.
    pub fn load(root: &Path) -> (Self, Vec<(String, String)>) {
        let mut catalog = Self::builtin();
        let mut warnings = Vec::new();
        let mut files: Vec<_> = std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().join("stippla-app.json"))
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for file in files {
            let extra = std::fs::read_to_string(&file)
                .map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str::<Catalog>(t.trim_start_matches('\u{feff}')).map_err(|e| e.to_string()))
                .and_then(|c| {
                    c.apps.iter().try_for_each(check_app)?;
                    c.addons.iter().try_for_each(check_addon)?;
                    Ok(c)
                });
            match extra {
                Ok(c) => {
                    c.apps.into_iter().for_each(|mut a| {
                        a.name = a.name.with_brand();
                        put(&mut catalog.apps, a, |x| &x.id);
                    });
                    c.addons.into_iter().for_each(|a| put(&mut catalog.addons, a, |x| &x.id));
                }
                Err(e) => warnings.push((file.display().to_string(), e)),
            }
        }
        catalog.apps.retain(|a| !catalog.ignored.contains(&a.id));
        (catalog, warnings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_is_valid() {
        let c = Catalog::builtin();
        c.apps.iter().for_each(|a| check_app(a).unwrap());
        c.addons.iter().for_each(|a| check_addon(a).unwrap());
        assert!(c.addons.iter().all(|a| std::iter::once(&a.app).chain(&a.also).all(|id| c.apps.iter().any(|x| x.id == *id))));
        let files: Vec<_> = c.addons.iter().flat_map(|a| &a.files).map(|f| (&f.dir, &f.name)).collect();
        assert!(files.iter().enumerate().all(|(i, f)| !files[..i].contains(f)));
    }

    /// Marka gereği hiçbir metinde kısa ad ("Matter") tek başına geçmez.
    #[test]
    fn app_names_are_always_written_in_full() {
        let c = Catalog::builtin();
        let short: Vec<_> = c.apps.iter().map(|a| a.name.pick("en").strip_prefix("Stippla ").unwrap().to_string()).collect();
        let bare = regex::Regex::new(&format!(r"(Stippla )?\b({})\b", short.join("|"))).unwrap();
        let check = |text: &str| assert!(bare.captures_iter(text).all(|m| m.get(1).is_some()), "{text}");
        for language in crate::i18n::LANGUAGES {
            crate::i18n::table(language).as_object().unwrap().values().for_each(|v| check(&v.to_string()));
            let texts = c.apps.iter().flat_map(|a| [&a.name, &a.tagline, &a.description, &a.remove_text, &a.note, &a.first_start]);
            texts.chain(c.addons.iter().flat_map(|a| [&a.name, &a.description])).for_each(|t| check(&t.pick(language)));
        }
        assert_eq!(Text::Plain("Matter".into()).with_brand().with_brand(), Text::Plain("Stippla Matter".into()));
    }

    #[test]
    fn matter_has_its_material_maps_and_shares_the_edit_model() {
        let c = Catalog::builtin();
        let pack = |id: &str| c.addons.iter().find(|a| a.id == id).unwrap();
        let maps = pack("comfy-tatami");
        assert_eq!((maps.app.as_str(), maps.comfy.as_str(), maps.files.len()), ("matter", "0.49", 11));
        assert_eq!(maps.files.iter().map(|f| f.size).sum::<u64>(), 9_287_775_922);
        // Adresler dalı değil, değişmeyen bir kaydı gösterir.
        let fixed = regex::Regex::new(r"^https://huggingface\.co/Comfy-Org/Comfy-Tatami/resolve/[0-9a-f]{40}/(\w+)/(\w+\.safetensors)$").unwrap();
        for f in &maps.files {
            let m = fixed.captures(&f.url).unwrap_or_else(|| panic!("{}", f.url));
            assert_eq!((&m[1], &m[2]), (f.dir.as_str(), f.name.as_str()));
        }
        assert_eq!((pack("qwen-edit-2509").app.as_str(), &pack("qwen-edit-2509").also[..]), ("retouch", &["matter".to_string()][..]));
    }

    #[test]
    fn builtin_texts_have_every_language() {
        let c = Catalog::builtin();
        let texts = c.apps.iter().flat_map(|a| [&a.tagline, &a.description]).chain(c.addons.iter().flat_map(|a| [&a.name, &a.description]));
        let parts = c.apps.iter().filter_map(|a| match &a.install {
            Some(Install::Script { components, .. }) => Some(components),
            _ => None,
        });
        let parts: Vec<_> = parts.flatten().flat_map(|p| [&p.name, &p.update_text]).filter(|t| **t != Text::default()).collect();
        let removal = c.apps.iter().flat_map(|a| [&a.remove_text, &a.note, &a.first_start]).filter(|t| **t != Text::default());
        for text in texts.chain(removal).chain(parts) {
            let Text::Each(map) = text else { panic!("{text:?}") };
            assert!(crate::i18n::LANGUAGES.iter().all(|l| map.contains_key(*l)), "{map:?}");
        }
    }

    /// Temel programların adı yalnızca lisans bölümünde (`credits`) geçer; orada ise eksik olmamalı.
    #[test]
    fn base_programs_are_named_only_in_the_credits() {
        let has = |v: &serde_json::Value| v.to_string().to_lowercase().contains("krita");
        for language in crate::i18n::LANGUAGES {
            assert!(!has(&crate::i18n::table(language)), "{language}");
        }
        let c = Catalog::builtin();
        let json = |t: &Text| serde_json::to_value(t).unwrap();
        let mut texts: Vec<_> = c.apps.iter().flat_map(|a| [&a.name, &a.tagline, &a.description, &a.license, &a.remove_text, &a.note, &a.first_start]).map(json).collect();
        texts.extend(c.addons.iter().flat_map(|a| [&a.name, &a.description, &a.license]).map(json));
        for app in &c.apps {
            if let Some(Install::Script { components, .. }) = &app.install {
                texts.extend(components.iter().flat_map(|c| [&c.name, &c.update_text]).map(json));
            }
        }
        for text in &texts {
            assert!(!has(text), "{text}");
        }
        let credits = |id: &str| c.apps.iter().find(|a| a.id == id).unwrap().credits.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ");
        assert_eq!(credits("folio"), "Open PDF Studio");
        assert_eq!(credits("retouch"), "Krita, Generative AI for Krita, Krita Vision Tools (krita_vision_tools)");
        assert!(c.apps.iter().flat_map(|a| &a.credits).all(|x| !x.license.is_empty() && x.website.starts_with("https://")));
    }

    /// Trace'in çizimleri kurulum klasörünün yanındaki `Apps/Trace-data` içindedir; hiçbir kurulum ya da kaldırma ona uzanmamalı.
    #[test]
    fn no_app_is_installed_over_or_removes_the_drawings() {
        let data = Path::new("Apps/Trace-data");
        for app in Catalog::builtin().apps {
            let paths = match app.install {
                Some(Install::Nsis { target, builds, .. }) => vec![target, builds],
                Some(Install::Script { remove, .. }) => remove,
                None => vec![],
            };
            for path in paths {
                assert!(!data.starts_with(&path) && !Path::new(&path).starts_with(data), "{path}");
            }
        }
        let trace = Catalog::builtin().apps.into_iter().find(|a| a.id == "trace").unwrap();
        let Some(Install::Nsis { target, .. }) = trace.install else { panic!() };
        assert_eq!(target, "Apps/Trace");
        assert_ne!(trace.remove_text, Text::default());
    }

    /// Cad Studio'nun dışındadır; kaynak klasörü ve kurulumu dursa da listeye girmez.
    #[test]
    fn an_ignored_app_stays_out() {
        let root = crate::test_dir("catalog-ignored");
        for dir in ["Cad", "Cad-builds", "Apps/Cad"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("Apps/Cad/Stippla Cad.exe"), "").unwrap();
        std::fs::write(root.join("Cad-builds/Stippla Cad_0.1.0_x64-setup.exe"), "").unwrap();
        let app = r#"{"apps":[{"id":"cad","name":"Cad","tile":"ca","install":{"type":"nsis","builds":"Cad-builds","pattern":"^Stippla Cad_(\\d+(?:\\.\\d+)+)_x64-setup\\.exe$","product":"Stippla Cad","target":"Apps/Cad"}}]}"#;
        std::fs::write(root.join("Cad/stippla-app.json"), app).unwrap();
        let (c, warnings) = Catalog::load(&root);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(c.apps.iter().map(|a| &a.id).collect::<Vec<_>>(), Catalog::builtin().apps.iter().map(|a| &a.id).collect::<Vec<_>>());
        assert!(!c.apps.iter().any(|a| a.id == "cad"));
    }

    #[test]
    fn app_folder_overrides_and_bad_file_is_reported() {
        let root = crate::test_dir("catalog");
        for (dir, text) in [
            ("Vertex", r#"{"apps":[{"id":"vertex","name":"Vertex 1","tagline":{"en":"Drawing","de":"Zeichnen"}}]}"#),
            ("Bad", "{"),
            ("Evil", r#"{"apps":[{"id":"e","name":"e","install":{"type":"nsis","builds":"../x","pattern":"a","product":"e","target":"t"}}]}"#),
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("stippla-app.json"), text).unwrap();
        }
        let (c, warnings) = Catalog::load(&root);
        let v = c.apps.iter().find(|a| a.id == "vertex").unwrap();
        assert_eq!((&v.name, v.soon), (&Text::Plain("Stippla Vertex 1".into()), false));
        assert_eq!(serde_json::to_value(&v.tagline).unwrap(), serde_json::json!({ "en": "Drawing", "de": "Zeichnen" }));
        assert_eq!(warnings.len(), 2);
        assert!(!c.apps.iter().any(|a| a.id == "e"));
    }
}
