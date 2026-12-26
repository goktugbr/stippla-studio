//! Açılış yavaşsa görünen küçük pencere. WebView2 yüklenmeden çizilebilsin diye yalnız Windows'un kendi işlevlerini kullanır
//! ve ayrı bir iş parçacığında yaşar: ana iş parçacığı o sırada tarayıcıyı bekler.

use crate::core::Place;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Ana pencere bu sürede görünürse küçük pencere hiç açılmaz.
const DELAY: Duration = Duration::from_millis(700);
/// Açıldıysa en az bu kadar kalır; göz kırpar gibi görünüp kaybolmasın.
const STAY: Duration = Duration::from_millis(500);
/// Mantıksal piksel.
const SIZE: (f64, f64) = (300.0, 184.0);
const LOGO: f64 = 56.0;

#[derive(Debug, Clone)]
pub struct Look {
    pub dark: bool,
    /// Ana pencerenin açılacağı yer; küçük pencere onun ortasında durur.
    pub over: Place,
    pub scale: f64,
    pub text: String,
}

#[derive(Debug, PartialEq)]
enum Step {
    Wait,
    Show,
    End,
}

/// `now` açılıştan, `shown` küçük pencerenin göründüğü andan bu yana sayılır.
fn step(now: Duration, shown: Option<Duration>, ready: bool) -> Step {
    match shown {
        None if ready => Step::End,
        None if now >= DELAY => Step::Show,
        Some(at) if ready && now >= at + STAY => Step::End,
        _ => Step::Wait,
    }
}

/// (x, y, genişlik, yükseklik), piksel.
fn bounds(over: Place, scale: f64) -> (i32, i32, i32, i32) {
    let (width, height) = ((SIZE.0 * scale).round() as i32, (SIZE.1 * scale).round() as i32);
    (over.x + (over.width - width) / 2, over.y + (over.height - height) / 2, width, height)
}

/// Bırakılınca pencere kapanır.
pub struct Starting {
    open: Sender<()>,
    thread: JoinHandle<()>,
}

impl Starting {
    pub fn begin(since: Instant, look: Look) -> Self {
        let (open, wait) = channel();
        Self { open, thread: std::thread::spawn(move || live(since, &look, &wait)) }
    }

    /// Kapanmasını bekler.
    pub fn end(self) {
        drop(self.open);
        let _ = self.thread.join();
    }
}

fn live(since: Instant, look: &Look, wait: &Receiver<()>) {
    if wait.recv_timeout(DELAY.saturating_sub(since.elapsed())) != Err(RecvTimeoutError::Timeout) {
        return;
    }
    let mut shown = None;
    let mut window = None;
    loop {
        let ready = wait.try_recv() == Err(TryRecvError::Disconnected);
        match step(since.elapsed(), shown, ready) {
            Step::End => return,
            Step::Show => {
                window = native::Window::open(look);
                if window.is_none() {
                    return;
                }
                shown = Some(since.elapsed());
            }
            Step::Wait => {
                if let Some(w) = &window {
                    w.pump();
                }
            }
        }
    }
}

/// Logoyu istenen boyuta küçültüp zemin renginin üstüne koyar: satır satır, yukarıdan aşağı BGRX.
fn logo(size: u32, ground: [u8; 3]) -> Option<Vec<u8>> {
    let image = tauri::image::Image::from_bytes(crate::icon_frame(include_bytes!("../icons/icon.ico"), size)?).ok()?;
    let (width, height, from) = (image.width() as usize, image.height() as usize, image.rgba());
    let size = size as usize;
    let mut out = Vec::with_capacity(size * size * 4);
    // Hedef noktanın kapladığı alandaki kaynak noktaların, örttükleri kadar sayılan ortalaması.
    let spans = |i: usize, full: usize| {
        let (a, b) = (i as f64 * full as f64 / size as f64, (i + 1) as f64 * full as f64 / size as f64);
        (a as usize..(b.ceil() as usize).min(full)).map(move |n| (n, (b.min(n as f64 + 1.0) - a.max(n as f64)).max(0.0)))
    };
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut alpha, mut all) = ([0.0; 3], 0.0, 0.0);
            for (sy, wy) in spans(y, height) {
                for (sx, wx) in spans(x, width) {
                    let p = &from[(sy * width + sx) * 4..][..4];
                    let (w, a) = (wx * wy, f64::from(p[3]) / 255.0);
                    (0..3).for_each(|c| sum[c] += f64::from(p[c]) * a * w);
                    alpha += a * w;
                    all += w;
                }
            }
            for c in [2, 1, 0] {
                out.push(((sum[c] + f64::from(ground[c]) * (all - alpha)) / all).round() as u8);
            }
            out.push(0);
        }
    }
    Some(out)
}

