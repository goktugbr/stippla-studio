mod catalog;
mod core;
mod create;
mod download;
mod i18n;
mod engine;
mod online;
mod packages;
mod setup;
mod shelf;
mod starting;
mod system;
mod version;
mod window;

use crate::core::{Action, Core, Settings};
use crate::create::{Create, Request, Tool};
use crate::i18n::say;
use crate::setup::First;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::ipc::Response;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_opener::OpenerExt;

/// Deneme derlemesi başka bir ad ve sürümle yapılır: gerçek kurulumun kayıtlarına ve programına dokunmaz.
pub(crate) const PRODUCT: &str = match option_env!("STIPPLA_PRODUCT") {
    Some(name) => name,
    None => "Stippla Studio",
};
pub(crate) const VERSION: &str = match option_env!("STIPPLA_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

type Shared<'a> = State<'a, Arc<Core>>;

/// Pencerenin ve bildirim alanı simgesinin durumu.
#[derive(Default)]
struct Ui {
    /// Pencere oluşturuluyor ya da oluşturuldu. Gizli başlatmada ilk açılışa kadar pencere hiç yoktur.
    created: AtomicBool,
    /// Pencere ilk kez gösterildi.
    shown: AtomicBool,
    /// Sayfa olayları dinliyor.
    ready: AtomicBool,
    /// Yalnızca bildirim alanında.
    hidden: AtomicBool,
    /// Sayfa hazır olunca gönderilecek olay.
    pending: Mutex<Option<(&'static str, Value)>>,
    /// Simgenin şimdiki menüsü, ipucu ve görüntüsü (açık görev çubuğu mu, boyut).
    tray: Mutex<(String, String, Option<(bool, u32)>)>,
    clicks: Clicks,
    /// Yavaş açılışta görünen küçük pencere.
    starting: Mutex<Option<starting::Starting>>,
}

/// Çift tıklama Windows'tan "tıklama, çift tıklama, tıklama" diye gelir; sonuncusu pencereyi geri gizlemesin.
#[derive(Default)]
struct Clicks(AtomicBool);

impl Clicks {
    fn double(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    /// Bu tıklama işlensin mi?
    fn single(&self) -> bool {
        !self.0.swap(false, Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    /// Pencereyi aç.
    Window,
    /// Pencere açmadan bildirim alanında başla.
    Hidden,
    /// Pencere öndeyse gizle, değilse aç: simgeye tıklamakla aynı.
    Toggle,
    /// Çalışan kopyayı kapat.
    Quit,
}

/// Kendini yeniden başlatırken durumu yeni sürece taşır; ilk açılıştaki seçeneklerin önüne geçer.
pub(crate) const HIDDEN_VAR: &str = "STIPPLA_HIDDEN";

fn mode(args: &[String], hidden: Option<&str>) -> Mode {
    match hidden {
        Some("1") => return Mode::Hidden,
        Some(_) => return Mode::Window,
        None => {}
    }
    let has = |name: &str| args.iter().skip(1).any(|a| a == name);
    if has("--quit") {
        Mode::Quit
    } else if has("--hidden") {
        Mode::Hidden
    } else if has("--toggle") {
        Mode::Toggle
    } else {
        Mode::Window
    }
}

/// İlki Tauri'nin varsayılanı. Ekran kartı süreci açılışı ~0,4 sn geciktirir ve görüntü belleği
/// kullanır; bu sade arayüzün ona ihtiyacı yok, bellek çizim ve yapay zekâ programlarına kalsın.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disable-gpu";
/// Arayüz `ready` demezse pencerenin yine de açılacağı süre.
/// Microsoft'un WebView2 indirme sayfası.
const WEBVIEW_PAGE: &str = "https://developer.microsoft.com/microsoft-edge/webview2/";
const SHOW_ANYWAY: Duration = Duration::from_secs(4);
/// Denetim zamanının gelip gelmediğine bakma aralığı; denetimin kendisi günde bir kezdir.
const LOOK_EVERY: Duration = Duration::from_secs(10 * 60);

#[tauri::command(async)]
fn snapshot(app: AppHandle) -> Value {
    if let Some(core) = core_of(&app) {
        return core.snapshot();
    }
    json!({ "setup": lock(&app.state::<Mutex<First>>()).json(), "version": VERSION })
}

/// İlk ekranda klasör seçimi.
#[tauri::command(async)]
fn choose_root(app: AppHandle, dir: PathBuf) -> Result<(), String> {
    lock(&app.state::<Mutex<First>>()).choose_folder(&dir)
}

/// Paket klasörü seçimi: ilk ekranda ya da Ayarlar'da.
#[tauri::command(async)]
fn choose_packages(app: AppHandle, dir: PathBuf) -> Result<(), String> {
    let Some(core) = core_of(&app) else { return lock(&app.state::<Mutex<First>>()).choose_packages(&dir) };
    let dir = setup::read_packages(&dir)?;
    setup::save_packages(&dir)?;
    core.use_packages(dir);
    Ok(())
}

/// İlk ekranı bitirir: kök klasörü hazırlar ve seçilen uygulamaları sıraya koyar.
#[tauri::command(async)]
fn finish_setup(app: AppHandle, apps: Vec<String>, theme: String, language: String) -> Result<(), String> {
    // Kilit sonuna dek tutulur: çift tıklama ikinci kez başlatmasın.
    let first = app.state::<Mutex<First>>();
    let first = lock(&first);
    if core_of(&app).is_some() {
        return Ok(());
    }
    let core = start_core(&app, first.finish()?)?;
    core.use_online(first.online());
    core.save_settings(Settings { theme, language, ..core.settings() })?;
    apps.iter().try_for_each(|id| core.start_job(id, Action::Install).map(|_| ()))
}

/// Uygulama listesi, güncellemeler ya da ilk ekran göründü. `again`: ilk ekrandaki "Yeniden dene".
#[tauri::command(async)]
fn page_shown(app: AppHandle, again: bool) {
    if let Some(core) = core_of(&app) {
        return core.check_if_due();
    }
    let first = app.state::<Mutex<First>>();
    let Some(before) = lock(&first).look_online(core::now(), again) else { return };
    let found = before.refresh(&online::Net::new(download::agent()), core::now());
    lock(&first).found_online(found);
}

#[tauri::command(async)]
fn check_updates(core: Shared) -> Vec<Value> {
    core.check_updates()
}

#[tauri::command(async)]
fn launch(core: Shared, id: String) -> Result<(), String> {
    core.launch(&id)
}

#[tauri::command(async)]
fn start_job(core: Shared, target: String, action: Action) -> Result<u64, String> {
    core.start_job(&target, action)
}

#[tauri::command(async)]
fn job_command(core: Shared, id: u64, command: String) -> Result<(), String> {
    match command.as_str() {
        "pause" => core.pause_job(id),
        "resume" => core.resume_job(id),
        "cancel" => core.cancel_job(id),
        _ => Err(say!("e_command")),
    }
}

#[tauri::command(async)]
fn clear_history(core: Shared) {
    core.clear_history()
}

#[tauri::command(async)]
fn save_settings(core: Shared, settings: Settings) -> Result<(), String> {
    core.save_settings(settings)
}

#[tauri::command(async)]
fn set_autostart(on: bool) -> Result<(), String> {
    system::set_autostart(on)
}

#[tauri::command(async)]
fn start_engine(core: Shared) -> Result<(), String> {
    core.start_engine().map(drop)
}

#[tauri::command(async)]
fn open_folder(app: AppHandle, core: Shared, id: String) -> Result<(), String> {
    let dir = core.folder_of(&id)?;
    if !dir.is_dir() {
        return Err(say!("e_folder_yet", path = dir));
    }
    app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn open_url(app: AppHandle, core: Shared, url: String) -> Result<(), String> {
    if !core.is_known_url(&url) {
        return Err(say!("e_url"));
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// Oluştur sayfasının klasörü ve yapılan görseller.
#[tauri::command(async)]
fn create_state(create: State<Arc<Create>>) -> Value {
    create.state()
}

#[tauri::command(async)]
fn create_run(create: State<Arc<Create>>, request: Request) -> Result<u64, String> {
    create.run(request)
}

#[tauri::command(async)]
fn create_cancel(create: State<Arc<Create>>, id: u64) {
    create.cancel(id)
}

#[tauri::command(async)]
fn create_delete(create: State<Arc<Create>>, id: u64) -> Result<(), String> {
    create.delete(id)
}

/// Ekran kartının belleğini hemen bırakır.
#[tauri::command(async)]
fn create_release(create: State<Arc<Create>>) -> Result<(), String> {
    create.release()
}

/// Yapılan bir görselin kendisi.
#[tauri::command(async)]
fn create_image(create: State<Arc<Create>>, id: u64, index: usize) -> Result<tauri::ipc::Response, String> {
    create::read_source(&create.file(id, index)?).map(tauri::ipc::Response::new)
}

/// Yapılan görselin diskteki yolu; başka bir araca kaynak olarak verilir.
#[tauri::command(async)]
fn create_path(create: State<Arc<Create>>, id: u64, index: usize) -> Result<PathBuf, String> {
    create.file(id, index)
}

/// Kullanıcının seçtiği kaynak görsel.
#[tauri::command(async)]
fn create_source(path: PathBuf) -> Result<tauri::ipc::Response, String> {
    create::read_source(&path).map(tauri::ipc::Response::new)
}

/// Sayfada boyutlandırılan ya da dönüştürülen görseli saklar. Gövde görselin kendisidir, bilgiler başlıktadır.
#[tauri::command(async)]
fn create_keep(create: State<Arc<Create>>, request: tauri::ipc::Request) -> Result<u64, String> {
    #[derive(serde::Deserialize)]
    struct Info {
        tool: Tool,
        source: PathBuf,
        width: u32,
        height: u32,
    }
    let info: Option<Info> = request.headers().get("x-info").and_then(|h| h.to_str().ok()).and_then(|h| serde_json::from_str(h).ok());
    match (info, request.body()) {
        (Some(i), tauri::ipc::InvokeBody::Raw(bytes)) => create.keep(i.tool, i.source, i.width, i.height, bytes),
        _ => Err(say!("e_command")),
    }
}

/// Görseli klasöründe seçili gösterir.
#[tauri::command(async)]
fn create_reveal(app: AppHandle, create: State<Arc<Create>>, id: u64, index: usize) -> Result<(), String> {
    app.opener().reveal_item_in_dir(create.file(id, index)?).map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn create_folder(app: AppHandle, create: State<Arc<Create>>) -> Result<(), String> {
    std::fs::create_dir_all(&create.dir).map_err(|e| say!("e_create_save", error = e.to_string()))?;
    app.opener().open_path(create.dir.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

/// Görseli Retouch'ta açar.
#[tauri::command(async)]
fn create_open(core: Shared, create: State<Arc<Create>>, id: u64, index: usize) -> Result<(), String> {
    core.launch_with("retouch", Some(&create.file(id, index)?))
}

#[tauri::command(async)]
fn shelf_fonts(core: Shared) -> Value {
    core.shelf.fonts()
}

/// Büyük dosyalar JSON'a çevrilmeden, ham bayt olarak gider.
#[tauri::command(async)]
fn shelf_font_file(core: Shared, id: String, index: usize) -> Result<Response, String> {
    core.shelf.font_bytes(&id, index).map(Response::new)
}

#[tauri::command(async)]
fn shelf_install_font(core: Shared, id: String) -> Result<Value, String> {
    core.shelf.install_font(&id, &core.shelf_progress(&format!("fonts/{id}")))
}

#[tauri::command(async)]
fn shelf_remove_font(core: Shared, id: String) -> Result<Value, String> {
    core.shelf.remove_font(&id)
}

#[tauri::command(async)]
fn shelf_favourite(core: Shared, key: String, on: bool) -> Result<(), String> {
    core.shelf.favourite(&key, on)
}

#[tauri::command(async)]
fn shelf_cancel(core: Shared, key: String) {
    core.shelf.cancel(&key)
}

#[tauri::command(async)]
fn shelf_assets(core: Shared, kind: String) -> Result<Value, String> {
    core.shelf.assets(&kind)
}

#[tauri::command(async)]
fn shelf_image(core: Shared, kind: String, id: String, large: bool) -> Result<Response, String> {
    core.shelf.image(&kind, &id, large).map(Response::new)
}

#[tauri::command(async)]
fn shelf_options(core: Shared, kind: String, id: String) -> Result<Value, String> {
    core.shelf.options(&kind, &id)
}

#[tauri::command(async)]
fn shelf_download(core: Shared, kind: String, id: String, resolution: String, format: String) -> Result<Value, String> {
    core.shelf.download(&kind, &id, &resolution, &format, &core.shelf_progress(&format!("{kind}/{id}")))
}

#[tauri::command(async)]
fn shelf_remove_asset(core: Shared, kind: String, id: String) -> Result<Value, String> {
    core.shelf.remove_asset(&kind, &id)
}

#[tauri::command(async)]
fn shelf_open(app: AppHandle, core: Shared, key: String) -> Result<(), String> {
    let dir = core.shelf.folder(&key)?;
    if !dir.is_dir() {
        return Err(say!("e_folder_yet", path = dir));
    }
    app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

/// Arayüz ilk çizimini bitirdi: pencere boş görünmeden açılır.
#[tauri::command(async)]
fn ready(app: AppHandle) {
    show_first(&app);
    let ui = app.state::<Ui>();
    let mut pending = lock(&ui.pending);
    ui.ready.store(true, Ordering::SeqCst);
    if let Some((event, payload)) = pending.take() {
        let _ = app.emit(event, payload);
    }
}

/// Pencerenin zemini temayla aynı olsun; yoksa boyutlandırırken kenarda eski renk görünür.
#[tauri::command(async)]
fn paint_window(app: AppHandle, dark: bool) -> Result<(), String> {
    let Some(w) = app.get_webview_window("main") else { return Ok(()) };
    w.set_background_color(Some(background(dark))).map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn quit(app: AppHandle) {
    remember_place(&app);
    app.exit(0)
}

/// İş sürerken önce pencerede sorar.
fn ask_quit(app: &AppHandle) {
    if working(app) {
        tell(app, "quit", Value::Null);
    } else {
        quit(app.clone());
    }
}

/// Yeni sürümle yeniden başlar. Gizliyse gizli kalır.
fn restart(app: &AppHandle) {
    remember_place(app);
    let hidden = app.state::<Ui>().hidden.load(Ordering::SeqCst);
    std::env::set_var(HIDDEN_VAR, if hidden { "1" } else { "0" });
    app.request_restart();
}

/// Süren bir kurulum, indirme ya da görsel var mı?
fn working(app: &AppHandle) -> bool {
    core_of(app).is_some_and(|c| c.has_active_jobs()) || app.try_state::<Arc<Create>>().is_some_and(|c| c.busy())
}

/// İlk ekran bitene kadar yoktur.
fn core_of(app: &AppHandle) -> Option<Arc<Core>> {
    app.try_state::<Arc<Core>>().map(|c| c.inner().clone())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// style.css içindeki --bg ile aynı.
fn background(dark: bool) -> tauri::window::Color {
    if dark {
        tauri::window::Color(0x1c, 0x1c, 0x1e, 0xff)
    } else {
        tauri::window::Color(0xff, 0xff, 0xff, 0xff)
    }
}

fn show_first(app: &AppHandle) {
    if !app.state::<Ui>().shown.swap(true, Ordering::SeqCst) {
        #[cfg(windows)]
        if let Some(hwnd) = app.get_webview_window("main").and_then(|w| w.hwnd().ok()) {
            system::cloak(hwnd.0, false);
        }
        show_main(app);
        // Ana pencere artık üstte; küçük pencere altında kapanır.
        lock(&app.state::<Ui>().starting).take();
    }
}

/// Pencerenin yerini bir sonraki açılış için saklar.
fn remember_place(app: &AppHandle) {
    // Açılıştaki geçici yer kaydedilmesin.
    if !app.state::<Ui>().shown.load(Ordering::SeqCst) {
        return;
    }
    #[cfg(windows)]
    if let Some(place) = app.get_webview_window("main").and_then(|w| w.hwnd().ok()).and_then(|h| system::window_place(h.0)) {
        if let Some(core) = core_of(app) {
            core.save_window(place);
        }
    }
}

/// Pencereyi öne getirir; yoksa oluşturur.
fn show_main(app: &AppHandle) {
    let ui = app.state::<Ui>();
    ui.hidden.store(false, Ordering::SeqCst);
    if let Some(core) = core_of(app) {
        core.set_idle(false);
    }
    if !ui.created.swap(true, Ordering::SeqCst) {
        // Olay işleyicisinde pencere oluşturmak Windows'ta kilitlenir.
        let app = app.clone();
        std::thread::spawn(move || {
            if let Err(e) = create_window(&app) {
                cannot_open(&app, &e);
                app.state::<Ui>().created.store(false, Ordering::SeqCst);
            }
        });
        return;
    }
    // Henüz yükleniyorsa `show_first` gösterecek.
    if !ui.shown.load(Ordering::SeqCst) {
        return;
    }
    if let Some(w) = app.get_webview_window("main") {
        if !w.is_visible().unwrap_or(true) {
            let _ = w.with_webview(|v| web_awake(&v, true));
            keep_on_screen(app, &w);
        }
        let _ = w.show();
        let _ = w.unminimize();
        #[cfg(windows)]
        if let Ok(hwnd) = w.hwnd() {
            system::raise(hwnd.0);
        }
        let _ = w.set_focus();
    }
}

fn hide_main(app: &AppHandle) {
    remember_place(app);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
        app.state::<Ui>().hidden.store(true, Ordering::SeqCst);
        app.state::<Arc<Core>>().set_idle(true);
        let _ = w.with_webview(|v| web_awake(&v, false));
    }
}

fn toggle(app: &AppHandle) {
    #[cfg(windows)]
    let front = app.state::<Ui>().shown.load(Ordering::SeqCst)
        && app.get_webview_window("main").and_then(|w| w.hwnd().ok()).is_some_and(|h| system::in_front(h.0));
    #[cfg(not(windows))]
    let front = app.get_webview_window("main").is_some_and(|w| w.is_focused().unwrap_or(false));
    if front {
        hide_main(app);
    } else {
        show_main(app);
    }
}

/// Pencereyi açıp sayfaya bir olay iletir.
fn tell(app: &AppHandle, event: &'static str, payload: Value) {
    let ui = app.state::<Ui>();
    let mut pending = lock(&ui.pending);
    if ui.ready.load(Ordering::SeqCst) {
        drop(pending);
        show_main(app);
        let _ = app.emit(event, payload);
    } else {
        *pending = Some((event, payload));
        drop(pending);
        show_main(app);
    }
}

/// Gizli sayfayı uyutur: zamanlayıcıları durur, belleğinin çoğunu bırakır. Görünür olunca kendiliğinden uyanır.
#[cfg(windows)]
fn web_awake(view: &tauri::webview::PlatformWebview, awake: bool) {
    use webview2_com::{Microsoft::Web::WebView2::Win32::ICoreWebView2_3, TrySuspendCompletedHandler};
    use windows_core::Interface;
    let controller = view.controller();
    // SAFETY: `with_webview` ana iş parçacığında çalışır; nesneler geçerlidir.
    let result = unsafe {
        controller.SetIsVisible(awake).and_then(|()| {
            if awake {
                return Ok(());
            }
            let page: ICoreWebView2_3 = controller.CoreWebView2()?.cast()?;
            page.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(()))))
        })
    };
    if let Err(e) = result {
        eprintln!("cannot change the page state: {e}");
    }
}

#[cfg(not(windows))]
fn web_awake(_view: &tauri::webview::PlatformWebview, _awake: bool) {}

/// Ekranların çalışma alanları ve pencerenin şimdi bulunduğu ekranın sırası.
#[cfg(windows)]
fn screens(w: &WebviewWindow) -> tauri::Result<(Vec<window::Area>, usize)> {
    Ok(areas(w.available_monitors()?, w.current_monitor()?.or(w.primary_monitor()?)))
}

/// Ekranların çalışma alanları ve `current` ekranının sırası.
#[cfg(windows)]
fn areas(monitors: Vec<tauri::Monitor>, current: Option<tauri::Monitor>) -> (Vec<window::Area>, usize) {
    let area = |m: &tauri::Monitor| {
        let a = m.work_area();
        window::Area { x: a.position.x, y: a.position.y, width: a.size.width as i32, height: a.size.height as i32, scale: m.scale_factor() }
    };
    let areas: Vec<_> = monitors.iter().map(area).collect();
    let current = current.map(|m| area(&m));
    // Yalnız deneme derlemesi: STIPPLA_SCREEN=1024x720 küçük bir ekranın mantıksal çalışma alanı yerine geçer.
    #[cfg(feature = "fake-github")]
    if let (Some(a), Some((width, height))) = (current, std::env::var("STIPPLA_SCREEN").ok().and_then(|s| s.split_once('x').and_then(|(w, h)| Some((w.parse::<f64>().ok()?, h.parse::<f64>().ok()?))))) {
        return (vec![window::Area { width: (width * a.scale) as i32, height: (height * a.scale) as i32, ..a }], 0);
    }
    let main = areas.iter().position(|a| Some(*a) == current).unwrap_or(0);
    (areas, main)
}

/// Pencere olağandan geç gelirse, geleceği yerde küçük bir pencere "Başlatılıyor…" der.
#[cfg(windows)]
fn begin_starting(app: &AppHandle, since: Instant) -> tauri::Result<()> {
    let Settings { theme, window: saved, language, .. } = core_of(app).map(|c| c.settings()).unwrap_or_default();
    let (areas, main) = areas(app.available_monitors()?, app.primary_monitor()?);
    let Some(over) = window::open_at(saved, &areas, main, window::Frame::default()) else { return Ok(()) };
    let middle = (over.x + over.width / 2, over.y + over.height / 2);
    let holds = |a: &&window::Area| (a.x..a.x + a.width).contains(&middle.0) && (a.y..a.y + a.height).contains(&middle.1);
    let scale = areas.iter().find(holds).map_or(1.0, |a| a.scale);
    // Yalnız deneme derlemesi: başka bir ekran ölçeği.
    #[cfg(feature = "fake-github")]
    let scale = std::env::var("STIPPLA_SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(scale);
    let look = starting::Look { dark: is_dark(&theme), over, scale, text: i18n::text(&language, "starting") };
    *lock(&app.state::<Ui>().starting) = Some(starting::Starting::begin(since, look));
    Ok(())
}

/// Sayfayı gösteren WebView2 yok ya da açılmadı: ne yapılacağını söyler.
fn cannot_open(app: &AppHandle, error: &tauri::Error) {
    eprintln!("cannot create the window: {error}");
    let starting = lock(&app.state::<Ui>().starting).take();
    if let Some(starting) = starting {
        starting.end();
    }
    #[cfg(windows)]
    {
        let language = core_of(app).map(|c| c.settings()).unwrap_or_default().language;
        let key = if tauri::webview_version().is_ok() { "view_failed" } else { "view_missing" };
        if system::ask("Stippla Studio", &i18n::text(&language, key)) {
            let _ = app.opener().open_url(WEBVIEW_PAGE, None::<&str>);
        }
    }
}

/// Pencereyi kayıtlı ya da olağan yerine, çalışma alanına sığdırarak koyar. Pencere görünür olur; öne gelmez.
#[cfg(windows)]
fn fit_window(w: &WebviewWindow, saved: Option<core::Place>) -> tauri::Result<()> {
    let (areas, main) = screens(w)?;
    let least = window::smallest(&areas);
    w.set_min_size(Some(tauri::LogicalSize::new(least.0, least.1)))?;
    let (scale, outer, inner) = (w.scale_factor()?, w.outer_position()?, w.inner_position()?);
    let (whole, page) = (w.outer_size()?, w.inner_size()?);
    let (left, top) = (inner.x - outer.x, inner.y - outer.y);
    let (right, bottom) = (whole.width as i32 - page.width as i32 - left, whole.height as i32 - page.height as i32 - top);
    let edge = |n: i32| f64::from(n.max(0)) / scale;
    let frame = window::Frame { left: edge(left), top: edge(top), right: edge(right), bottom: edge(bottom) };
    if let Some(place) = window::open_at(saved, &areas, main, frame) {
        system::place_window(w.hwnd()?.0, place);
        if place.maximized {
            w.maximize()?;
        }
    }
    Ok(())
}

/// Pencere gizliyken ekranı çıkarıldıysa, küçüldüyse ya da ölçeği değiştiyse yeniden sığdırır.
#[cfg(windows)]
fn keep_on_screen(app: &AppHandle, w: &WebviewWindow) {
    let (Some(place), Ok((areas, main)), Ok(hwnd)) = (core_of(app).and_then(|c| c.settings().window), screens(w), w.hwnd()) else { return };
    if window::open_at(Some(place), &areas, main, window::Frame::default()).is_some_and(|p| p != place) {
        system::cloak(hwnd.0, true);
        // Büyütülmüş pencerenin kenar payı ölçülemez.
        let fitted = w.unmaximize().and_then(|()| fit_window(w, Some(place)));
        system::cloak(hwnd.0, false);
        if let Err(e) = fitted {
            eprintln!("cannot place the window: {e}");
        }
    }
}

#[cfg(not(windows))]
fn keep_on_screen(_app: &AppHandle, _w: &WebviewWindow) {}

const TRAY: &str = "main";

fn tray_menu(app: &AppHandle, language: &str, apps: &[(String, String)]) -> tauri::Result<Menu<tauri::Wry>> {
    let item = |id: &str, text: String| MenuItem::with_id(app, id, text, true, None::<&str>);
    let menu = Menu::new(app)?;
    menu.append(&item("show", i18n::text(language, "tray_open"))?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    for (id, name) in apps {
        // Menüde "&" kısayol harfi demektir.
        menu.append(&item(&format!("run:{id}"), name.replace('&', "&&"))?)?;
    }
    if !apps.is_empty() {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
    }
    menu.append(&item("check", i18n::text(language, "check"))?)?;
    menu.append(&item("quit", i18n::text(language, "tray_quit"))?)?;
    Ok(menu)
}

fn tooltip(language: &str, updates: usize) -> String {
    match updates {
        0 => "Stippla Studio".into(),
        n => format!("Stippla Studio \u{b7} {}", i18n::counted(language, "tray_updates", n)),
    }
}

/// Simge dosyasında istenen boyuta uyan resim (PNG): aynısı, yoksa bir büyüğü, o da yoksa en büyüğü.
fn icon_frame(ico: &'static [u8], size: u32) -> Option<&'static [u8]> {
    let number = |at: usize, len: usize| Some(ico.get(at..at + len)?.iter().rev().fold(0usize, |n, b| n << 8 | *b as usize));
    let mut frames = Vec::new();
    for i in 0..number(4, 2)? {
        let entry = 6 + 16 * i;
        // 0, 256 piksel demektir.
        let width = match number(entry, 1)? {
            0 => 256,
            w => w as u32,
        };
        let (len, start) = (number(entry + 8, 4)?, number(entry + 12, 4)?);
        frames.push((width, ico.get(start..start + len)?));
    }
    frames.sort_by_key(|f| f.0);
    frames.iter().find(|f| f.0 >= size).or(frames.last()).map(|f| f.1)
}

/// Bildirim alanında mavi zemin olmadan yalnızca nokta bulutu görünür.
fn tray_image(light: bool, size: u32) -> Option<tauri::image::Image<'static>> {
    let ico: &[u8] = if light { include_bytes!("../icons/tray-dark.ico") } else { include_bytes!("../icons/tray-white.ico") };
    tauri::image::Image::from_bytes(icon_frame(ico, size)?).ok()
}

/// Menüyü, ipucunu ve görüntüyü, değiştilerse tazeler. Menü açıkken gereksiz yere değiştirilmesin diye ikisi ayrı izlenir.
fn refresh_tray(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let (Some(core), Some(tray)) = (app.try_state::<Arc<Core>>(), app.tray_by_id(TRAY)) else { return };
        let ui = app.state::<Ui>();
        let mut last = lock(&ui.tray);
        let (apps, updates) = core.tray_info();
        let language = core.settings().language;
        let menu = format!("{language}{apps:?}");
        if last.0 != menu && tray_menu(&app, &language, &apps).and_then(|m| tray.set_menu(Some(m))).is_ok() {
            last.0 = menu;
        }
        let tip = tooltip(&language, updates);
        if last.1 != tip && tray.set_tooltip(Some(&tip)).is_ok() {
            last.1 = tip;
        }
        let look = (system::taskbar_is_light(), system::tray_icon_size());
        if last.2 != Some(look) && tray_image(look.0, look.1).is_some_and(|i| tray.set_icon(Some(i)).is_ok()) {
            last.2 = Some(look);
        }
    });
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = tray_menu(app, &app.state::<Arc<Core>>().settings().language, &[])?;
    let mut tray = TrayIconBuilder::with_id(TRAY).tooltip("Stippla Studio").menu(&menu).show_menu_on_left_click(false);
    if let Some(icon) = tray_image(system::taskbar_is_light(), system::tray_icon_size()) {
        tray = tray.icon(icon);
    }
    tray.on_menu_event(|app, event| match event.id().as_ref() {
        "show" => show_main(app),
        "check" => tell(app, "check", Value::Null),
        "quit" => ask_quit(app),
        id => {
            if let Some(Err(e)) = id.strip_prefix("run:").map(|target| app.state::<Arc<Core>>().launch(target)) {
                tell(app, "notice", e.into());
            }
        }
    })
    .on_tray_icon_event(|tray, event| {
        let app = tray.app_handle();
        let clicks = &app.state::<Ui>().clicks;
        match event {
            TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => clicks.double(),
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } if clicks.single() => toggle(app),
            // Gizliyken düzenli denetim yok; fare simgeye gelince bilgi tazelenir.
            TrayIconEvent::Enter { .. } => refresh_tray(app),
            _ => {}
        }
    })
    .build(app)?;
    refresh_tray(app);
    let app = app.clone();
    std::thread::spawn(move || {
        while system::wait_for_theme_change() {
            refresh_tray(&app);
        }
    });
    Ok(())
}

/// Kök klasör belli olmadan önceki WebView2 önbelleği.
fn first_webview(app: &AppHandle) -> tauri::Result<PathBuf> {
    Ok(app.path().app_local_data_dir()?.join("webview"))
}

/// Pencereyi görünmeden hazırlar; sayfa ilk çizimini bitirince `ready` ile görünür olur.
fn is_dark(theme: &str) -> bool {
    theme == "dark" || (theme == "system" && system::prefers_dark())
}

fn create_window(app: &AppHandle) -> tauri::Result<()> {
    // Yalnız deneme derlemesi: yavaş açılışı taklit eder.
    #[cfg(feature = "fake-github")]
    if let Some(ms) = std::env::var("STIPPLA_SLOW").ok().and_then(|s| s.parse().ok()) {
        std::thread::sleep(Duration::from_millis(ms));
    }
    // Tauri'nin kendi iletisi yalnız İngilizce; WebView2 yoksa ondan önce anlaşılır.
    #[cfg(windows)]
    tauri::webview_version().map_err(std::io::Error::other)?;
    let core = core_of(app);
    let Settings { theme, window: place, .. } = core.as_ref().map(|c| c.settings()).unwrap_or_default();
    // WebView2 önbelleği de Stippla Studio klasöründe kalsın. Bu klasörü 0.1.0'ın `data/webview`
    // klasöründen ayrı tut: aynı klasör farklı seçeneklerle aynı anda açılamaz.
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title("Stippla Studio")
        .inner_size(window::NORMAL.0, window::NORMAL.1)
        .additional_browser_args(BROWSER_ARGS)
        .decorations(false)
        .visible(false)
        .background_color(background(is_dark(&theme)))
        .data_directory(core.map_or(first_webview(app)?, |c| c.root.join("Launcher").join("cache").join("webview")))
        .center()
        .build()?;
    #[cfg(windows)]
    {
        system::set_icons(window.hwnd()?.0);
        system::cloak(window.hwnd()?.0, true);
        // Görünmezken yerleşir: açılışta ölçü değişmez, boş çerçeve görünmez.
        if let Err(e) = fit_window(&window, place) {
            eprintln!("cannot place the window: {e}");
        }
        window.show()?;
    }
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(SHOW_ANYWAY);
        show_first(&handle);
    });
    Ok(())
}

/// Günde bir kez güncelleme arar, pencere gizliyken de. Sessizdir: internet yoksa uyarı göstermez.
fn watch_updates(core: Arc<Core>) {
    std::thread::sleep(Duration::from_secs(2));
    loop {
        core.check_if_due();
        std::thread::sleep(LOOK_EVERY);
    }
}

pub fn run() {
    let since = Instant::now();
    let hidden = std::env::var(HIDDEN_VAR).ok();
    // Buradan açılan uygulamalara geçmesin.
    std::env::remove_var(HIDDEN_VAR);
    let start = mode(&std::env::args().collect::<Vec<_>>(), hidden.as_deref());
    tauri::Builder::default()
        // Çalışan bir kopya varken açılan ikincisi yalnızca seçeneklerini iletir ve kapanır.
        .plugin(tauri_plugin_single_instance::init(|app, args, _| match mode(&args, None) {
            Mode::Window => show_main(app),
            Mode::Toggle => toggle(app),
            Mode::Hidden => {}
            Mode::Quit => {
                if !working(app) {
                    quit(app.clone());
                }
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            snapshot, choose_root, choose_packages, finish_setup, page_shown, check_updates, launch, start_job, job_command, clear_history, save_settings, set_autostart, start_engine, open_folder, open_url, ready, paint_window, quit,
            create_state, create_run, create_cancel, create_delete, create_release, create_image, create_path, create_source, create_keep, create_reveal, create_folder, create_open,
            shelf_fonts, shelf_font_file, shelf_install_font, shelf_remove_font, shelf_favourite, shelf_cancel, shelf_assets, shelf_image, shelf_options, shelf_download, shelf_remove_asset, shelf_open
        ])
        .setup(move |app| {
            if start == Mode::Quit {
                // Kapatılacak kopya yok.
                std::process::exit(0);
            }
            let handle = app.handle();
            app.manage(Ui::default());
            let root = setup::find_root().map(|f| f.0);
            app.manage(Mutex::new(First::new(root.clone())));
            if let Some(root) = root.filter(|r| !setup::is_new(r)) {
                let core = start_core(handle, root)?;
                if start == Mode::Hidden {
                    app.state::<Ui>().hidden.store(true, Ordering::SeqCst);
                    core.set_idle(true);
                    return Ok(());
                }
                // İlk ekranın önbelleği artık kullanılmıyor.
                let _ = first_webview(handle).map(std::fs::remove_dir_all);
            }
            app.state::<Ui>().created.store(true, Ordering::SeqCst);
            #[cfg(windows)]
            if let Err(e) = begin_starting(handle, since) {
                eprintln!("cannot place the start window: {e}");
            }
            if let Err(e) = create_window(handle) {
                cannot_open(handle, &e);
                std::process::exit(1);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            let app = window.app_handle();
            if matches!(event, WindowEvent::CloseRequested { .. } | WindowEvent::Focused(false)) {
                remember_place(app);
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                // İlk ekrandan vazgeçildi: arka planda kalacak bir şey yok.
                let Some(core) = core_of(app) else { return };
                // İndirme sürerken pencereyi kapatmak indirmeyi kesmesin.
                if core.settings().keep_running || working(app) {
                    api.prevent_close();
                    hide_main(app);
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("Stippla Studio could not start");
}

/// Kök klasör belli: durumu, bildirim alanı simgesini ve güncelleme denetimini başlatır.
fn start_core(app: &AppHandle, root: PathBuf) -> Result<Arc<Core>, String> {
    let handle = app.clone();
    let core = Core::new(
        root,
        Box::new(move |event, payload| {
            if event == "changed" {
                refresh_tray(&handle);
            }
            if event == "job" && payload["target"] == core::SELF_ID && payload["status"] == "done" {
                let handle = handle.clone();
                std::thread::spawn(move || {
                    // İşin sonucu diske yazılsın.
                    std::thread::sleep(Duration::from_millis(300));
                    if core_of(&handle).is_some_and(|c| c.handed_over()) {
                        quit(handle);
                    } else {
                        restart(&handle);
                    }
                });
            }
            // Uyuyan sayfaya olay gönderilmez; görünür olunca her şeyi yeniden okur.
            if !handle.state::<Ui>().hidden.load(Ordering::SeqCst) {
                let _ = handle.emit(event, payload);
            }
        }),
    )?;
    if let Some(dir) = setup::saved_packages() {
        core.use_packages(dir);
    }
    app.manage(core.clone());
    let (engine, handle) = (Arc::downgrade(&core), app.clone());
    app.manage(Create::new(
        &core.root,
        &core.root.join("Launcher").join("data"),
        core::COMFY_URL,
        Box::new(move || engine.upgrade().map_or(Ok(None), |c| c.start_engine())),
        Box::new(move |item| {
            // Uyuyan sayfa görünür olunca listeyi yeniden okur.
            if !handle.state::<Ui>().hidden.load(Ordering::SeqCst) {
                let _ = handle.emit("create", item);
            }
        }),
    ));
    // Simge ana iş parçacığında oluşmalı.
    let handle = app.clone();
    app.run_on_main_thread(move || {
        if let Err(e) = build_tray(&handle) {
            eprintln!("cannot create the tray icon: {e}");
        }
    })
    .map_err(|e| e.to_string())?;
    let watched = core.clone();
    std::thread::spawn(move || watch_updates(watched));
    Ok(core)
}

#[cfg(test)]
pub(crate) fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("stippla-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_modes() {
        let of = |args: &[&str], hidden| mode(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>(), hidden);
        assert_eq!(of(&["x.exe"], None), Mode::Window);
        assert_eq!(of(&["x.exe", "--hidden"], None), Mode::Hidden);
        assert_eq!(of(&["x.exe", "--toggle"], None), Mode::Toggle);
        assert_eq!(of(&["x.exe", "--hidden", "--quit"], None), Mode::Quit);
        assert_eq!(of(&["--quit"], None), Mode::Window);
        // Kendini güncelledikten sonra ilk açılıştaki seçenek değil, son durum geçerlidir.
        assert_eq!(of(&["x.exe", "--hidden"], Some("0")), Mode::Window);
        assert_eq!(of(&["x.exe"], Some("1")), Mode::Hidden);
    }

    #[test]
    fn double_click_counts_once() {
        let clicks = Clicks::default();
        assert!(clicks.single());
        clicks.double();
        assert!(!clicks.single());
        assert!(clicks.single());
    }

    #[test]
    fn tray_icon_uses_the_frame_of_the_right_size() {
        for (light, colour) in [(false, 255u8), (true, 0x1d)] {
            for (size, frame) in [(16, 16), (20, 20), (24, 24), (28, 28), (32, 32), (36, 40), (99, 64)] {
                let image = tray_image(light, size).unwrap();
                assert_eq!((image.width(), image.height()), (frame, frame));
                // Zemin saydam, noktalar tek renk (küçültme koyu tonu biraz oynatır).
                assert_eq!(image.rgba()[3], 0);
                assert!(image.rgba().chunks(4).filter(|p| p[3] == 255).all(|p| p[0].abs_diff(colour) < 32));
                assert!(image.rgba().chunks(4).any(|p| p[3] > 200));
            }
        }
    }

    #[test]
    fn tooltip_says_how_many_updates() {
        assert_eq!(tooltip("en", 0), "Stippla Studio");
        assert_eq!(tooltip("en", 2), "Stippla Studio \u{b7} 2 updates available");
        assert_eq!(tooltip("de", 1), "Stippla Studio \u{b7} 1 Update verf\u{fc}gbar");
    }
}
