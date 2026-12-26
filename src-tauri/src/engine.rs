//! ComfyUI'nin bu bilgisayardaki yeri, başlatılması ve Create araçlarının neye ihtiyaç duyduğu.

use crate::catalog::Addon;
use crate::i18n::say;
use crate::system::{self, Card};
use crate::version;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const GB: u64 = 1 << 30;
/// (araç, ekran kartında gereken bellek). Görsel üretmede araç adı modelin adıdır; `ui/create.js` ile aynı.
/// Modeller sığmazsa ComfyUI bir kısmını normal bellekte tutar: değerler dosya boyutu değil, makul alt sınırdır.
const TOOLS: [(&str, u64); 4] = [("photo", 8), ("qwen", 12), ("cutout", 4), ("upscale", 4)];
/// Arka plan kaldırma modelinin ComfyUI'deki klasör türü.
const CUTOUT: &str = "background_removal";

pub fn is_comfy(dir: &Path) -> bool {
    dir.is_absolute() && dir.join("main.py").is_file()
}

/// Seçilen klasör ya da içindeki `ComfyUI` (taşınabilir sürümde bir üst klasör seçilmiş olabilir).
pub fn find_in(dir: &Path) -> Option<PathBuf> {
    [dir.to_path_buf(), dir.join("ComfyUI")].into_iter().find(|d| is_comfy(d))
}

/// Ayar boşken bakılan yer: kullanıcı klasöründeki `ComfyUI`.
pub fn default_dir(user: &Path) -> Option<PathBuf> {
    let dir = user.join("ComfyUI");
    [dir.join("ComfyUI"), dir].into_iter().find(|d| is_comfy(d))
}

/// `extra_model_paths.yaml` dosyasındaki `base_path` değerleri.
pub fn base_paths(comfy: &Path) -> Vec<String> {
    let text = fs::read_to_string(comfy.join("extra_model_paths.yaml")).unwrap_or_default();
    let values = text.lines().filter_map(|l| l.trim().strip_prefix("base_path:"));
    values.map(|v| v.trim().trim_matches(['"', '\'']).to_string()).filter(|v| !v.is_empty()).collect()
}

/// `comfyui_version.py` içindeki sürüm.
fn version_of(comfy: &Path) -> Option<String> {
    let text = fs::read_to_string(comfy.join("comfyui_version.py")).ok()?;
    let value = text.lines().find_map(|l| l.trim().strip_prefix("__version__"))?.trim_start().strip_prefix('=')?;
    Some(value.trim().trim_matches(['"', '\'']).to_string()).filter(|v| v.starts_with(|c: char| c.is_ascii_digit()))
}

/// ComfyUI model klasöründeki bu tür dosyaları görür mü?
fn sees(comfy: &Path, models: &str, kind: &str) -> bool {
    let inside = comfy.join("models").to_string_lossy().into_owned();
    let text = fs::read_to_string(comfy.join("extra_model_paths.yaml")).unwrap_or_default();
    system::same_path(&inside, models) || text.lines().any(|l| l.trim().strip_prefix(kind).is_some_and(|rest| rest.trim_start().starts_with(':')))
}

/// Motorun nasıl başlatılacağı.
#[derive(Debug, PartialEq)]
pub enum Engine {
    /// Retouch'ın ayarındaki komut.
    Retouch(Vec<String>),
    /// Studio kendisi başlatır.
    Own(PathBuf),
}

/// `comfy`: Studio'nun ayarındaki klasör; bulunamadıysa `None`. Retouch aynı klasörü kullanıyorsa onun komutu geçerlidir.
pub fn choose(root: &Path, comfy: Option<PathBuf>) -> Option<Engine> {
    let text = fs::read_to_string(root.join("Retouch/config/retouch.json")).unwrap_or_default();
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default();
    let command: Vec<String> = serde_json::from_value(v["comfyui_launch"].clone()).unwrap_or_default();
    // Eski Retouch ayarında klasör yazmaz: komut kendi bildiği yeri kullanır.
    let theirs = v["comfyui_dir"].as_str();
    let works = !command.is_empty() && theirs.is_none_or(|d| is_comfy(Path::new(d)));
    match comfy {
        Some(dir) if works && theirs.is_none_or(|d| system::same_path(d, &dir.to_string_lossy())) => Some(Engine::Retouch(command)),
        Some(dir) => Some(Engine::Own(dir)),
        None => works.then_some(Engine::Retouch(command)),
    }
}