#[cfg(windows)]
mod native {
    use super::{bounds, logo, Look, LOGO};
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    type Handle = *mut c_void;

    #[repr(C)]
    struct Class {
        size: u32,
        style: u32,
        procedure: unsafe extern "system" fn(Handle, u32, usize, isize) -> isize,
        extra: [i32; 2],
        module: Handle,
        icon: Handle,
        cursor: Handle,
        brush: Handle,
        menu: *const u16,
        name: *const u16,
        small: Handle,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Message {
        window: usize,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        point: [i32; 2],
        private: u32,
    }

    #[repr(C)]
    struct Paint {
        dc: Handle,
        erase: i32,
        rect: [i32; 4],
        rest: [i32; 2],
        reserved: [u8; 32],
    }

    #[repr(C)]
    struct Bitmap {
        size: u32,
        width: i32,
        height: i32,
        planes: u16,
        bits: u16,
        rest: [u32; 7],
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(class: *const Class) -> u16;
        fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: Handle, menu: Handle, module: Handle, data: *const c_void) -> Handle;
        fn DefWindowProcW(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
        fn DestroyWindow(window: Handle) -> i32;
        fn ShowWindow(window: Handle, how: i32) -> i32;
        fn UpdateWindow(window: Handle) -> i32;
        fn PeekMessageW(message: *mut Message, window: Handle, first: u32, last: u32, how: u32) -> i32;
        fn DispatchMessageW(message: *const Message) -> isize;
        fn MsgWaitForMultipleObjects(count: u32, handles: *const Handle, all: i32, wait: u32, what: u32) -> u32;
        fn SetWindowLongPtrW(window: Handle, index: i32, value: isize) -> isize;
        fn GetWindowLongPtrW(window: Handle, index: i32) -> isize;
        fn BeginPaint(window: Handle, paint: *mut Paint) -> Handle;
        fn EndPaint(window: Handle, paint: *const Paint) -> i32;
        fn FillRect(dc: Handle, rect: *const [i32; 4], brush: Handle) -> i32;
        fn DrawTextW(dc: Handle, text: *const u16, length: i32, rect: *mut [i32; 4], format: u32) -> i32;
        fn LoadCursorW(module: Handle, name: usize) -> Handle;
    }
    #[link(name = "gdi32")]
    extern "system" {
        fn CreateSolidBrush(colour: u32) -> Handle;
        fn CreateFontW(height: i32, width: i32, a: i32, b: i32, weight: i32, italic: u32, under: u32, strike: u32, set: u32, out: u32, clip: u32, quality: u32, family: u32, face: *const u16) -> Handle;
        fn SelectObject(dc: Handle, object: Handle) -> Handle;
        fn DeleteObject(object: Handle) -> i32;
        fn SetTextColor(dc: Handle, colour: u32) -> u32;
        fn SetBkMode(dc: Handle, mode: i32) -> i32;
        fn SetDIBitsToDevice(dc: Handle, x: i32, y: i32, w: u32, h: u32, from_x: i32, from_y: i32, start: u32, lines: u32, bits: *const u8, info: *const Bitmap, usage: u32) -> i32;
    }
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(window: Handle, attribute: u32, value: *const i32, size: u32) -> i32;
        fn DwmFlush() -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> Handle;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// 0x00BBGGRR
    fn colour([r, g, b]: [u8; 3]) -> u32 {
        u32::from_le_bytes([r, g, b, 0])
    }

    struct Picture {
        scale: f64,
        width: i32,
        height: i32,
        ground: [u8; 3],
        ink: [u8; 3],
        soft: [u8; 3],
        logo: Option<(i32, Vec<u8>)>,
        text: Vec<u16>,
    }

