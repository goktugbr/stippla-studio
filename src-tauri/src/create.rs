//! Oluştur sayfasının arka yüzü: görselleri bu bilgisayardaki ComfyUI'ye yaptırır ve `Create` klasöründe saklar.
//! Tauri'den bağımsızdır. ComfyUI'nin kendi çıktı klasörüne bir şey yazılmaz: sonuç geçici klasörden alınır.

use crate::i18n::say;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Motorun açılması için beklenen en uzun süre.
const START_LIMIT: Duration = Duration::from_secs(300);
/// Bu kadar boş kalınca modeller ekran kartının belleğinden çıkarılır.
const FREE_AFTER: Duration = Duration::from_secs(5 * 60);
/// Motorun kapandığına karar vermeden önce yanıtsız geçen süre.
const LOST_AFTER: Duration = Duration::from_secs(45);
const MAX_IMAGE: u64 = 200 << 20;
const MAX_COUNT: u32 = 4;
const KINDS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "bmp"];
/// Modellerin eğitildiği yaklaşık 1 megapiksellik boyutlar.
const SIZES: [(u32, u32); 7] = [(1024, 1024), (1216, 832), (832, 1216), (1152, 896), (896, 1152), (1344, 768), (768, 1344)];

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    /// Yazıdan görsel.
    Generate,
    /// Görseli yazılan talimata göre değiştirme.
    Edit,
    /// Arka planı kaldırma.
    Cutout,
    /// Büyütme.
    Upscale,
    /// Sayfada yapılır, burada yalnızca saklanır.
    Resize,
    Convert,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Model {
    /// RealVisXL: hızlı, yalnızca İngilizce tarif anlar.
    #[default]
    Photo,
    /// Qwen Image Edit: yavaş, Türkçe ve Almanca da anlar.
    Qwen,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Request {
    pub tool: Tool,
    pub model: Model,
    pub prompt: String,
    pub width: u32,
    pub height: u32,
    pub count: u32,
    pub scale: u32,
    /// Bilgisayardaki bir dosya ya da daha önce yapılmış bir görsel.
    pub source: Option<PathBuf>,
}

impl Default for Request {
    fn default() -> Self {
        Self { tool: Tool::Generate, model: Model::Photo, prompt: String::new(), width: 1024, height: 1024, count: 1, scale: 2, source: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub tool: Tool,
    pub model: Model,
    pub prompt: String,
    pub width: u32,
    pub height: u32,
    pub count: u32,
    pub scale: u32,
    pub source: Option<PathBuf>,
    /// `Create` klasöründeki dosya adları.
    pub files: Vec<String>,
    pub state: State,
    /// `say!` mesajı.
    pub step: String,
    /// 0-1; bilinmiyorsa eksi.
    pub progress: f64,
    pub error: String,
    pub time: u64,
}

impl Item {
    fn active(&self) -> bool {
        matches!(self.state, State::Queued | State::Running)
    }
}

type Emit = Box<dyn Fn(Value) + Send + Sync>;
/// Motoru başlatır; başlattıysa sürecini verir.
type Start = Box<dyn Fn() -> Result<Option<Child>, String> + Send + Sync>;

pub struct Create {
    /// Görsellerin klasörü.
    pub dir: PathBuf,
    list: PathBuf,
    host: String,
    agent: ureq::Agent,
    emit: Emit,
    start: Start,
    items: Mutex<Vec<Item>>,
    cancelled: Mutex<HashSet<u64>>,
    queue: mpsc::Sender<u64>,
}

#[derive(Debug, PartialEq)]
enum Stop {
    Cancelled,
    Failed(String),
}

impl From<String> for Stop {
    fn from(e: String) -> Self {
        Stop::Failed(e)
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
}

fn node(class: &str, inputs: Value) -> Value {
    json!({ "class_type": class, "inputs": inputs })
}

/// Sonucu veren düğüm: `PreviewImage` geçici klasöre yazar.
const OUT: &str = "9";
/// İlerlemesi gösterilen düğüm.
const DRAW: &str = "7";

/// ComfyUI'ye gönderilecek iş akışı.
fn graph(item: &Item, image: Option<&str>, seed: u64) -> Value {
    let load = |name: Option<&str>| node("LoadImage", json!({ "image": name.unwrap_or_default() }));
    match (item.tool, item.model) {
        (Tool::Generate, Model::Photo) => json!({
            "1": node("CheckpointLoaderSimple", json!({ "ckpt_name": "RealVisXL_V5.0_fp16.safetensors" })),
            "4": node("CLIPTextEncode", json!({ "clip": ["1", 1], "text": format!("{}, photo, natural light, highly detailed", item.prompt) })),
            "5": node("CLIPTextEncode", json!({ "clip": ["1", 1], "text": "nsfw, cartoon, anime, painting, illustration, text, watermark, logo, blurry, deformed, lowres" })),
            "6": node("EmptyLatentImage", json!({ "width": item.width, "height": item.height, "batch_size": 1 })),
            "7": node("KSampler", json!({ "model": ["1", 0], "positive": ["4", 0], "negative": ["5", 0], "latent_image": ["6", 0], "seed": seed, "steps": 25, "cfg": 5.0, "sampler_name": "dpmpp_2m", "scheduler": "karras", "denoise": 1.0 })),
            "8": node("VAEDecode", json!({ "samples": ["7", 0], "vae": ["1", 2] })),
            "9": node("PreviewImage", json!({ "images": ["8", 0] })),
        }),
        (Tool::Generate | Tool::Edit, _) => {
            let mut g = json!({
                "1": node("UNETLoader", json!({ "unet_name": "qwen_image_edit_2509_int8_convrot.safetensors", "weight_dtype": "default" })),
                "2": node("CLIPLoader", json!({ "clip_name": "qwen_2.5_vl_7b_fp8_scaled.safetensors", "type": "qwen_image", "device": "default" })),
                "3": node("VAELoader", json!({ "vae_name": "qwen_image_vae.safetensors" })),
                "12": node("LoraLoaderModelOnly", json!({ "model": ["1", 0], "lora_name": "Qwen-Image-Edit-2509-Lightning-4steps-V1.0-bf16.safetensors", "strength_model": 1.0 })),
                "13": node("ModelSamplingAuraFlow", json!({ "model": ["12", 0], "shift": 3.0 })),
                "14": node("CFGNorm", json!({ "model": ["13", 0], "strength": 1.0 })),
                "4": node("TextEncodeQwenImageEditPlus", json!({ "clip": ["2", 0], "vae": ["3", 0], "prompt": item.prompt })),
                "5": node("TextEncodeQwenImageEditPlus", json!({ "clip": ["2", 0], "vae": ["3", 0], "prompt": "" })),
                "6": node("EmptySD3LatentImage", json!({ "width": item.width, "height": item.height, "batch_size": 1 })),
                "7": node("KSampler", json!({ "model": ["14", 0], "positive": ["4", 0], "negative": ["5", 0], "latent_image": ["6", 0], "seed": seed, "steps": 4, "cfg": 1.0, "sampler_name": "euler", "scheduler": "simple", "denoise": 1.0 })),
                "8": node("VAEDecode", json!({ "samples": ["7", 0], "vae": ["3", 0] })),
                "9": node("PreviewImage", json!({ "images": ["8", 0] })),
            });
            if item.tool == Tool::Edit {
                g["10"] = load(image);
                g["15"] = node("FluxKontextImageScale", json!({ "image": ["10", 0] }));
                g["4"]["inputs"]["image1"] = json!(["15", 0]);
                g["5"]["inputs"]["image1"] = json!(["15", 0]);
                g["6"] = node("VAEEncode", json!({ "pixels": ["15", 0], "vae": ["3", 0] }));
            }
            g
        }
        (Tool::Cutout, _) => json!({
            "1": node("LoadBackgroundRemovalModel", json!({ "bg_removal_name": "birefnet.safetensors" })),
            "10": load(image),
            "7": node("RemoveBackground", json!({ "bg_removal_model": ["1", 0], "image": ["10", 0] })),
            "8": node("InvertMask", json!({ "mask": ["7", 0] })),
            "11": node("JoinImageWithAlpha", json!({ "image": ["10", 0], "alpha": ["8", 0] })),
            "9": node("PreviewImage", json!({ "images": ["11", 0] })),
        }),
        (Tool::Upscale | Tool::Resize | Tool::Convert, _) => json!({
            "1": node("UpscaleModelLoader", json!({ "model_name": if item.scale == 4 { "4x_DF2K_Redux_RealPLKSRLayerNorm_50k_fp16.safetensors" } else { "2x_DF2K_Redux_RealPLKSRLayerNorm_450k_fp16.safetensors" } })),
            "10": load(image),
            "7": node("ImageUpscaleWithModel", json!({ "upscale_model": ["1", 0], "image": ["10", 0] })),
            "9": node("PreviewImage", json!({ "images": ["7", 0] })),
        }),
    }
}

/// Dosya adı: tarifin ilk kelimeleri, yoksa kaynak dosyanın adı.
fn stem(prompt: &str, source: Option<&Path>, tool: &str) -> String {
    let text = if prompt.trim().is_empty() { source.and_then(|s| s.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() } else { prompt.into() };
    let mut out = String::new();
    for c in text.chars() {
        if out.chars().count() >= 48 {
            break;
        }
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    match (out.is_empty(), prompt.trim().is_empty()) {
        (true, _) => tool.into(),
        // Aynı kaynaktan yapılanlar birbirinden ayrılsın.
        (_, true) => format!("{out}-{tool}"),
        _ => out,
    }
}

fn kind(path: &Path) -> Option<String> {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).filter(|e| KINDS.contains(&e.as_str()))
}

fn encode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// `POST /prompt` yanıtındaki hatanın anlaşılır kısmı.
fn refusal(answer: &Value) -> String {
    let nodes = answer["node_errors"].as_object().into_iter().flatten();
    let detail = nodes.flat_map(|(_, n)| n["errors"].as_array().cloned().unwrap_or_default()).find_map(|e| e["details"].as_str().filter(|d| !d.is_empty()).map(String::from));
    detail.or_else(|| answer["error"]["message"].as_str().map(String::from)).unwrap_or_else(|| answer.to_string())
}

impl Create {
    /// `data`: listenin yazılacağı klasör. `host`: ComfyUI'nin adresi (yalnızca bu bilgisayar).
    pub fn new(root: &Path, data: &Path, host: &str, start: Start, emit: Emit) -> Arc<Self> {
        let list = data.join("create.json");
        let mut items: Vec<Item> = fs::read_to_string(&list).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        for item in items.iter_mut().filter(|i| i.active()) {
            item.state = State::Failed;
            item.error = say!("e_interrupted");
        }
        let agent = ureq::Agent::config_builder()
            // Bu bilgisayardaki adrese vekil sunucu üzerinden gidilmez.
            .proxy(None)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(120)))
            .build()
            .into();
        let (queue, waiting) = mpsc::channel();
        let create = Arc::new(Self {
            dir: root.join("Create"),
            list,
            host: host.into(),
            agent,
            emit,
            start,
            items: Mutex::new(items),
            cancelled: Mutex::default(),
            queue,
        });
        let worker = Arc::downgrade(&create);
        std::thread::spawn(move || {
            let mut loaded = false;
            loop {
                match waiting.recv_timeout(FREE_AFTER) {
                    Ok(id) => {
                        let Some(create) = worker.upgrade() else { return };
                        create.work(id);
                        loaded = true;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let Some(create) = worker.upgrade() else { return };
                        if std::mem::take(&mut loaded) {
                            create.free();
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        create
    }

    pub fn busy(&self) -> bool {
        lock(&self.items).iter().any(Item::active)
    }

    /// En yeni önce. Diskten silinmiş görseller listelenmez.
    pub fn state(&self) -> Value {
        let items = lock(&self.items);
        let shown: Vec<_> = items
            .iter()
            .rev()
            .filter_map(|i| {
                let files: Vec<_> = i.files.iter().filter(|f| self.dir.join(f).is_file()).cloned().collect();
                (i.state != State::Done || !files.is_empty()).then(|| Item { files, ..i.clone() })
            })
            .collect();
        json!({ "dir": self.dir, "items": shown })
    }

    fn save(&self, items: &[Item]) {
        let write = || -> std::io::Result<()> {
            let tmp = self.list.with_extension("tmp");
            fs::write(&tmp, serde_json::to_string_pretty(items)?)?;
            fs::rename(&tmp, &self.list)
        };
        if let Err(e) = write() {
            eprintln!("cannot save the list of pictures: {e}");
        }
    }

    fn add(&self, items: &mut Vec<Item>, request: Request, state: State, files: Vec<String>) -> Item {
        let id = (now().as_millis() as u64).max(items.last().map_or(0, |i| i.id + 1));
        let Request { tool, model, prompt, width, height, count, scale, source } = request;
        let item = Item { id, tool, model, prompt, width, height, count, scale, source, files, state, step: say!("create_waiting"), progress: -1.0, error: String::new(), time: now().as_secs() };
        items.push(item.clone());
        self.save(items);
        item
    }

    pub fn run(&self, mut request: Request) -> Result<u64, String> {
        request.prompt = request.prompt.trim().chars().take(4000).collect();
        request.count = request.count.clamp(1, MAX_COUNT);
        match request.tool {
            Tool::Resize | Tool::Convert => return Err(say!("e_command")),
            Tool::Generate | Tool::Edit if request.prompt.is_empty() => return Err(say!("e_create_prompt")),
            Tool::Generate if !SIZES.contains(&(request.width, request.height)) => return Err(say!("e_command")),
            Tool::Generate => request.source = None,
            Tool::Edit | Tool::Cutout | Tool::Upscale => {
                check_source(request.source.as_deref().ok_or_else(|| say!("e_create_source"))?)?;
                request.scale = if request.scale == 4 { 4 } else { 2 };
                if request.tool != Tool::Edit {
                    request.count = 1;
                    request.prompt.clear();
                }
            }
        }
        let item = {
            let mut items = lock(&self.items);
            self.add(&mut items, request, State::Queued, Vec::new())
        };
        (self.emit)(json!(item));
        self.queue.send(item.id).map_err(|e| e.to_string())?;
        Ok(item.id)
    }

    pub fn cancel(&self, id: u64) {
        lock(&self.cancelled).insert(id);
        // Sıradaki iş hemen kapanır, süren iş kendi döngüsünde durur.
        self.change(id, |i| {
            if i.state == State::Queued {
                i.state = State::Cancelled;
            }
        });
    }

    /// Kaydı ve görsellerini siler.
    pub fn delete(&self, id: u64) -> Result<(), String> {
        let mut items = lock(&self.items);
        let Some(at) = items.iter().position(|i| i.id == id && !i.active()) else { return Err(say!("e_create_gone")) };
        for file in &items[at].files {
            match fs::remove_file(self.dir.join(file)) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(say!("e_create_delete", error = e.to_string())),
                _ => {}
            }
        }
        items.remove(at);
        self.save(&items);
        Ok(())
    }

    pub fn file(&self, id: u64, index: usize) -> Result<PathBuf, String> {
        let items = lock(&self.items);
        items.iter().find(|i| i.id == id).and_then(|i| i.files.get(index)).map(|f| self.dir.join(f)).filter(|p| p.is_file()).ok_or_else(|| say!("e_create_gone"))
    }

    /// Sayfanın kendi yaptığı görseli (boyutlandırma, dönüştürme) saklar.
    pub fn keep(&self, tool: Tool, source: PathBuf, width: u32, height: u32, bytes: &[u8]) -> Result<u64, String> {
        let end = match bytes {
            [0x89, b'P', b'N', b'G', ..] => "png",
            [0xff, 0xd8, 0xff, ..] => "jpg",
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "webp",
            _ => return Err(say!("e_create_format")),
        };
        if !matches!(tool, Tool::Resize | Tool::Convert) {
            return Err(say!("e_command"));
        }
        let file = self.write(&stem("", Some(&source), if tool == Tool::Resize { "resized" } else { "converted" }), end, bytes)?;
        let mut items = lock(&self.items);
        let item = self.add(&mut items, Request { tool, source: Some(source), width, height, ..Request::default() }, State::Done, vec![file]);
        drop(items);
        (self.emit)(json!(item));
        Ok(item.id)
    }

    /// Var olan bir dosyanın üzerine yazmaz.
    fn write(&self, stem: &str, end: &str, bytes: &[u8]) -> Result<String, String> {
        let failed = |e: std::io::Error| say!("e_create_save", error = e.to_string());
        fs::create_dir_all(&self.dir).map_err(failed)?;
        for n in 1.. {
            let name = if n == 1 { format!("{stem}.{end}") } else { format!("{stem}-{n}.{end}") };
            match fs::OpenOptions::new().write(true).create_new(true).open(self.dir.join(&name)) {
                Ok(mut f) => {
                    if let Err(e) = f.write_all(bytes) {
                        drop(f);
                        let _ = fs::remove_file(self.dir.join(&name));
                        return Err(failed(e));
                    }
                    return Ok(name);
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(failed(e)),
            }
        }
        unreachable!()
    }

    fn change(&self, id: u64, f: impl FnOnce(&mut Item)) {
        let mut items = lock(&self.items);
        let Some(item) = items.iter_mut().find(|i| i.id == id) else { return };
        let before = item.state;
        f(item);
        let copy = item.clone();
        // İlerleme diske yazılmaz.
        if copy.state != before || !copy.active() {
            self.save(&items);
        }
        drop(items);
        (self.emit)(json!(copy));
    }

    fn work(&self, id: u64) {
        let Some(item) = lock(&self.items).iter().find(|i| i.id == id).cloned() else { return };
        if item.state == State::Queued {
            self.change(id, |i| i.state = State::Running);
            let result = self.make(&item);
            self.change(id, |i| match result {
                Ok(()) => i.state = State::Done,
                // Yapılmış olanlar kalsın.
                Err(Stop::Cancelled) => i.state = if i.files.is_empty() { State::Cancelled } else { State::Done },
                Err(Stop::Failed(e)) => {
                    i.state = State::Failed;
                    i.error = e;
                }
            });
        }
        lock(&self.cancelled).remove(&id);
    }

    fn check(&self, id: u64) -> Result<(), Stop> {
        if lock(&self.cancelled).contains(&id) { Err(Stop::Cancelled) } else { Ok(()) }
    }

    fn step(&self, id: u64, step: String, progress: f64) {
        let same = lock(&self.items).iter().any(|i| i.id == id && i.step == step && (i.progress - progress).abs() < 0.005);
        if !same {
            self.change(id, |i| (i.step, i.progress) = (step, progress));
        }
    }

    fn make(&self, item: &Item) -> Result<(), Stop> {
        self.wake(item.id)?;
        self.check(item.id)?;
        let image = item.source.as_deref().map(|s| self.upload(item.id, s)).transpose()?;
        let first = now().as_nanos() as u64 >> 12;
        for n in 0..item.count {
            let bytes = self.draw(item, &graph(item, image.as_deref(), first + u64::from(n)), n)?;
            let tool = match item.tool {
                Tool::Cutout => "cutout",
                Tool::Upscale => "upscaled",
                Tool::Edit => "edited",
                _ => "picture",
            };
            let file = self.write(&stem(&item.prompt, item.source.as_deref(), tool), "png", &bytes)?;
            self.change(item.id, |i| i.files.push(file));
        }
        Ok(())
    }

    fn alive(&self) -> bool {
        self.host.parse().is_ok_and(|a| TcpStream::connect_timeout(&a, Duration::from_millis(500)).is_ok()) && self.get("/system_stats").is_ok()
    }

    /// Motor kapalıysa başlatır ve hazır olmasını bekler.
    fn wake(&self, id: u64) -> Result<(), Stop> {
        if self.alive() {
            return Ok(());
        }
        self.step(id, say!("create_starting"), -1.0);
        let mut child = (self.start)()?;
        let begin = Instant::now();
        while begin.elapsed() < START_LIMIT {
            self.check(id)?;
            std::thread::sleep(Duration::from_secs(1));
            if self.alive() {
                return Ok(());
            }
            // Eksik bir şey yüzünden hemen kapandıysa süre dolana kadar beklenmez.
            if child.as_mut().is_some_and(|c| !matches!(c.try_wait(), Ok(None))) {
                return Err(Stop::Failed(say!("e_create_closed")));
            }
        }
        Err(Stop::Failed(say!("e_create_engine")))
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.host)
    }

    fn get_bytes(&self, path: &str) -> Result<Vec<u8>, String> {
        let lost = |e: ureq::Error| say!("e_create_lost", error = e.to_string());
        let mut answer = self.agent.get(self.url(path)).call().map_err(lost)?;
        if !answer.status().is_success() {
            return Err(say!("e_create_lost", error = answer.status().to_string()));
        }
        answer.body_mut().with_config().limit(MAX_IMAGE * 4).read_to_vec().map_err(lost)
    }

    fn get(&self, path: &str) -> Result<Value, String> {
        serde_json::from_slice(&self.get_bytes(path)?).map_err(|e| say!("e_create_lost", error = e.to_string()))
    }

    /// Durum koduna bakmaz: ComfyUI hatanın nedenini gövdede yazar.
    fn post(&self, path: &str, kind: &str, body: &[u8]) -> Result<Value, String> {
        let lost = |e: ureq::Error| say!("e_create_lost", error = e.to_string());
        let mut answer = self.agent.post(self.url(path)).header("Content-Type", kind).send(body).map_err(lost)?;
        let text = answer.body_mut().read_to_vec().map_err(lost)?;
        Ok(serde_json::from_slice(&text).unwrap_or(Value::Null))
    }

    fn post_json(&self, path: &str, body: &Value) -> Result<Value, String> {
        self.post(path, "application/json", body.to_string().as_bytes())
    }

    /// Kaynağı motorun geçici klasörüne gönderir; `LoadImage` için adını döndürür.
    fn upload(&self, id: u64, source: &Path) -> Result<String, String> {
        let end = check_source(source)?;
        let bytes = fs::read(source).map_err(|e| say!("e_create_read", error = e.to_string()))?;
        let mark = format!("stippla{id:x}");
        let mut body = Vec::with_capacity(bytes.len() + 512);
        for (name, value) in [("type", "temp"), ("overwrite", "true")] {
            body.extend(format!("--{mark}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").bytes());
        }
        body.extend(format!("--{mark}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"stippla-{id}.{end}\"\r\nContent-Type: application/octet-stream\r\n\r\n").bytes());
        body.extend(bytes);
        body.extend(format!("\r\n--{mark}--\r\n").bytes());
        let answer = self.post("/upload/image", &format!("multipart/form-data; boundary={mark}"), &body)?;
        let name = answer["name"].as_str().ok_or_else(|| say!("e_create_read", error = answer.to_string()))?;
        Ok(format!("{name} [temp]"))
    }

    /// Tek bir görsel: işi sıraya koyar, ilerlemeyi izler, sonucu indirir.
    fn draw(&self, item: &Item, graph: &Value, n: u32) -> Result<Vec<u8>, Stop> {
        let client = format!("stippla-{}-{n}", item.id);
        // Bağlantı işten önce kurulur ki ilk olaylar kaçmasın. Kurulamazsa iş ilerleme çubuğu olmadan sürer.
        let mut events = self.listen(&client);
        let answer = self.post_json("/prompt", &json!({ "prompt": graph, "client_id": client }))?;
        let Some(prompt) = answer["prompt_id"].as_str() else { return Err(Stop::Failed(say!("e_create_refused", error = refusal(&answer)))) };
        self.step(item.id, say!("create_waiting"), -1.0);
        let (mut seen, mut asked) = (Instant::now(), Instant::now());
        let several = item.count > 1;
        let step = |key: &str, share: f64| {
            let progress = if share < 0.0 { share } else { (f64::from(n) + share) / f64::from(item.count) };
            let text = match (key, several) {
                ("drawing", true) => say!("create_drawing_many", n = n + 1, count = item.count),
                ("drawing", false) => say!("create_drawing"),
                _ => say!("create_loading"),
            };
            self.step(item.id, text, progress);
        };
        loop {
            if let Err(stop) = self.check(item.id) {
                // İkisi de yalnızca bu işi etkiler; başka uygulamaların işleri sürer.
                let _ = self.post_json("/queue", &json!({ "delete": [prompt] }));
                let _ = self.post_json("/interrupt", &json!({ "prompt_id": prompt }));
                return Err(stop);
            }
            let event = match &mut events {
                Some(socket) => match socket.read() {
                    Ok(tungstenite::Message::Text(t)) => serde_json::from_str(&t).unwrap_or(Value::Null),
                    Ok(_) => Value::Null,
                    Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Value::Null,
                    Err(_) => {
                        events = None;
                        Value::Null
                    }
                },
                None => {
                    std::thread::sleep(Duration::from_millis(500));
                    Value::Null
                }
            };
            let data = &event["data"];
            let mut finished = false;
            if data["prompt_id"] == prompt {
                match event["type"].as_str().unwrap_or_default() {
                    "execution_start" => step("loading", -1.0),
                    "executing" if data["node"] == DRAW => step("drawing", if item.count > 1 { 0.0 } else { -1.0 }),
                    "progress" if data["node"] == DRAW => step("drawing", data["value"].as_f64().unwrap_or(0.0) / data["max"].as_f64().unwrap_or(1.0).max(1.0)),
                    "execution_success" | "execution_error" | "execution_interrupted" => finished = true,
                    _ => {}
                }
            }
            // Olay kaçmış olabilir: arada bir geçmişe de bakılır.
            if !finished && asked.elapsed() < Duration::from_secs(3) {
                continue;
            }
            asked = Instant::now();
            match self.get(&format!("/history/{prompt}")) {
                Ok(history) => {
                    seen = Instant::now();
                    if let Some(entry) = history.get(prompt) {
                        return self.result(entry);
                    }
                }
                Err(_) if seen.elapsed() < LOST_AFTER => {}
                Err(e) => return Err(Stop::Failed(e)),
            }
        }
    }

    fn result(&self, entry: &Value) -> Result<Vec<u8>, Stop> {
        let image = &entry["outputs"][OUT]["images"][0];
        if let Some(name) = image["filename"].as_str() {
            let part = |key: &str| encode(image[key].as_str().unwrap_or_default());
            return Ok(self.get_bytes(&format!("/view?filename={}&subfolder={}&type={}", encode(name), part("subfolder"), part("type")))?);
        }
        let messages = entry["status"]["messages"].as_array().cloned().unwrap_or_default();
        if messages.iter().any(|m| m[0] == "execution_interrupted") {
            return Err(Stop::Cancelled);
        }
        let error = messages.iter().find(|m| m[0] == "execution_error").and_then(|m| m[1]["exception_message"].as_str()).unwrap_or_default().trim().to_string();
        let lower = error.to_lowercase();
        Err(Stop::Failed(if lower.contains("out of memory") || lower.contains("allocation") { say!("e_create_memory") } else { say!("e_create_failed", error = error) }))
    }

    fn listen(&self, client: &str) -> Option<tungstenite::WebSocket<TcpStream>> {
        let stream = TcpStream::connect_timeout(&self.host.parse().ok()?, Duration::from_secs(5)).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        let (socket, _) = tungstenite::client(format!("ws://{}/ws?clientId={client}", self.host), stream).ok()?;
        socket.get_ref().set_read_timeout(Some(Duration::from_millis(500))).ok()?;
        Some(socket)
    }

    /// Kullanıcı istedi: iş sürmüyorsa ekran kartını hemen boşaltır.
    pub fn release(&self) -> Result<(), String> {
        if self.busy() {
            return Err(say!("e_create_busy"));
        }
        if self.alive() {
            self.free();
        }
        Ok(())
    }

    /// Ekran kartı belleğini bırakır; başka bir uygulama motoru kullanıyorsa dokunmaz.
    fn free(&self) {
        let Ok(queue) = self.get("/queue") else { return };
        let empty = |key: &str| queue[key].as_array().is_some_and(Vec::is_empty);
        if empty("queue_running") && empty("queue_pending") {
            let _ = self.post_json("/free", &json!({ "unload_models": true, "free_memory": true }));
        }
    }
}

/// Okunabilir bir görsel mi? Uzantısını döndürür.
fn check_source(path: &Path) -> Result<String, String> {
    let end = kind(path).ok_or_else(|| say!("e_create_format"))?;
    let size = fs::metadata(path).ok().filter(|m| m.is_file()).ok_or_else(|| say!("e_create_gone"))?.len();
    if size > MAX_IMAGE { Err(say!("e_create_big")) } else { Ok(end) }
}

/// Sayfada göstermek için kaynak görsel.
pub fn read_source(path: &Path) -> Result<Vec<u8>, String> {
    check_source(path)?;
    let mut bytes = Vec::new();
    fs::File::open(path).and_then(|mut f| f.read_to_end(&mut bytes)).map_err(|e| say!("e_create_read", error = e.to_string()))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nresult";

    #[derive(Default)]
    struct Fake {
        /// Gelen istekler: "POST /prompt" ve gövdeleri.
        log: Mutex<Vec<(String, String)>>,
        /// `/history` yanıtı; `None` ise iş hiç bitmez.
        entry: Mutex<Option<Value>>,
        refuse: Mutex<Option<Value>>,
    }

    impl Fake {
        fn asked(&self, what: &str) -> Vec<String> {
            lock(&self.log).iter().filter(|l| l.0.starts_with(what)).map(|l| l.1.clone()).collect()
        }
    }

    fn done() -> Value {
        json!({ "outputs": { "9": { "images": [{ "filename": "a b.png", "subfolder": "", "type": "temp" }] } } })
    }

    /// ComfyUI'nin kullanılan adreslerini taklit eder.
    fn engine() -> (String, Arc<Fake>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = server.local_addr().unwrap().to_string();
        let fake = Arc::new(Fake { entry: Mutex::new(Some(done())), ..Fake::default() });
        let shared = fake.clone();
        std::thread::spawn(move || {
            for stream in server.incoming().flatten() {
                let fake = shared.clone();
                std::thread::spawn(move || serve(stream, &fake));
            }
        });
        (host, fake)
    }

    fn serve(stream: TcpStream, fake: &Fake) {
        let mut head = [0u8; 8];
        if stream.peek(&mut head).unwrap_or(0) == 0 {
            return;
        }
        if head.starts_with(b"GET /ws") {
            let mut socket = tungstenite::accept(stream).unwrap();
            for event in [json!({ "type": "execution_start", "data": { "prompt_id": "p1" } }), json!({ "type": "progress", "data": { "prompt_id": "p1", "node": "7", "value": 5, "max": 10 } }), json!({ "type": "progress", "data": { "prompt_id": "other", "node": "7", "value": 9, "max": 10 } })] {
                std::thread::sleep(Duration::from_millis(60));
                let _ = socket.send(tungstenite::Message::text(event.to_string()));
            }
            if lock(&fake.entry).is_some() {
                let _ = socket.send(tungstenite::Message::text(json!({ "type": "execution_success", "data": { "prompt_id": "p1" } }).to_string()));
            }
            std::thread::sleep(Duration::from_secs(3));
            return;
        }
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut size = 0;
        loop {
            let mut h = String::new();
            reader.read_line(&mut h).unwrap();
            if let Some(n) = h.to_lowercase().strip_prefix("content-length:") {
                size = n.trim().parse().unwrap();
            }
            if h.trim().is_empty() {
                break;
            }
        }
        let mut body = vec![0; size];
        reader.read_exact(&mut body).unwrap();
        let what = line.rsplit_once(' ').unwrap().0.to_string();
        lock(&fake.log).push((what.clone(), String::from_utf8_lossy(&body).into_owned()));
        let answer = match what.as_str() {
            "POST /prompt" => lock(&fake.refuse).clone().unwrap_or(json!({ "prompt_id": "p1" })).to_string().into_bytes(),
            "POST /upload/image" => json!({ "name": "up.png" }).to_string().into_bytes(),
            "GET /history/p1" => lock(&fake.entry).clone().map_or(json!({}), |e| json!({ "p1": e })).to_string().into_bytes(),
            "GET /queue" => json!({ "queue_running": [], "queue_pending": [] }).to_string().into_bytes(),
            w if w.starts_with("GET /view") => PNG.to_vec(),
            _ => b"{}".to_vec(),
        };
        let mut stream = reader.into_inner();
        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", answer.len());
        let _ = stream.write_all(&answer);
    }

    fn create(name: &str, host: &str) -> (Arc<Create>, PathBuf, Arc<Mutex<Vec<Value>>>) {
        let root = crate::test_dir(name);
        let sent: Arc<Mutex<Vec<Value>>> = Arc::default();
        let log = sent.clone();
        (Create::new(&root, &root, host, Box::new(|| Err("no engine".into())), Box::new(move |v| lock(&log).push(v))), root, sent)
    }

    fn wait(create: &Create, id: u64) -> Item {
        for _ in 0..200 {
            let item = lock(&create.items).iter().find(|i| i.id == id).cloned().unwrap();
            if !item.active() {
                return item;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the job never ended");
    }

    #[test]
    fn makes_pictures_and_reports_progress() {
        let (host, fake) = engine();
        let (create, root, sent) = create("create-run", &host);
        let id = create.run(Request { prompt: "  A Lake: house!  ".into(), count: 2, width: 1216, height: 832, ..Request::default() }).unwrap();
        let item = wait(&create, id);
        assert_eq!((item.state, item.files.clone()), (State::Done, vec!["a-lake-house.png".to_string(), "a-lake-house-2.png".into()]), "{}", item.error);
        assert_eq!(fs::read(create.file(id, 1).unwrap()).unwrap(), PNG);
        // İlk görselin yarısı, iki görselin dörtte biridir; başka işin ilerlemesi sayılmaz.
        let shares: Vec<f64> = lock(&sent).iter().map(|v| v["progress"].as_f64().unwrap()).collect();
        assert!(shares.contains(&0.25) && shares.contains(&0.75) && !shares.contains(&0.45), "{shares:?}");
        let prompts = fake.asked("POST /prompt");
        assert_eq!(prompts.len(), 2);
        let seed = |p: &str| serde_json::from_str::<Value>(p).unwrap()["prompt"]["7"]["inputs"]["seed"].as_u64().unwrap();
        assert_eq!(seed(&prompts[1]), seed(&prompts[0]) + 1);
        assert_eq!(fake.asked("GET /view?filename=a%20b.png&subfolder=&type=temp").len(), 2);
        // Yeniden açılınca liste durur; silinince dosyalar da gider.
        let again = Create::new(&root, &root, &host, Box::new(|| Ok(None)), Box::new(|_| {}));
        assert_eq!(again.state()["items"][0]["files"].as_array().unwrap().len(), 2);
        again.delete(id).unwrap();
        assert_eq!(fs::read_dir(&again.dir).unwrap().count(), 0);
        assert!(again.file(id, 0).is_err());
    }

    #[test]
    fn sends_the_source_and_keeps_it() {
        let (host, fake) = engine();
        let (create, root, _) = create("create-edit", &host);
        let source = root.join("Ev Foto\u{11f}raf\u{131}.PNG");
        fs::write(&source, PNG).unwrap();
        let id = create.run(Request { tool: Tool::Cutout, source: Some(source.clone()), count: 3, ..Request::default() }).unwrap();
        let item = wait(&create, id);
        assert_eq!(item.files, ["ev-foto\u{11f}raf\u{131}-cutout.png"], "{}", item.error);
        assert!(source.is_file());
        let upload = &fake.asked("POST /upload/image")[0];
        assert!(upload.contains("name=\"type\"\r\n\r\ntemp") && upload.contains(&format!("filename=\"stippla-{id}.png\"")));
        assert!(fake.asked("POST /prompt")[0].contains("up.png [temp]"));
    }

    #[test]
    fn cancel_stops_only_this_job() {
        let (host, fake) = engine();
        *lock(&fake.entry) = None;
        let (create, _, _) = create("create-cancel", &host);
        let id = create.run(Request { prompt: "x".into(), ..Request::default() }).unwrap();
        let second = create.run(Request { prompt: "y".into(), ..Request::default() }).unwrap();
        assert!(create.busy());
        create.cancel(second);
        while fake.asked("POST /prompt").is_empty() {
            std::thread::sleep(Duration::from_millis(20));
        }
        create.cancel(id);
        assert_eq!(wait(&create, id).state, State::Cancelled);
        assert_eq!(wait(&create, second).state, State::Cancelled);
        assert_eq!(fake.asked("POST /interrupt"), [json!({ "prompt_id": "p1" }).to_string()]);
        assert_eq!(fake.asked("POST /prompt").len(), 1);
    }

    #[test]
    fn explains_failures() {
        let (host, fake) = engine();
        let (create, _, _) = create("create-fail", &host);
        let run = || wait(&create, create.run(Request { prompt: "x".into(), ..Request::default() }).unwrap()).error;
        *lock(&fake.refuse) = Some(json!({ "error": { "message": "bad" }, "node_errors": { "1": { "errors": [{ "details": "no such model" }] } } }));
        assert_eq!(run(), say!("e_create_refused", error = "no such model"));
        *lock(&fake.refuse) = None;
        let failed = |text: &str| Some(json!({ "outputs": {}, "status": { "messages": [["execution_error", { "exception_message": text }]] } }));
        *lock(&fake.entry) = failed("CUDA Out of memory.");
        assert_eq!(run(), say!("e_create_memory"));
        *lock(&fake.entry) = failed("boom\n");
        assert_eq!(run(), say!("e_create_failed", error = "boom"));
        // Motor kapalı ve başlatılamıyor.
        let (closed, _, _) = super::tests::create("create-off", "127.0.0.1:9");
        assert_eq!(wait(&closed, closed.run(Request { prompt: "x".into(), ..Request::default() }).unwrap()).error, "no engine");
    }

    #[test]
    fn a_closed_engine_is_noticed_at_once() {
        let root = crate::test_dir("create-closed");
        let start = || crate::system::hidden("cmd.exe").args(["/c", "exit 1"]).spawn().map(Some).map_err(|e| e.to_string());
        let create = Create::new(&root, &root, "127.0.0.1:9", Box::new(start), Box::new(|_| {}));
        let id = create.run(Request { prompt: "x".into(), ..Request::default() }).unwrap();
        assert_eq!(wait(&create, id).error, say!("e_create_closed"));
    }

    #[test]
    fn refuses_bad_requests() {
        let (create, root, _) = create("create-bad", "127.0.0.1:9");
        assert_eq!(create.run(Request { prompt: " ".into(), ..Request::default() }), Err(say!("e_create_prompt")));
        assert!(create.run(Request { prompt: "x".into(), width: 9000, ..Request::default() }).is_err());
        assert_eq!(create.run(Request { tool: Tool::Upscale, ..Request::default() }), Err(say!("e_create_source")));
        let text = root.join("a.txt");
        fs::write(&text, "x").unwrap();
        assert_eq!(create.run(Request { tool: Tool::Upscale, source: Some(text.clone()), ..Request::default() }), Err(say!("e_create_format")));
        assert!(read_source(&text).is_err());
        assert!(create.keep(Tool::Convert, text, 1, 1, b"MZ program").is_err());
        assert!(!create.busy());
    }

    #[test]
    fn keeps_page_results_without_overwriting() {
        let (create, _, sent) = create("create-keep", "127.0.0.1:9");
        let keep = || create.keep(Tool::Resize, "C/Foto.jpg".into(), 10, 20, PNG).unwrap();
        let ids = [keep(), keep()];
        assert_ne!(ids[0], ids[1]);
        assert!(create.file(ids[0], 0).unwrap().ends_with("foto-resized.png"));
        assert!(create.file(ids[1], 0).unwrap().ends_with("foto-resized-2.png"));
        assert_eq!(lock(&sent).len(), 2);
    }

    #[test]
    fn names_are_safe() {
        assert_eq!(stem("../..\\evil: <a>?", None, "picture"), "evil-a");
        assert_eq!(stem("!!!", None, "picture"), "picture");
        assert!(stem(&"uzun ".repeat(50), None, "picture").chars().count() <= 48);
        assert_eq!(encode("a b/\u{15f}"), "a%20b%2F%C5%9F");
    }

    #[test]
    fn graphs_are_complete() {
        // Her bağlantı var olan bir düğüme gitmeli.
        static LINKS: AtomicUsize = AtomicUsize::new(0);
        for (tool, model) in [(Tool::Generate, Model::Photo), (Tool::Generate, Model::Qwen), (Tool::Edit, Model::Qwen), (Tool::Cutout, Model::Photo), (Tool::Upscale, Model::Photo)] {
            let item = Item { id: 1, tool, model, prompt: "p".into(), width: 1024, height: 1024, count: 1, scale: 2, source: None, files: vec![], state: State::Queued, step: String::new(), progress: 0.0, error: String::new(), time: 0 };
            let g = graph(&item, Some("a.png"), 1);
            assert!(g[OUT].is_object() && g[DRAW].is_object());
            for n in g.as_object().unwrap().values() {
                for link in n["inputs"].as_object().unwrap().values().filter_map(Value::as_array) {
                    assert!(g[link[0].as_str().unwrap()].is_object(), "{tool:?}: {link:?}");
                    LINKS.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        assert!(LINKS.load(Ordering::Relaxed) > 40);
    }
}