impl Engine {
    /// `home`: günlük ile model yollarının yazılacağı klasör. `kinds`: model klasöründeki alt klasörler.
    pub fn command(&self, home: &Path, host: &str, models: &str, kinds: &BTreeSet<String>) -> Result<Command, String> {
        let dir = match self {
            Engine::Retouch(line) => {
                let mut c = system::hidden(&line[0]);
                c.args(&line[1..]);
                return Ok(c);
            }
            Engine::Own(dir) => dir,
        };
        let failed = |e: std::io::Error| say!("e_engine", error = e.to_string());
        let python = [".venv/Scripts", "venv/Scripts", "../.venv/Scripts", "../venv/Scripts", "../python_embeded"].iter().map(|p| dir.join(p).join("python.exe")).find(|p| p.is_file());
        let python = python.ok_or_else(|| say!("e_engine_python", path = dir))?;
        let paths = home.join("data/comfyui-models.yaml");
        fs::write(&paths, model_paths(models, kinds)).map_err(failed)?;
        let log = fs::File::create(home.join("cache/comfyui.log")).map_err(failed)?;
        let port = host.rsplit(':').next().unwrap_or_default();
        let mut c = system::hidden(python);
        c.arg("main.py").args(["--listen", "127.0.0.1", "--port", port, "--extra-model-paths-config"]).arg(paths);
        c.current_dir(dir).env_remove("PYTHONPATH").env_remove("PYTHONHOME");
        c.stdin(std::process::Stdio::null()).stdout(log.try_clone().map_err(failed)?).stderr(log);
        Ok(c)
    }
}

/// Studio'nun model klasörünü ComfyUI'ye tanıtan dosya. JSON yazısı YAML'de de geçerlidir.
fn model_paths(models: &str, kinds: &BTreeSet<String>) -> String {
    let mut map = Map::from_iter([("base_path".to_string(), json!(models))]);
    map.extend(kinds.iter().map(|k| (k.clone(), json!(k))));
    json!({ "stippla_studio": map }).to_string()
}

/// Bir araç neden kullanılamıyor?
#[derive(Debug, Clone, PartialEq)]
pub struct Limit {
    pub text: String,
    /// Yanlışsa yalnızca model indirme önerilmez; modeli zaten olan araç denenebilir.
    pub always: bool,
}

/// `comfy`: ayardaki klasör, bulunduysa. `card`: henüz bakılmadıysa dıştaki `None`.
pub struct Machine<'a> {
    pub running: bool,
    pub engine: Option<&'a Engine>,
    pub comfy: Option<&'a Path>,
    pub models: &'a str,
    pub card: Option<Option<Card>>,
}