    impl Picture {
        /// # Safety
        /// `dc` geçerli bir çizim yüzeyi olmalı.
        unsafe fn draw(&self, dc: Handle) {
            let px = |n: f64| (n * self.scale).round() as i32;
            let brush = CreateSolidBrush(colour(self.ground));
            FillRect(dc, &[0, 0, self.width, self.height], brush);
            DeleteObject(brush);
            if let Some((size, bits)) = &self.logo {
                // Eksi yükseklik: satırlar yukarıdan aşağı.
                let info = Bitmap { size: 40, width: *size, height: -size, planes: 1, bits: 32, rest: [0; 7] };
                SetDIBitsToDevice(dc, (self.width - size) / 2, px(26.0), *size as u32, *size as u32, 0, 0, 0, *size as u32, bits.as_ptr(), &info, 0);
            }
            SetBkMode(dc, 1); // TRANSPARENT
            let face = wide("Segoe UI");
            let name = wide("Stippla Studio");
            for (text, top, size, weight, ink) in [(&name, 94.0, 20.0, 600, self.ink), (&self.text, 128.0, 14.0, 400, self.soft)] {
                let font = CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
                let old = SelectObject(dc, font);
                SetTextColor(dc, colour(ink));
                const CENTRE: u32 = 0x1 | 0x20 | 0x800; // CENTER | SINGLELINE | NOPREFIX
                DrawTextW(dc, text.as_ptr(), -1, &mut [0, px(top), self.width, px(top + 30.0)], CENTRE);
                SelectObject(dc, old);
                DeleteObject(font);
            }
        }
    }

