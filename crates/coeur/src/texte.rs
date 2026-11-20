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

/// Formate un nombre avec une espace groupée par trois : 1862 → « 1 862 ».
pub fn formater_nombre(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// Nom court d'un poste : ses deux derniers composants de chemin,
/// « /Users/quentin/work/clever-ai-code-gen/integration » → « clever-ai-code-gen/integration ».
pub fn nom_poste(chemin: &str) -> String {
    let composants: Vec<&str> = chemin.split('/').filter(|c| !c.is_empty()).collect();
    composants
        .iter()
        .rev()
        .take(2)
        .rev()
        .copied()
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn les_nombres_sont_groupes_par_trois_avec_une_espace() {
        assert_eq!(formater_nombre(0), "0");
        assert_eq!(formater_nombre(42), "42");
        assert_eq!(formater_nombre(1862), "1 862");
        assert_eq!(formater_nombre(1_995_165_736_960 / (1 << 30)), "1 858");
    }

    #[test]
    fn le_nom_du_poste_garde_deux_composants() {
        assert_eq!(
            nom_poste("/Users/quentin/work/clever-ai-code-gen/integration"),
            "clever-ai-code-gen/integration"
        );
        assert_eq!(nom_poste("/x/p/target"), "p/target");
        assert_eq!(nom_poste("target"), "target");
    }
}
