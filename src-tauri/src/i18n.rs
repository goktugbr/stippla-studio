//! Diller. Metinler `ui/i18n/*.json` tablolarındadır; arayüz de aynı dosyaları kullanır.
//! Rust tarafı kullanıcıya hazır cümle değil, `say!` ile kod ve değerler gönderir. Böylece geçmiş
//! de dil değişince çevrilir.

use serde_json::Value;

pub const LANGUAGES: [&str; 3] = ["en", "tr", "de"];

/// `say!("e_launch", name = app.name, error = e)` -> `{"t":"e_launch","name":...,"error":...}`
macro_rules! say {
    ($key:literal $(, $name:ident = $value:expr)* $(,)?) => {
        serde_json::json!({ "t": $key $(, stringify!($name): $value)* }).to_string()
    };
}
pub(crate) use say;

pub(crate) fn table(language: &str) -> Value {
    let text = match language {
        "tr" => include_str!("../../ui/i18n/tr.json"),
        "de" => include_str!("../../ui/i18n/de.json"),
        _ => include_str!("../../ui/i18n/en.json"),
    };
    serde_json::from_str(text).expect("language table must be valid JSON")
}

/// Arayüzün dışında kalan yerler (bildirim alanı menüsü) için hazır metin.
pub fn text(language: &str, key: &str) -> String {
    table(language)[key].as_str().unwrap_or(key).to_string()
}

/// Sayıya göre tekil ya da çoğul metin; `{n}` yerine sayıyı koyar.
pub fn counted(language: &str, key: &str, n: usize) -> String {
    text(language, &format!("{key}_{}", if n == 1 { "one" } else { "other" })).replace("{n}", &n.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use regex::Regex;
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    fn sources() -> Vec<(PathBuf, String)> {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut out = Vec::new();
        for dir in [base.join("src"), base.join("../ui")] {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| ["rs", "js", "html", "css"].iter().any(|x| e == *x)) {
                    out.push((path.clone(), std::fs::read_to_string(path).unwrap()));
                }
            }
        }
        out
    }

    #[test]
    fn tables_have_the_same_keys_and_values() {
        let slot = Regex::new(r"\{[^}]*\}").unwrap();
        let shape = |language: &str| -> Vec<(String, BTreeSet<String>)> {
            let table = table(language);
            let rows = table.as_object().unwrap().iter();
            rows.map(|(k, v)| {
                let v = v.as_str().unwrap();
                assert!(!v.trim().is_empty(), "{language}: {k}");
                (k.clone(), slot.find_iter(v).map(|m| m.as_str().to_string()).collect())
            })
            .collect()
        };
        assert_eq!(shape("en"), shape("tr"));
        assert_eq!(shape("en"), shape("de"));
    }

    #[test]
    fn every_used_key_exists() {
        let used = Regex::new(r#"(?:say!\(|\bt\(|"t\\":\\|data-i18n(?:-label)?=|i18n::text\([^"]*)["']([a-z_]+)["']"#).unwrap();
        let table = table("en");
        let mut count = 0;
        for (path, text) in sources().iter().filter(|(p, _)| p.file_stem().is_some_and(|s| s != "i18n")) {
            for c in used.captures_iter(text) {
                let known = table.get(&c[1]).is_some() || table.get(format!("{}_other", &c[1])).is_some();
                assert!(known, "{}: {}", path.display(), &c[1]);
                count += 1;
            }
        }
        assert!(count > 80, "{count}");
    }

    #[test]
    fn no_turkish_text_outside_the_tables() {
        let comment = Regex::new(r"(?m)/\*.*?\*/|(^|[^:])//.*$").unwrap();
        let turkish = Regex::new("[\u{e7}\u{11f}\u{131}\u{f6}\u{15f}\u{fc}\u{c7}\u{11e}\u{130}\u{d6}\u{15e}\u{dc}]").unwrap();
        for (path, text) in sources() {
            for line in comment.replace_all(&text, "").lines() {
                assert!(!turkish.is_match(line), "{}: {line}", path.display());
            }
        }
    }

    /// Uygulamaların neyin alternatifi olduğu yazılmaz: hiçbir metinde başka firmaların ürün adı geçmemeli.
    #[test]
    fn no_other_company_is_named() {
        // Adların kendisi depoda durmasın diye özetleri (SHA-256'nın ilk 16 hanesi) aranır: tek sözcük ya da iki sözcük yan yana.
        let names = [
            "ee9021c84f33366b", "bd4bdbe846085acf", "3f4a09b92ccf3382", "65db8c764322e4f5",
            "6583618dfda5dd24", "ea3947ba028b843a", "464c34a91d1b558d", "7734d7629ef7bff4",
            "afac327e73694e68", "b43b59be3ae45e30", "462fbd6cdc76521e", "1cb0e3b0e8662426",
            "a75ee6a4bb0bef3d",
        ];
        let is_name = |words: &str| names.contains(&&format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(words))[..16]);
        let word = Regex::new(r"[\p{L}]+(?:-[\p{L}]+)*").unwrap();
        let base = Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |file: &str| (PathBuf::from(file), std::fs::read_to_string(base.join(file)).unwrap());
        let texts = ["catalog.json", "Cargo.toml", "tauri.conf.json", "../README.md", "../scripts/build.ps1", "../ui/i18n/en.json", "../ui/i18n/tr.json", "../ui/i18n/de.json"].map(read);
        for (path, text) in texts.into_iter().chain(sources()) {
            let text = text.to_lowercase();
            let words: Vec<_> = word.find_iter(&text).map(|m| m.as_str()).collect();
            let bad = words.iter().map(|w| w.to_string()).chain(words.windows(2).map(|w| w.join(" "))).find(|w| is_name(w));
            assert!(bad.is_none(), "{}: {}", path.display(), bad.unwrap_or_default());
        }
        let hash = format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest("abc"));
        assert_eq!(&hash[..16], "ba7816bf8f01cfea");
    }

    #[test]
    fn messages_are_codes_with_values() {
        let v: Value = serde_json::from_str(&say!("e_launch", name = "Folio", error = 5)).unwrap();
        assert_eq!(v, serde_json::json!({ "t": "e_launch", "name": "Folio", "error": 5 }));
        assert_eq!(text("de", "tray_quit"), "Beenden");
        assert_eq!(text("xx", "tray_quit"), "Quit");
        assert_eq!(counted("en", "tray_updates", 1), "1 update available");
        assert_eq!(counted("en", "tray_updates", 2), "2 updates available");
    }
}