    unsafe extern "system" fn procedure(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize {
        match message {
            0xf => {
                let mut paint = Paint { dc: null_mut(), erase: 0, rect: [0; 4], rest: [0; 2], reserved: [0; 32] };
                let dc = BeginPaint(window, &mut paint);
                if let Some(picture) = (GetWindowLongPtrW(window, -21) as *const Picture).as_ref() {
                    picture.draw(dc);
                }
                EndPaint(window, &paint);
                0
            }
            0x14 => 1, // WM_ERASEBKGND: zemin çizimle gelir
            0x21 => 3, // WM_MOUSEACTIVATE -> MA_NOACTIVATE
            0x10 => 0, // WM_CLOSE: ömrü ana pencereye bağlı
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }

    pub struct Window {
        handle: Handle,
        picture: *mut Picture,
    }

    impl Window {
        pub fn open(look: &Look) -> Option<Self> {
            let (x, y, width, height) = bounds(look.over, look.scale);
            let (ground, ink, soft, edge) = if look.dark {
                ([0x1c, 0x1c, 0x1e], [0xf5, 0xf5, 0xf7], [0xa1, 0xa1, 0xa6], [0x3a, 0x3a, 0x3c])
            } else {
                ([0xff; 3], [0x1d, 0x1d, 0x1f], [0x6e, 0x6e, 0x73], [0xd2, 0xd2, 0xd7])
            };
            let size = (LOGO * look.scale).round() as i32;
            let picture = Picture { scale: look.scale, width, height, ground, ink, soft, logo: logo(size as u32, ground).map(|l| (size, l)), text: wide(&look.text) };
            let (class, title) = (wide("StipplaStarting"), wide("Stippla Studio"));
            const POPUP: u32 = 0x8000_0000;
            const QUIET: u32 = 0x80 | 0x0800_0000; // TOOLWINDOW (görev çubuğunda yok) | NOACTIVATE
            // SAFETY: yapılar ve metinler çağrılar boyunca yaşar; `picture` pencere yok edilene kadar serbest bırakılmaz.
            unsafe {
                let module = GetModuleHandleW(null());
                RegisterClassExW(&Class {
                    size: size_of::<Class>() as u32,
                    style: 0,
                    procedure,
                    extra: [0; 2],
                    module,
                    icon: null_mut(),
                    cursor: LoadCursorW(null_mut(), 32650), // IDC_APPSTARTING
                    brush: null_mut(),
                    menu: null(),
                    name: class.as_ptr(),
                    small: null_mut(),
                });
                let handle = CreateWindowExW(QUIET, class.as_ptr(), title.as_ptr(), POPUP, x, y, width, height, null_mut(), null_mut(), module, null());
                if handle.is_null() {
                    return None;
                }
                let window = Self { handle, picture: Box::into_raw(Box::new(picture)) };
                SetWindowLongPtrW(handle, -21, window.picture as isize);
                // Yuvarlak köşe ve ince kenar; eski Windows bunları yok sayar.
                for (attribute, value) in [(20, i32::from(look.dark)), (33, 2), (34, colour(edge) as i32)] {
                    DwmSetWindowAttribute(handle, attribute, &value, 4);
                }
                // İçi çizilmeden görünmesin: karanlıkta beyaz parlamaz.
                crate::system::cloak(handle, true);
                ShowWindow(handle, 4); // SW_SHOWNOACTIVATE
                UpdateWindow(handle);
                DwmFlush();
                crate::system::cloak(handle, false);
                crate::system::raise(handle);
                Some(window)
            }
        }

        /// Bekleyen iletileri işler; yoksa kısa süre bekler.
        pub fn pump(&self) {
            // SAFETY: pencere bu iş parçacığında oluşturuldu.
            unsafe {
                MsgWaitForMultipleObjects(0, null(), 0, 30, 0x4ff);
                let mut message = Message::default();
                while PeekMessageW(&mut message, null_mut(), 0, 0, 1) != 0 {
                    DispatchMessageW(&message);
                }
            }
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            // SAFETY: pencere bu iş parçacığında oluşturuldu ve resmi bundan sonra kullanmaz.
            unsafe {
                DestroyWindow(self.handle);
                drop(Box::from_raw(self.picture));
            }
        }
    }
}

#[cfg(not(windows))]
mod native {
    pub struct Window;
    impl Window {
        pub fn open(_: &super::Look) -> Option<Self> {
            None
        }
        pub fn pump(&self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ana pencere `ready` anında görünürse küçük pencerenin açılıp kapandığı anlar (ms).
    fn life(ready: u64) -> Option<(u64, u64)> {
        let mut shown = None;
        for now in 0..60_000 {
            match step(Duration::from_millis(now), shown.map(Duration::from_millis), now >= ready) {
                Step::Show => shown = Some(now),
                Step::End => return shown.map(|at| (at, now)),
                Step::Wait => {}
            }
        }
        panic!("never closed");
    }

    #[test]
    fn a_quick_start_shows_nothing() {
        for ready in [0, 400, 699, 700] {
            assert_eq!(life(ready), None, "{ready}");
        }
    }

    #[test]
    fn a_slow_start_shows_it_until_the_window_is_there() {
        assert_eq!(life(3400), Some((700, 3400)));
        // Yeni açılmışken hemen kapanmaz.
        assert_eq!(life(701), Some((700, 1200)));
        assert_eq!(life(1199), Some((700, 1200)));
        assert_eq!(life(1201), Some((700, 1201)));
    }

    #[test]
    fn it_ends_without_a_window_when_the_start_is_quick() {
        let over = Place { x: 0, y: 0, width: 1000, height: 800, maximized: false };
        let since = Instant::now();
        Starting::begin(since, Look { dark: true, over, scale: 1.0, text: String::new() }).end();
        assert!(since.elapsed() < DELAY);
    }

    #[test]
    fn it_sits_in_the_middle_of_the_main_window() {
        let over = Place { x: 1920 + 395, y: 194, width: 1770, height: 1140, maximized: false };
        assert_eq!(bounds(over, 1.5), (1920 + 395 + 660, 194 + 432, 450, 276));
        assert_eq!(bounds(Place { x: -1080, y: 0, width: 1080, height: 720, maximized: false }, 1.0), (-1080 + 390, 268, 300, 184));
    }

    #[test]
    fn the_logo_is_drawn_at_every_scale() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let size = (LOGO * scale).round() as u32;
            for ground in [[0x1c, 0x1c, 0x1e], [0xff; 3]] {
                let bits = logo(size, ground).unwrap();
                assert_eq!(bits.len(), (size * size * 4) as usize);
                // Köşe saydam: zemin görünür. Ortası logodur.
                assert_eq!(bits[..3], [ground[2], ground[1], ground[0]]);
                let middle = ((size / 2 * size + size / 2) * 4) as usize;
                assert_ne!(bits[middle..middle + 3], [ground[2], ground[1], ground[0]]);
            }
        }
    }
}
