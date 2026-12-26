# Stippla Studio

Stippla Studio installs, opens and updates the Stippla apps for Windows: Stippla Folio (PDF), Stippla Retouch (images), Stippla Vertex (vector drawing), Stippla Trace (sketching), Stippla Spread (page layout) and Stippla Matter (3D materials). It is free and open source (GPL-3.0-or-later), with no account and no payment.

## Install

Download the [latest setup file](https://github.com/goktugbr/stippla-studio/releases/latest/download/Stippla-Studio-setup.exe) or get it from [stippla.com](https://stippla.com). Then choose the apps you want inside Stippla Studio. The setup file is not digitally signed, so Windows may warn about an unknown publisher.

The rest of this page is in Turkish and is meant for developers.

Stippla uygulamalarını kuran, açan ve güncelleyen masaüstü uygulaması.
Açık kaynak (GPL-3.0-or-later), hesap ve ödeme yok.

## Ne yapar?
- **Uygulamalar**: Stippla Folio, Stippla Trace, Stippla Vertex, Stippla Spread, Stippla Matter ve Stippla Retouch'u kurar, açar, onarır, kaldırır. Kaynağı ya da paketi olmayan Stippla Retouch görünmez.
- **Eklentiler**: Yapay zeka modelleri ve OCR dilleri. İndirme duraklatılabilir, kaldığı yerden sürer, SHA-256 ile doğrulanır.
- **Güncellemeler**: sırayla `*-builds` klasörleri, paket klasörü ve GitHub'daki yayınlar; ayrıca Stippla Retouch'un görüntü motoru ile yapay zekâ araçlarının yeni sürümleri.
- Stippla Trace çizimleri `Apps/Trace-data` klasöründedir; kurma, güncelleme ve kaldırma ona dokunmaz.
- Bilgisayarda zaten olan modelleri tanır ve yeniden indirmez. Yalnızca kendi indirdiği dosyaları siler.

## Oluştur
Görselleri bu bilgisayardaki ComfyUI'ye yaptıran sayfa (`ui/create.js`, `src-tauri/src/create.rs`). Hiçbir şey internete yüklenmez.
- **Görsel üret**: "Hızlı fotoğraf" RealVisXL'dir ve yalnızca İngilizce tarif anlar. "Ayrıntılı" Qwen Image Edit'tir; Türkçe ve Almanca da anlar, daha yavaştır.
- **Yazarak düzenle** Qwen, **Arka planı kaldır** BiRefNet, **Görseli büyüt** Real-ESRGAN kullanır. **Boyutlandır** ve **Dönüştür** sayfanın içinde yapılır, ekran kartı gerekmez. **Yapay Zekâyla Doldur** Stippla Retouch'u açar. Bu özellik adları her dilde yalnızca `ai_fill`, `smart_fill` ve `smart_remove` metinlerindedir.
- Motor yalnızca iş verilince başlar. İşler sırayla yapılır. 5 dakika boş kalınca modeller ekran kartının belleğinden çıkar; "Ekran kartını boşalt" bunu hemen yapar.
- İptal yalnızca bu sayfanın işini durdurur, motoru kullanan başka uygulamalara dokunmaz.
- Görseller `<kök>/Create` klasöründe, liste `data/create.json` dosyasındadır. ComfyUI'nin çıktı klasörüne bir şey yazılmaz.
- ComfyUI'nin yeri **Ayarlar → Klasörler → ComfyUI** bölümünden seçilir (`main.py` aranır); seçilmemişse kullanıcı klasöründeki `ComfyUI` kullanılır.
  Stippla Retouch aynı klasörü kullanıyorsa motoru onun komutu başlatır, yoksa Studio kendisi başlatır ve model klasörünü `data/comfyui-models.yaml` ile bildirir (`src-tauri/src/engine.rs`).
- Model indirmeden önce ComfyUI ve ekran kartının belleği denetlenir (gereken GB'lar `engine.rs` içindeki `TOOLS`). Kart yalnızca sürücünün kayıt defterindeki bilgisinden okunur.
- Motoru Studio başlatmıyorsa ComfyUI'nin `extra_model_paths.yaml` dosyasında `background_removal: background_removal` satırı olmalıdır; eksikse sayfa bunu söyler.

## Shelf
Üstteki sekmeler: **Fontlar**, **Dokular**, **HDRI**, **3D modeller**. Adı `shelf` metninden, sekmeler `ui/shelf.js` içindeki `TABS` listesinden gelir.
- Fontlar (OFL, Apache, UFL) `src-tauri/fonts.json` listesiyle gelir: adres, boyut, SHA-256, tam ad. Liste `scripts/make-fonts.py` ile yenilenir. Değişken değil, sabit stiller kurulur; eski programlar da görür.
- Kurulum yalnızca bu kullanıcı içindir (`%LOCALAPPDATA%\Microsoft\Windows\Fonts` ve HKCU), yönetici izni istemez. Bilgisayarda zaten olan stile dokunulmaz, yalnızca buradan kurulan kaldırılır.
- Studio'yu uygulama kutusu olan bir programın içinden başlatma: kayıtlar o programa özel kalır ve font başka yerde görünmez.
- Dokular, HDRI'lar ve modeller Poly Haven API'sinden gelir (CC0), `<kök>/Shelf` klasörüne iner, MD5 ile doğrulanır. API koşulları sayfada "Powered by Poly Haven" yazmasını ister; kaldırma.
- Kayıtlar `data/shelf.json`, önizlemeler `cache/shelf` içindedir.

## Görünüm
Tema (Sistem, Açık, Koyu) sol alttan ya da **Ayarlar → Görünüm** bölümünden seçilir. Sistem, Windows'un ayarını izler.
Seçim ayrıca kök klasördeki `theme.json` dosyasına yazılır: `{ "mode": "system" | "light" | "dark" }`. Stippla Folio ve Stippla Retouch bu dosyayı okur;
silinirse uygulama bir sonraki açılışta yeniden oluşturur.

Pencere kapatıldığı yerde ve boyutta yeniden açılır (`data/settings.json` → `window`). O ekran artık yoksa ana ekranın ortasında açılır.

Uygulamaların harfli logoları (Unbounded Bold, SIL OFL 1.1) `python scripts/make_app_logos.py "scripts/fonts/Unbounded[wght].ttf" ../_brand/logolar`
ile üretilir; `tiles` içindekiler `ui/tiles` klasörüne kopyalanır, uygulamaların kendi simgeleri de oradan alınır.

Stippla Studio'nun kendi logosu `scripts/make_studio_logo.py <klasör>` ile üretilir; çıkan dosyalar `src-tauri/icons` (studio-1024.png → icon.png, studio.ico → icon.ico) ve `ui/tiles/st.png` yerine kopyalanır.

## Arka planda çalışma
Pencere kapatılınca (X, Alt+F4) Stippla Studio bildirim alanındaki gizli simgelerde çalışmayı sürdürür. **Ayarlar → Arka plan** bölümünden kapatılabilir.
- Simgeye tıklamak pencereyi açar, pencere öndeyken gizler. Sağ tık menüsünde kurulu uygulamalar, güncelleme denetimi ve çıkış vardır.
- Simge mavi zemin olmadan yalnızca nokta bulutudur; görev çubuğunun rengine göre beyaz ya da koyu olur. `python scripts/make_tray_icon.py <klasör>` ile üretilir, `src-tauri/icons` içine kopyalanır.
- Gizliyken sayfa uyutulur, düzenli ölçümler durur. Güncellemelere günde bir kez bakılır, bağlantı yoksa on dakikada bir yeniden denenir; sonuç simgenin ipucunda yazar.
- "Windows ile başlat" varsayılan olarak kapalıdır. Açılınca `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` altına `"...\Stippla Studio.exe" --hidden` yazar.

| Seçenek | Ne yapar? |
|---|---|
| `--hidden` | Pencere açmadan gizli simgelerde başlar. İlk açılışa kadar WebView2 de başlamaz. |
| `--quit` | Çalışan kopyayı kapatır. İş sürüyorsa kapatmaz; süreç hâlâ çalışıyorsa reddedilmiştir. |
| `--toggle` | Simgeye tıklamakla aynı. |

## Dil
Varsayılan dil İngilizcedir; Türkçe ve Almanca **Settings → Appearance → Language** bölümünden seçilir. Windows'un diline bakılmaz.
Seçim kök klasördeki `language.json` dosyasına da yazılır: `{ "language": "en" | "tr" | "de" }`. Stippla Folio ve Stippla Retouch bu dosyayı okur.

Bütün metinler `ui/i18n/en.json`, `tr.json` ve `de.json` tablolarındadır; üçünde de aynı anahtarlar olmalıdır (testler denetler).
Rust kodu cümle değil `say!("anahtar", ad = değer)` ile kod gönderir, arayüz çevirir.

## Başka bir bilgisayara kurma
1. `scripts\make-setup.ps1` → `builds\setup\Stippla Studio_<sürüm>_x64-setup.exe`. Bu klasör, kurulu kopyaya güncelleme olarak sunulmaz.
2. `scripts\make-packages.ps1` → `Releases\<tarih>`: kurulum dosyası, `packages` klasörü ve içinde `stippla-packages.json` (sürüm, boyut, SHA-256). Var olan klasörün üzerine yazmaz.
3. Klasör olduğu gibi taşınır (USB ya da eşitlenen klasör) ve kurulum dosyası çalıştırılır. İlk ekranda uygulamalar ve kurulacak yer seçilir.

- Kurulum yöneticilik izni istemez: `%LOCALAPPDATA%\Programs\Stippla Studio`.
- Kök klasör sırası: `STIPPLA_ROOT`, `HKCU\Software\Stippla Studio` → `Root`, `<kök>\Launcher\app` içindeki exe'nin yeri, sonra ilk ekran.
- `*-builds` klasörü olan kökte paket klasörü kullanılmaz.
- Paket klasörü seçildiyse ilk ekranda yalnız paketi olan uygulamalar görünür. `catalog.json` içindeki `ignored` listesindeki uygulamalar Studio'nun dışındadır: listeye, güncellemelere ve pakete girmez. Paketlere yalnız yerleşik listedeki uygulamalar girer.
- Stippla Retouch `Retouch-builds\StipplaRetouch-<sürüm>-offline.zip` paketinden kurulur: NTFS ve 1,8 GB boş yer ister, `<kök>\Retouch` içine açılır, kendi `setup.ps1` betiği çalışır.
  Kaldırırken önce `uninstall.ps1` çalışır; başarısızsa hiçbir şey silinmez. Kaynak klasöründe (`.git` ya da `*-builds` varsa) paket sunulmaz ve kaldırma reddedilir.
- Dizinde olmayan ya da boyutu veya SHA-256 değeri tutmayan dosya çalıştırılmaz. Dizin imzalı değildir: değer bozulmayı yakalar, dizini ve paketi birlikte değiştireni yakalamaz.
- Studio kaldırılınca uygulamalar, veriler ve `Root` kaydı kalır.
- Deneme kopyası: `make-setup.ps1 -Name 'Stippla Studio Test'` ayrı ad ve ayrı kayıt anahtarı kullanır; `tests/fake-app.*` küçük sahte uygulamalardır.

## GitHub'daki yayınlar
Paket klasörü olmayan bilgisayarda uygulamalar kendi depolarının son yayınından kurulur (`src-tauri/src/online.rs`).
- Studio `https://github.com/goktugbr/<depo>/releases/latest/download/stippla-package.json` dosyasını okur; dosya kurulum dosyasının adresini, boyutunu ve SHA-256 değerini söyler. Adres belirli bir yayını göstermelidir ("latest" kabul edilmez).
- Yalnız https, `github.com` içinde uygulamanın kendi deposu ve `*.githubusercontent.com` açılır; her yönlendirme ayrıca denetlenir. Kimlik, ürün adı, dosya adı, boyut ve özet tutmuyorsa hiçbir şey çalışmaz. Eski sürüm yenisinin yerine geçmez.
- `*-builds` klasörü olan kökte internete bakılmaz. Diğerlerinde, pencere gizliyken de, kendiliğinden günde bir kez bakılır; "Denetle" hemen bakar. Paket klasöründen kurulan bilgisayar da daha yeni yayını görür.
- Yayını olmayan uygulamada "Henüz yayınlanmadı", internet yoksa "Bağlantı yok" yazar.
- `make-packages.ps1` yüklenecek dosyaları `cache/github/<depo>` klasörlerine koyar: kurulum dosyası sabit adıyla ve yanında `stippla-package.json`. Yayının etiketi, dosyadaki `url` içindeki etiketle aynı olmalıdır. Betik hiçbir şey yüklemez.
- Belirli derlemeler `make-packages.ps1 -Release <liste.json> -GitHub <klasör>` ile hazırlanır: `[{ "id": "trace", "path": "Trace-builds/test/...exe", "sha256": "..." }]`. Yalnız listedekiler alınır, özeti tutmayan dosyada betik durur.
- Yayın iki dosyasıyla birlikte önce taslak olarak hazırlanmalıdır: "latest" olduğu anda `stippla-package.json` yerinde olmalı. "Pre-release" görülmez.
- Hatalı yayın daha büyük bir sürümle (Folio'da derleme numarasıyla) düzeltilir. Yayını geri almak yeni kurulumları eski sürüme döndürür, kurulu olanlara dokunmaz.
- Depo adı, sahibi, dosya adları ve `schema` değişirse eski Studio'lar güncelleme alamaz.
- Güncelleme denemesi: `make-setup.ps1 -Name 'Stippla Studio Test' -FakeGitHub` ve `STIPPLA_FAKE_GITHUB`.

## Lisanslar
Programın içindeki kitaplıkların, simgelerin ve logo yazısının lisans metinleri `ui/licences` klasöründedir: **Ayarlar → Açık kaynak lisansları** bölümünde açılır, kurulum dosyası da `licences` klasörüne koyar.
Kitaplıklar değişince `python scripts/licences.py` ile yenilenir (kullanımı dosyanın başında).

## Klasörler (`<kök>\Launcher`)
| Klasör | İçerik |
|---|---|
| `src-tauri/`, `ui/` | Kaynak kod (Tauri 2 + düz HTML/JS, paketleyici yok) |
| `app/` | Çalışan uygulama |
| `builds/` | Derlenen sürümler; daha yenisi varsa uygulama kendini buradan günceller |
| `data/`, `cache/` | Ayarlar, geçmiş, WebView2 önbelleği |

## Derleme
`powershell -ExecutionPolicy Bypass -File scripts\build.ps1`

Derleyen bilgisayarın klasör adları programa girmesin diye bayraklar `scripts\flags.ps1` içindedir.

Sürüm yükseltmek için `src-tauri/Cargo.toml` içindeki `version` değerini artırıp yeniden derle.
Gerçek Stippla Retouch paketi yalnızca taklit Windows kullanıcısıyla denenir: `real_retouch_package_round_trip` (USERPROFILE, LOCALAPPDATA, APPDATA, STIPPLA_PACKAGE_ROOT ve STIPPLA_PACKAGE_VERSION ayarlanmalı; STIPPLA_PACKAGE_ONLINE yerel sahte yayından dener).
Testler: `cargo test` (internet isteyen test: `cargo test -- --ignored`).

## Yeni uygulama ya da eklenti ekleme
Yerleşik listede (`src-tauri/catalog.json`) olmayan bir uygulama kendi klasörüne bir `stippla-app.json` koyar (örneğin `<kök>\Vertex\stippla-app.json`).
Aynı `id` yerleşik kaydın yerine geçer. Biçim `src-tauri/catalog.json` ile aynıdır:

```json
{
  "apps": [{
    "id": "vertex", "name": "Stippla Vertex", "tile": "vx", "tagline": "Vektör çizim", "license": "GPL-3.0",
    "install": {
      "type": "nsis",
      "builds": "Vertex-builds",
      "pattern": "^Stippla Vertex_(\\d+(?:\\.\\d+)+)_x64-setup(?:-(\\d+))?\\.exe$",
      "product": "Stippla Vertex",
      "target": "Apps/Vertex"
    }
  }],
  "addons": []
}
```

`name`, `tagline`, `description` ve `license` düz yazı ya da dillere göre bir nesne olabilir; eksik dilde İngilizce gösterilir.
Uygulama adı her yerde tam yazılır ("Stippla Matter"); kısa ad yazan kaydın başına Studio kendisi "Stippla" ekler. Diller için örnek:
`"tagline": { "en": "Vector drawing", "tr": "Vektör çizim", "de": "Vektorgrafik" }`

Betikle kurulan uygulamada ("type": "script") `exe` açılır; yoksa `other_exes` içinden ilk bulunan açılır. Hepsi, yalnızca `workdir` içinden
çalışıyorsa "çalışıyor" sayılır. Temel açık kaynak projeler `credits` listesine (`name`, `license`, `website`) yazılır ve yalnızca **Ayarlar → Açık kaynak lisansları**
bölümünde görünür; bileşenlerin `name` ve `update_text` metinleri proje adı içermez. Bileşenlerde `source` boşsa yeni sürüm aranmaz, `param` boşsa sürümü betik seçer.

Yollar Stippla Studio klasörüne göredir ve onun dışına çıkamaz. Eklenti dosyalarında `size` ve `sha256` zorunludur.
Aynı paketi kullanan başka uygulamalar `also` listesine yazılır; paket bir kez listelenir ve bir kez indirilir. `comfy` (örneğin `"0.49"`) gereken en eski ComfyUI sürümüdür:
doluysa Eklentiler sayfası eski sürümü, `extra_model_paths.yaml` içinde eksik klasörü ya da yetersiz ekran kartını tek satırda söyler, dosyayı değiştirmez.
