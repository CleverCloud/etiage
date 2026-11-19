/// Formate une durée en secondes : « 45 min », « 2 h 10 », « 3 j 4 h ».
pub fn formater_duree(s: u64) -> String {
    let j = s / 86_400;
    let h = (s % 86_400) / 3_600;
    let m = (s % 3_600) / 60;
    match (j, h, m) {
        (0, 0, 0) => "0 min".into(),
        (0, 0, m) => format!("{m} min"),
        (0, h, m) if m > 0 => format!("{h} h {m}"),
        (0, h, _) => format!("{h} h"),
        (j, h, _) if h > 0 => format!("{j} j {h} h"),
        (j, _, _) => format!("{j} j"),
    }
}

/// Lit une durée en argument : « 4h » → 14 400, « 30min » → 1 800, « 2j » → 172 800.
pub fn parser_duree(s: &str) -> Option<u64> {
    let (corps, mult) = s
        .strip_suffix("min")
        .map(|c| (c, 60))
        .or_else(|| s.strip_suffix('h').map(|c| (c, 3_600)))
        .or_else(|| s.strip_suffix('j').map(|c| (c, 86_400)))?;
    corps.parse::<u64>().ok().map(|n| n * mult)
}
