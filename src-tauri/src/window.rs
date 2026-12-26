//! Pencerenin ekrana sığdırılması. Hesap yalnız sayılarla yapılır; Tauri'den bağımsızdır.

use crate::core::Place;

/// Sayfanın olağan ve en küçük ölçüsü, mantıksal piksel.
pub const NORMAL: (f64, f64) = (1180.0, 760.0);
const SMALLEST: (f64, f64) = (880.0, 560.0);

/// Bir ekranın görev çubuğu dışındaki alanı, piksel olarak, ve ölçeği.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
}

/// Pencerenin görünen kısmının çevresindeki kenar (Windows'ta görünmez boyutlandırma payı), mantıksal piksel.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Frame {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// En küçük pencere ölçüsü, mantıksal piksel: hiçbir ekranın çalışma alanından büyük olmaz.
pub fn smallest(areas: &[Area]) -> (f64, f64) {
    areas.iter().fold(SMALLEST, |(w, h), a| (w.min((f64::from(a.width) / a.scale).floor()), h.min((f64::from(a.height) / a.scale).floor())))
}

/// Pencerenin açılacağı yer: görünen kısmı bütünüyle tek bir çalışma alanının içindedir. Sığan kayıtlı yer değişmez.
/// Kayıt yoksa ya da başlık çubuğu artık hiçbir ekranda değilse olağan ölçüyle `main` ekranının ortası.
pub fn open_at(saved: Option<Place>, areas: &[Area], main: usize, frame: Frame) -> Option<Place> {
    const BAR: i32 = 38;
    const GRIP: i32 = 120;
    let overlap = |p: &Place, a: &Area| {
        let w = (p.x + p.width).min(a.x + a.width) - p.x.max(a.x);
        let h = (p.y + BAR).min(a.y + a.height) - p.y.max(a.y);
        if h >= BAR / 2 { w } else { 0 }
    };
    let found = saved.and_then(|p| areas.iter().max_by_key(|a| overlap(&p, a)).filter(|a| overlap(&p, a) >= GRIP).map(|a| (p, a)));
    let area = found.map(|f| f.1).or(areas.get(main)).or(areas.first())?;
    let px = |n: f64| (n * area.scale).round() as i32;
    let (left, top, right, bottom) = (px(frame.left), px(frame.top), px(frame.right), px(frame.bottom));
    let (x, y, width, height) = match found {
        Some((p, _)) => {
            let least = smallest(areas);
            // Ölçek büyüdüyse eski ölçü en küçükten küçük kalabilir; Windows onu yerinden taşırarak büyütürdü.
            let width = (p.width - left - right).max(px(least.0)).min(area.width);
            let height = (p.height - top - bottom).max(px(least.1)).min(area.height);
            let inside = |at: i32, start: i32, room: i32| at.clamp(start, start + room);
            (inside(p.x + left, area.x, area.width - width), inside(p.y + top, area.y, area.height - height), width, height)
        }
        None => {
            let (width, height) = (px(NORMAL.0).min(area.width), px(NORMAL.1).min(area.height));
            (area.x + (area.width - width) / 2, area.y + (area.height - height) / 2, width, height)
        }
    };
    Some(Place { x: x - left, y: y - top, width: width + left + right, height: height + top + bottom, maximized: found.is_some_and(|f| f.0.maximized) })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Frame = Frame { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 };
    /// Windows'un gölgeli çerçevesiz penceresi: yanlarda ve altta görünmez pay.
    const EDGES: Frame = Frame { left: 8.0, top: 0.0, right: 8.0, bottom: 8.0 };

    fn area(x: i32, y: i32, width: i32, height: i32, scale: f64) -> Area {
        Area { x, y, width, height, scale }
    }

    fn place(x: i32, y: i32, width: i32, height: i32) -> Place {
        Place { x, y, width, height, maximized: false }
    }

    /// Görünen kısım (x, y, genişlik, yükseklik).
    fn seen(p: Place, f: Frame, scale: f64) -> (i32, i32, i32, i32) {
        let px = |n: f64| (n * scale).round() as i32;
        (p.x + px(f.left), p.y + px(f.top), p.width - px(f.left) - px(f.right), p.height - px(f.top) - px(f.bottom))
    }

    #[test]
    fn small_screens_hold_the_whole_window() {
        // (ekran, ölçek, görev çubuğu dışındaki yükseklik)
        for (width, height, scale) in [(1024, 720, 1.0), (1366, 708, 1.25), (1366, 696, 1.5), (1920, 1008, 1.5), (800, 552, 1.0), (1280, 680, 1.75)] {
            for (x, y) in [(0, 0), (-1366, 48), (1920, -300)] {
                let areas = [area(x, y, width, height, scale)];
                let least = smallest(&areas);
                assert!(least.0 * scale <= f64::from(width) && least.1 * scale <= f64::from(height), "{least:?}");
                let huge = place(x + 300, y + 200, 4000, 3000);
                let tiny = place(x + width - 200, y + height - 60, 300, 200);
                for frame in [NONE, EDGES] {
                    for saved in [None, Some(huge), Some(tiny)] {
                        let (vx, vy, vw, vh) = seen(open_at(saved, &areas, 0, frame).unwrap(), frame, scale);
                        assert!(vx >= x && vy >= y && vx + vw <= x + width && vy + vh <= y + height, "{width}x{height} {saved:?} {vx} {vy} {vw} {vh}");
                        assert!(f64::from(vw) + 1.0 >= least.0 * scale && f64::from(vh) + 1.0 >= least.1 * scale);
                    }
                }
            }
        }
    }

    #[test]
    fn a_large_screen_opens_the_normal_size_in_the_middle() {
        assert_eq!(open_at(None, &[area(0, 0, 1920, 1032, 1.0)], 0, NONE), Some(place(370, 136, 1180, 760)));
        let big = [area(0, 0, 1920, 1032, 1.0), area(1920, 0, 2560, 1528, 1.5)];
        assert_eq!(open_at(None, &big, 1, NONE), Some(place(1920 + 395, 194, 1770, 1140)));
        assert_eq!(seen(open_at(None, &big, 1, EDGES).unwrap(), EDGES, 1.5), (1920 + 395, 194, 1770, 1140));
        assert_eq!(smallest(&big), SMALLEST);
        assert_eq!(open_at(None, &[], 0, NONE), None);
    }

    #[test]
    fn a_saved_place_that_fits_is_kept() {
        // Ortada 2560x1600 ana ekran, solda dik 1080x1920, sağda 1920x1080.
        let areas = [area(0, 0, 2560, 1528, 1.5), area(-1080, 0, 1080, 1872, 1.0), area(2560, 0, 1920, 1032, 1.0)];
        for saved in [place(60, 168, 1560, 1140), place(-1060, 200, 1040, 760), place(2600, 40, 1180, 760)] {
            for frame in [NONE, EDGES] {
                assert_eq!(open_at(Some(saved), &areas, 0, frame), Some(saved));
                let full = Place { maximized: true, ..saved };
                assert_eq!(open_at(Some(full), &areas, 0, frame), Some(full));
            }
        }
        // Görünmez pay ekranın dışında kalabilir, görünen kısım kenara dayalıdır.
        let edge = place(2560 - 8, 0, 1000 + 16, 1032 + 8);
        assert_eq!(open_at(Some(edge), &areas, 0, EDGES), Some(edge));
    }

    #[test]
    fn a_saved_place_that_does_not_fit_is_moved_or_narrowed() {
        let areas = [area(0, 0, 2560, 1528, 1.0), area(-1080, 0, 1080, 1872, 1.0), area(2560, 0, 1920, 1032, 1.0)];
        assert_eq!(open_at(Some(place(-1080, 100, 1180, 760)), &areas, 0, NONE), Some(place(-1080, 100, 1080, 760)));
        // İki ekrana yayılmış ya da alttan taşan pencere başlığının çoğunun durduğu ekrana çekilir.
        assert_eq!(open_at(Some(place(2300, 900, 900, 700)), &areas, 0, NONE), Some(place(2560, 332, 900, 700)));
    }

    #[test]
    fn a_lost_screen_or_a_new_scale_is_handled() {
        let two = [area(0, 0, 2560, 1528, 1.0), area(-1080, 0, 1080, 1872, 1.0)];
        let left = place(-1060, 200, 1040, 760);
        let middle = Some(place(690, 384, 1180, 760));
        assert_eq!(open_at(Some(left), &two[..1], 0, NONE), middle);
        // Başlık çubuğu ekranın altında ya da üstünde kalmışsa tutulamaz.
        for saved in [place(100, 1520, 900, 700), place(100, -300, 900, 700)] {
            assert_eq!(open_at(Some(saved), &two, 0, NONE), middle);
        }
        // Ekran %100'den %150'ye geçti: pencere en küçük ölçüye büyür ve içeride kalır.
        let scaled = [area(0, 0, 1920, 1008, 1.5)];
        assert_eq!(open_at(Some(place(900, 400, 900, 600)), &scaled, 0, NONE), Some(place(600, 168, 1320, 840)));
        // Çözünürlük küçüldü.
        assert_eq!(open_at(Some(place(200, 100, 1180, 760)), &[area(0, 0, 1024, 720, 1.0)], 0, NONE), Some(place(0, 0, 1024, 720)));
    }
}
