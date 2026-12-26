//! Devam ettirilebilen, SHA-256 doğrulamalı indirme.

use crate::i18n::say;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

#[derive(Debug, PartialEq)]
pub enum Stop {
    Paused,
    Cancelled,
    Failed(String),
}

impl<E: std::error::Error> From<E> for Stop {
    fn from(e: E) -> Self {
        Stop::Failed(e.to_string())
    }
}

/// İşi dışarıdan durdurmak için bayrak.
#[derive(Default)]
pub struct Control(AtomicU8);

impl Control {
    pub fn pause(&self) {
        self.0.store(1, Ordering::Relaxed);
    }
    pub fn cancel(&self) {
        self.0.store(2, Ordering::Relaxed);
    }
    pub fn check(&self) -> Result<(), Stop> {
        match self.0.load(Ordering::Relaxed) {
            0 => Ok(()),
            1 => Err(Stop::Paused),
            _ => Err(Stop::Cancelled),
        }
    }
}

/// Bu süre boyunca hiç veri gelmezse bağlantı kesilir; indirme kaldığı yerden sürer. Dosyanın toplam süresi sınırsızdır.
const SILENCE: Duration = Duration::from_secs(30);

pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        // Yönlendirmeler de dâhil, http adresi hiç açılmaz.
        .https_only(true)
        .user_agent(format!("StipplaStudio/{}", crate::VERSION))
        .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_per_read(Some(SILENCE))
        .build()
        .into()
}

pub fn part_path(dest: &Path) -> PathBuf {
    let mut p = dest.as_os_str().to_owned();
    p.push(".part");
    p.into()
}

fn hash_existing<H: Digest>(path: &Path, control: &Control) -> Result<H, Stop> {
    let mut hash = H::new();
    let mut file = File::open(path)?;
    let mut buf = vec![0; 1 << 20];
    loop {
        control.check()?;
        match file.read(&mut buf)? {
            0 => return Ok(hash),
            n => hash.update(&buf[..n]),
        }
    }
}

const MAX_FAILURES: u32 = 5;

/// Bağlantı açılamadı.
pub enum Fault {
    /// Yeniden denenebilir.
    Again(String),
    /// Denemenin anlamı yok: dosya kaldırılmış ya da adres kabul edilmiyor.
    Final(String),
}

/// `url` adresini `dest` dosyasına indirir. Yarım kalan `.part` dosyasından sürdürür ve
/// dosyayı ancak boyutu ile özeti doğruysa son adına taşır.
pub fn fetch(
    agent: &ureq::Agent,
    url: &str,
    dest: &Path,
    size: u64,
    sha256: &str,
    control: &Control,
    progress: impl FnMut(u64),
) -> Result<(), Stop> {
    let open = |from: u64| agent.get(url).header("Range", format!("bytes={from}-")).call().map_err(|e| Fault::Again(e.to_string()));
    fetch_with::<Sha256>(&open, dest, size, sha256, control, progress)
}

