//! Sürüm karşılaştırma: "2026.51.7" ve aynı sürümün derleme numarası ("2026.51.7+2").

use std::cmp::Ordering;

fn parts(v: &str) -> (Vec<u64>, u64) {
    let (main, build) = v.trim().split_once('+').unwrap_or((v.trim(), "0"));
    let nums = main
        .trim_start_matches('v')
        .split('.')
        .map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0))
        .collect();
    (nums, build.parse().unwrap_or(0))
}

pub fn compare(a: &str, b: &str) -> Ordering {
    let ((mut a, build_a), (mut b, build_b)) = (parts(a), parts(b));
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    a.cmp(&b).then(build_a.cmp(&build_b))
}

/// Dosya adındaki sürüm: desenin ilk grubu, varsa ikinci grup derleme numarası.
pub fn of_file(pattern: &regex::Regex, name: &str) -> Option<String> {
    let c = pattern.captures(name)?;
    Some(match c.get(2) {
        Some(build) => format!("{}+{}", &c[1], build.as_str()),
        None => c[1].to_string(),
    })
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    compare(candidate, current) == Ordering::Greater
}

pub fn major(v: &str) -> u64 {
    parts(v).0.first().copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_versions() {
        assert!(is_newer("6.0.10", "6.0.9"));
        assert!(is_newer("v2.1", "2.0.9"));
        assert!(is_newer("2026.51.7+2", "2026.51.7"));
        assert!(is_newer("2026.52.0", "2026.51.7+9"));
        assert!(!is_newer("6.0.5", "6.0.5.0"));
        assert_eq!(major("6.0.5"), 6);
    }
}
