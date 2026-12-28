//! What code gave once is what it gives still. For what has no better statement than its result:
//! rules of thumb, and whole files read. Those results were checked on real files, by other means.

/// FNV-1a, in a few digits.
pub(crate) fn sum(values: impl IntoIterator<Item = u32>) -> String {
    let mix = |h: u64, v: u32| (h ^ u64::from(v)).wrapping_mul(0x0100_0000_01B3);
    format!(
        "{:012x}",
        values.into_iter().fold(0xCBF2_9CE4_8422_2325, mix) >> 16
    )
}

/// The numbers and words of a line.
fn words(line: &str) -> Vec<&str> {
    line.split([' ', ',', '[', ']', '(', ')', '{', '}'])
        .filter(|w| !w.is_empty())
        .collect()
}

/// The first place where `got` is not what `want` is, but for rounding: `least` is allowed whatever
/// the size of a number.
fn differs(got: &str, want: &str, least: f64) -> Option<String> {
    let (got, want) = (words(got), words(want));
    let near = |a: &str, b: &str| match (a.parse::<f64>(), b.parse::<f64>()) {
        (Ok(a), Ok(b)) => (a - b).abs() <= (2e-5 * a.abs().max(b.abs())).max(least),
        _ => false,
    };
    let at = (0..got.len().max(want.len())).find(|&i| match (got.get(i), want.get(i)) {
        (Some(a), Some(b)) => a != b && !near(a, b),
        _ => true,
    })?;
    let part = |w: &[&str]| w[at.saturating_sub(6).min(w.len())..w.len().min(at + 6)].join(" ");
    Some(format!("{} | was {}", part(&got), part(&want)))
}

/// Fails unless `lines` are those of `pinned/{name}.txt`, each found by its first two words, up to
/// what `least` says for those. After a change that is meant, write them anew by running the test
/// with `FCS_RAW_PIN=1`, and look at what changed.
pub(crate) fn pinned(name: &str, lines: &[String], least: impl Fn(&str) -> f64) {
    let key = |line: &str| line.splitn(3, ' ').take(2).collect::<Vec<_>>().join(" ");
    let keys: std::collections::HashSet<String> = lines.iter().map(|l| key(l)).collect();
    assert_eq!(keys.len(), lines.len(), "two lines are named the same");
    let path = format!("{}/src/pinned/{name}.txt", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("FCS_RAW_PIN").is_some() {
        std::fs::write(path, lines.join("\n") + "\n").unwrap();
        return;
    }
    let saved = std::fs::read_to_string(path).unwrap();
    let saved: std::collections::HashMap<String, &str> =
        saved.lines().map(|l| (key(l), l)).collect();
    let wrong = lines.iter().filter_map(|line| {
        let key = key(line);
        let found = differs(
            line,
            saved.get(&key).copied().unwrap_or_default(),
            least(&key),
        )?;
        Some(format!("{key}: {found}"))
    });
    let wrong: Vec<String> = wrong.collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Numbers by chance, the same each time: that of `i`.
pub(crate) fn chance(i: usize) -> u32 {
    let mut v = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    v = (v ^ v >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    v = (v ^ v >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    (v >> 32) as u32
}

/// A 1 for each that holds and a 0 for the rest, in runs: `0x3 1x7`.
pub(crate) fn runs(all: impl IntoIterator<Item = bool>) -> String {
    let mut out: Vec<(bool, usize)> = Vec::new();
    for v in all {
        match out.last_mut() {
            Some((last, n)) if *last == v => *n += 1,
            _ => out.push((v, 1)),
        }
    }
    let out: Vec<String> = out
        .iter()
        .map(|(v, n)| format!("{}x{n}", u8::from(*v)))
        .collect();
    out.join(" ")
}

/// What `values` come to, `per` of them at a time, each weighed by chance: a number for each part
/// that changes when any of its values does.
pub(crate) fn gist(values: impl IntoIterator<Item = f32>, per: usize) -> String {
    let mut sums: Vec<f64> = Vec::new();
    for (i, v) in values.into_iter().enumerate() {
        if i % per == 0 {
            sums.push(0.0);
        }
        let weight = f64::from(chance(i)) / f64::from(u32::MAX) + 0.1;
        sums[i / per] += weight * f64::from(v) / per as f64;
    }
    let shown: Vec<String> = sums.iter().map(|v| format!("{v:.7}")).collect();
    shown.join(" ")
}