impl Machine<'_> {
    pub fn limit(&self, tool: &str) -> Option<Limit> {
        let always = |text| Some(Limit { text, always: true });
        if !self.running && self.engine.is_none() {
            return always(say!("create_no_engine"));
        }
        let need = TOOLS.iter().find(|t| t.0 == tool)?.1;
        // Kendi başlattığımız motora model klasörleri ayrıca bildirilir.
        if tool == "cutout" && !matches!(self.engine, Some(Engine::Own(_))) && self.comfy.is_some_and(|c| !sees(c, self.models, CUTOUT)) {
            return always(say!("create_cutout_path"));
        }
        self.card_limit(need).map(|text| Limit { text, always: false })
    }

    fn card_limit(&self, need: u64) -> Option<String> {
        match self.card? {
            None => Some(say!("create_no_card", need = need)),
            // Sürücü "12 GB" karta biraz daha az yazar.
            Some(Card { memory: Some(have) }) if have < need * GB / 100 * 95 => Some(say!("create_small_card", need = need, have = (have + GB / 2) / GB)),
            Some(_) => None,
        }
    }

    /// ComfyUI'nin belli bir sürümünü isteyen paketin bu bilgisayardaki eksiği. Kimsenin dosyası değiştirilmez, yalnızca söylenir.
    pub fn pack_note(&self, addon: &Addon) -> Option<String> {
        if addon.comfy.is_empty() {
            return None;
        }
        if !self.running && self.engine.is_none() {
            return Some(say!("create_no_engine"));
        }
        if let Some(comfy) = self.comfy {
            if let Some(have) = version_of(comfy).filter(|v| version::is_newer(&addon.comfy, v)) {
                return Some(say!("pack_old_comfy", need = addon.comfy, have = have));
            }
            let kinds: BTreeSet<&str> = addon.files.iter().map(|f| f.dir.as_str()).collect();
            let hidden: Vec<_> = kinds.into_iter().filter(|k| !sees(comfy, self.models, k)).map(|k| format!("“{k}: {k}”")).collect();
            if !hidden.is_empty() && !matches!(self.engine, Some(Engine::Own(_))) {
                return Some(say!("pack_paths", lines = hidden.join(", ")));
            }
        }
        // Paket, yazarak düzenleme modelinin üstünde çalışır.
        self.card_limit(TOOLS.iter().find(|t| t.0 == "qwen")?.1)
    }

    pub fn limits(&self) -> Value {
        TOOLS.iter().map(|(tool, _)| (tool.to_string(), self.limit(tool).map_or(Value::Null, |l| json!({ "text": l.text, "always": l.always })))).collect::<Map<_, _>>().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comfy(dir: PathBuf) -> PathBuf {
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("main.py"), "").unwrap();
        dir
    }

    fn retouch(root: &Path, config: Value) {
        fs::create_dir_all(root.join("Retouch/config")).unwrap();
        fs::write(root.join("Retouch/config/retouch.json"), format!("\u{feff}{config}")).unwrap();
    }

    const fn card(gb: u64) -> Option<Option<Card>> {
        Some(Some(Card { memory: Some(gb * GB) }))
    }

    #[test]
    fn tools_ask_for_comfyui_and_a_card_before_a_download() {
        let root = crate::test_dir("engine-limits");
        let dir = comfy(root.join("Comfy"));
        let own = Engine::Own(dir.clone());
        let machine = |engine, card| Machine { running: false, engine, comfy: Some(dir.as_path()), models: r"D:\Models", card };
        // ComfyUI yok: dört araç da kapalı, kart ne olursa olsun.
        let none = Machine { comfy: None, ..machine(None, card(24)) };
        for (tool, _) in TOOLS {
            assert_eq!(none.limit(tool), Some(Limit { text: say!("create_no_engine"), always: true }), "{tool}");
        }
        // Elle başlatılmış motor da olur.
        assert_eq!(Machine { running: true, ..none }.limit("photo"), None);
        // Kart yok ya da küçük: yalnızca indirme önerilmez.
        assert_eq!(machine(Some(&own), Some(None)).limit("cutout"), Some(Limit { text: say!("create_no_card", need = 4), always: false }));
        assert_eq!(machine(Some(&own), card(8)).limit("photo"), None);
        assert_eq!(machine(Some(&own), card(8)).limit("qwen"), Some(Limit { text: say!("create_small_card", need = 12, have = 8), always: false }));
        // "12 GB" kartın bildirdiği gerçek değer yeter; belleği bilinmeyen kart engellenmez.
        assert_eq!(machine(Some(&own), Some(Some(Card { memory: Some(12_820_938_752) }))).limit("qwen"), None);
        assert_eq!(machine(Some(&own), Some(Some(Card { memory: None }))).limit("qwen"), None);
        // İlk ölçümden önce yanlış uyarı çıkmaz.
        assert_eq!(machine(Some(&own), None).limit("qwen"), None);
        let all = machine(Some(&own), card(8)).limits();
        assert!(all["photo"].is_null() && all["upscale"].is_null() && all["qwen"]["always"] == false);
    }

    #[test]
    fn cutout_needs_its_folder_in_comfyui() {
        let root = crate::test_dir("engine-cutout");
        let dir = comfy(root.join("Comfy"));
        let theirs = Engine::Retouch(vec!["x".into()]);
        let limit = |models: &str| Machine { running: true, engine: Some(&theirs), comfy: Some(&dir), models, card: card(12) }.limit("cutout");
        let missing = Some(Limit { text: say!("create_cutout_path"), always: true });
        assert_eq!(limit(r"D:\Models"), missing);
        assert_eq!(limit(&dir.join("models").to_string_lossy()), None);
        let yaml = dir.join("extra_model_paths.yaml");
        fs::write(&yaml, "x:\n    base_path: D:/Models\n    # background_removal: background_removal\n    vae: vae\n").unwrap();
        assert_eq!(limit(r"D:\Models"), missing);
        fs::write(&yaml, "x:\n    base_path: D:/Models\n    background_removal: background_removal\n").unwrap();
        assert_eq!(limit(r"D:\Models"), None);
        // Studio'nun başlattığı motora klasör zaten bildirilir.
        fs::remove_file(&yaml).unwrap();
        let own = Engine::Own(dir.clone());
        assert_eq!(Machine { running: false, engine: Some(&own), comfy: Some(&dir), models: r"D:\Models", card: card(12) }.limit("cutout"), None);
    }

    #[test]
    fn a_pack_says_what_comfyui_is_missing() {
        let root = crate::test_dir("engine-pack");
        let dir = comfy(root.join("Comfy"));
        let packs = crate::catalog::Catalog::builtin().addons;
        let pack = |id: &str| packs.iter().find(|a| a.id == id).unwrap();
        let theirs = Engine::Retouch(vec!["x".into()]);
        let machine = |engine, card| Machine { running: false, engine, comfy: Some(dir.as_path()), models: r"D:\Models", card };
        let note = |m: Machine| m.pack_note(pack("comfy-tatami"));
        assert_eq!(note(Machine { comfy: None, ..machine(None, card(24)) }), Some(say!("create_no_engine")));
        let yaml = dir.join("extra_model_paths.yaml");
        let old = "x:\n    base_path: D:/Models\n    loras: loras\n    vae: vae\n    #embeddings: embeddings\n    text_embeddings: y\n";
        fs::write(&yaml, old).unwrap();
        let paths = |lines: &str| Some(say!("pack_paths", lines = lines));
        assert_eq!(note(machine(Some(&theirs), card(12))), paths("“embeddings: embeddings”"));
        assert_eq!(fs::read_to_string(&yaml).unwrap(), old);
        // Studio'nun başlattığı motora klasörler bildirilir; sürümü yazmayan ComfyUI engellenmez.
        let own = Engine::Own(dir.clone());
        assert_eq!(note(machine(Some(&own), card(12))), None);
        fs::write(&yaml, format!("{old}    embeddings: embeddings\n")).unwrap();
        assert_eq!(note(machine(Some(&theirs), card(12))), None);
        assert_eq!(note(machine(Some(&theirs), card(8))), Some(say!("create_small_card", need = 12, have = 8)));
        for (have, old) in [("0.48.9", true), ("0.49.0", false), ("0.49.1", false), ("1.0.0", false)] {
            fs::write(dir.join("comfyui_version.py"), format!("# x\n__version__ = \"{have}\"\n")).unwrap();
            assert_eq!(note(machine(Some(&theirs), card(12))), old.then(|| say!("pack_old_comfy", need = "0.49", have = have)), "{have}");
        }
        assert_eq!(machine(Some(&theirs), Some(None)).pack_note(pack("qwen-edit-2509")), None);
    }

    #[test]
    fn the_folder_in_settings_decides_who_starts_comfyui() {
        let root = crate::test_dir("engine-choose");
        let (a, b) = (comfy(root.join("A/ComfyUI")), comfy(root.join("B")));
        assert_eq!(find_in(&root.join("A")), Some(a.clone()));
        assert_eq!(find_in(&b), Some(b.clone()));
        assert_eq!(find_in(&root), None);
        assert_eq!((default_dir(&root.join("A")), default_dir(&root)), (Some(a.clone()), None));
        // Retouch yok.
        assert_eq!(choose(&root, None), None);
        assert_eq!(choose(&root, Some(a.clone())), Some(Engine::Own(a.clone())));
        // Aynı klasör: bugünkü gibi Retouch'ın komutu.
        let line = vec!["cmd.exe".to_string(), "/c".into(), "start".into()];
        let theirs = || Some(Engine::Retouch(line.clone()));
        retouch(&root, json!({ "comfyui_launch": line, "comfyui_dir": a.to_string_lossy().to_uppercase() }));
        assert_eq!(choose(&root, Some(a.clone())), theirs());
        assert_eq!(choose(&root, None), theirs());
        assert_eq!(choose(&root, Some(b.clone())), Some(Engine::Own(b.clone())));
        // Retouch'ın bildiği klasör silinmiş.
        retouch(&root, json!({ "comfyui_launch": line, "comfyui_dir": root.join("gone") }));
        assert_eq!(choose(&root, None), None);
        // Yalnızca komut yazan eski ayar ve komutsuz varsayılan ayar.
        retouch(&root, json!({ "comfyui_launch": line }));
        assert_eq!(choose(&root, Some(a.clone())), theirs());
        retouch(&root, json!({ "comfyui_launch": [], "comfyui_dir": "" }));
        assert_eq!(choose(&root, None), None);
        assert_eq!(choose(&root, Some(a.clone())), Some(Engine::Own(a)));
    }

    #[test]
    fn own_start_uses_the_python_next_to_comfyui() {
        let root = crate::test_dir("engine-own");
        for d in ["data", "cache", "Portable/python_embeded"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let dir = comfy(root.join("Portable/ComfyUI"));
        let kinds = BTreeSet::from(["vae".to_string(), CUTOUT.into()]);
        let start = || Engine::Own(dir.clone()).command(&root, "127.0.0.1:8188", r"D:\My models", &kinds);
        assert_eq!(start().unwrap_err(), say!("e_engine_python", path = dir));
        fs::write(root.join("Portable/python_embeded/python.exe"), "").unwrap();
        let command = start().unwrap();
        let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args[..6], ["main.py", "--listen", "127.0.0.1", "--port", "8188", "--extra-model-paths-config"]);
        assert_eq!(command.get_current_dir(), Some(dir.as_path()));
        let paths: Value = serde_json::from_str(&fs::read_to_string(&args[6]).unwrap()).unwrap();
        assert_eq!(paths, json!({ "stippla_studio": { "base_path": r"D:\My models", "vae": "vae", "background_removal": "background_removal" } }));
    }
}