/// `open(n)` dosyayı n. bayttan başlayarak getirir. `H`: `sum` özetinin türü.
pub fn fetch_with<H: Digest>(
    open: &dyn Fn(u64) -> Result<ureq::http::Response<ureq::Body>, Fault>,
    dest: &Path,
    size: u64,
    sum: &str,
    control: &Control,
    mut progress: impl FnMut(u64),
) -> Result<(), Stop> {
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir)?;
    }
    let part = part_path(dest);
    let mut have = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if have > size {
        fs::remove_file(&part)?;
        have = 0;
    }
    progress(have);
    let mut hash = if have > 0 { hash_existing(&part, control)? } else { H::new() };
    let mut failures = 0;
    // Sunucu hep baştan başlatıyorsa aynı baytları yeniden almak ilerleme sayılmaz.
    let mut best = have;

    while have < size {
        control.check()?;
        let mut last_try = false;
        let result = (|| -> Result<(), Stop> {
            let response = open(have).map_err(|f| match f {
                Fault::Again(e) => Stop::Failed(e),
                Fault::Final(e) => {
                    last_try = true;
                    Stop::Failed(e)
                }
            })?;
            if response.status() != 206 && have > 0 {
                // Sunucu kaldığı yerden sürdürmüyor: baştan al.
                have = 0;
                hash = H::new();
            }
            let mut file = OpenOptions::new().create(true).write(true).truncate(false).open(&part)?;
            file.set_len(have)?;
            std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(have))?;
            let mut body = response.into_body().into_reader();
            let mut buf = vec![0; 256 * 1024];
            loop {
                control.check()?;
                let n = body.read(&mut buf)?;
                if n == 0 {
                    return Ok(());
                }
                if have + n as u64 > size {
                    return Err(Stop::Failed(say!("e_too_big")));
                }
                file.write_all(&buf[..n])?;
                hash.update(&buf[..n]);
                have += n as u64;
                progress(have);
            }
        })();
        match result {
            Err(s @ (Stop::Paused | Stop::Cancelled)) => return Err(s),
            Err(s) if last_try => return Err(s),
            _ if have > best => (failures, best) = (0, have),
            other => {
                failures += 1;
                if failures >= MAX_FAILURES {
                    let why = match other {
                        Err(Stop::Failed(e)) => e,
                        _ => say!("e_no_data"),
                    };
                    return Err(Stop::Failed(say!("e_download", error = why)));
                }
                for _ in 0..failures * 10 {
                    control.check()?;
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }

    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != sum.to_lowercase() {
        fs::remove_file(&part)?;
        return Err(Stop::Failed(say!("e_hash")));
    }
    fs::rename(&part, dest)?;
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// Her bağlantıda en çok `chunk` bayt gönderip kapatan küçük bir Range sunucusu.
    pub fn serve(data: Vec<u8>, chunk: usize, ranges: bool) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut from = 0;
                for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                    let line = line.unwrap().to_lowercase();
                    if let Some(r) = line.strip_prefix("range: bytes=") {
                        from = r.trim_end_matches('-').parse().unwrap();
                    }
                    if line.is_empty() {
                        break;
                    }
                }
                let (status, from) = if ranges { ("206 Partial Content", from) } else { ("200 OK", 0) };
                let rest = &data[from..];
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", rest.len());
                let _ = stream.write_all(&rest[..rest.len().min(chunk)]);
            }
        });
        url
    }

    fn sample() -> (Vec<u8>, String) {
        let data: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
        let sha = format!("{:x}", Sha256::digest(&data));
        (data, sha)
    }

    pub fn plain_agent() -> ureq::Agent {
        ureq::Agent::config_builder().proxy(None).build().into()
    }

    #[test]
    fn resumes_after_dropped_connections() {
        let (data, sha) = sample();
        let dest = crate::test_dir("dl-drop").join("f.bin");
        let url = serve(data.clone(), 300_000, true);
        fetch(&plain_agent(), &url, &dest, data.len() as u64, &sha, &Control::default(), |_| {}).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
        assert!(!part_path(&dest).exists());
    }

    /// Bağlantıda `first` bayttan sonra susan, kapatmayan sunucu; sonrakilerde parça parça ama hep yollayan.
    fn serve_slowly(data: Vec<u8>, first: usize, pause: Duration) -> (String, std::sync::Arc<std::sync::Mutex<Vec<usize>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", listener.local_addr().unwrap());
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            let mut open = Vec::new();
            for (n, stream) in listener.incoming().enumerate() {
                let mut stream = stream.unwrap();
                let lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty());
                let from = lines.filter_map(|l| l.to_lowercase().strip_prefix("range: bytes=")?.trim_end_matches('-').parse().ok()).last().unwrap_or(0);
                log.lock().unwrap().push(from);
                let _ = write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len() - from);
                if n == 0 && first < data.len() {
                    let _ = stream.write_all(&data[..first]);
                    open.push(stream);
                    continue;
                }
                for part in data[from..].chunks(data.len() / 10) {
                    let _ = stream.write_all(part);
                    std::thread::sleep(pause);
                }
            }
        });
        (url, asked)
    }

    #[test]
    fn only_silence_ends_a_connection() {
        let quiet = |ms| ureq::Agent::config_builder().proxy(None).timeout_per_read(Some(Duration::from_millis(ms))).build().into();
        let (data, sha) = sample();
        let get = |url: &str, dest: &Path| fetch(&quiet(2000), url, dest, data.len() as u64, &sha, &Control::default(), |_| {});
        // Toplamı sınırdan uzun süren ama hep veri gelen indirme tek bağlantıda biter.
        let dest = crate::test_dir("dl-slow").join("f.bin");
        let (url, asked) = serve_slowly(data.clone(), usize::MAX, Duration::from_millis(300));
        let begin = std::time::Instant::now();
        get(&url, &dest).unwrap();
        assert!(begin.elapsed() > Duration::from_millis(2500));
        assert_eq!((fs::read(&dest).unwrap() == data, asked.lock().unwrap().clone()), (true, vec![0]));
        // Susan bağlantı bırakılır, kalan bayttan sürer.
        let dest = crate::test_dir("dl-silent").join("f.bin");
        let (url, asked) = serve_slowly(data.clone(), 200_000, Duration::ZERO);
        get(&url, &dest).unwrap();
        assert_eq!((fs::read(&dest).unwrap() == data, asked.lock().unwrap().clone()), (true, vec![0, 200_000]));
        // Gerçek programda da toplam süre sınırı yok.
        let config = agent();
        assert_eq!((config.config().timeout_per_read(), config.config().timeouts().recv_body, config.config().timeouts().global), (Some(SILENCE), None, None));
    }

    #[test]
    fn a_server_that_always_starts_over_and_breaks_is_given_up() {
        let (data, sha) = sample();
        let dest = crate::test_dir("dl-over").join("f.bin");
        let url = serve(data.clone(), 300_000, false);
        let control = Control::default();
        let begin = std::time::Instant::now();
        let r = fetch(&plain_agent(), &url, &dest, data.len() as u64, &sha, &control, |_| {
            if begin.elapsed() > Duration::from_secs(60) {
                control.cancel();
            }
        });
        assert!(matches!(r, Err(Stop::Failed(_))), "{r:?}");
    }

    #[test]
    fn restarts_when_server_ignores_range() {
        let (data, sha) = sample();
        let dest = crate::test_dir("dl-norange").join("f.bin");
        fs::write(part_path(&dest), &data[..1000]).unwrap();
        let url = serve(data.clone(), usize::MAX, false);
        fetch(&plain_agent(), &url, &dest, data.len() as u64, &sha, &Control::default(), |_| {}).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
    }

    #[test]
    fn pause_keeps_the_part_and_resume_finishes() {
        let (data, sha) = sample();
        let dest = crate::test_dir("dl-pause").join("f.bin");
        let url = serve(data.clone(), usize::MAX, true);
        let control = Control::default();
        let r = fetch(&plain_agent(), &url, &dest, data.len() as u64, &sha, &control, |n| {
            if n > 200_000 {
                control.pause()
            }
        });
        assert_eq!(r, Err(Stop::Paused));
        let kept = fs::metadata(part_path(&dest)).unwrap().len();
        assert!(kept > 200_000 && kept < data.len() as u64);
        let mut first = None;
        fetch(&plain_agent(), &url, &dest, data.len() as u64, &sha, &Control::default(), |n| {
            first.get_or_insert(n);
        })
        .unwrap();
        assert_eq!(first, Some(kept));
        assert_eq!(fs::read(&dest).unwrap(), data);
    }

    #[test]
    fn wrong_hash_is_rejected() {
        let (data, _) = sample();
        let dest = crate::test_dir("dl-hash").join("f.bin");
        let url = serve(data.clone(), usize::MAX, true);
        let r = fetch(&plain_agent(), &url, &dest, data.len() as u64, &"0".repeat(64), &Control::default(), |_| {});
        assert!(matches!(r, Err(Stop::Failed(_))));
        assert!(!dest.exists() && !part_path(&dest).exists());
    }
}
