/// Formats a duration in seconds: "45 min", "2 h 10", "3 d 4 h".
pub fn format_duration(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    match (days, hours, minutes) {
        (0, 0, 0) => "0 min".into(),
        (0, 0, minutes) => format!("{minutes} min"),
        (0, hours, minutes) if minutes > 0 => format!("{hours} h {minutes}"),
        (0, hours, _) => format!("{hours} h"),
        (days, hours, _) if hours > 0 => format!("{days} d {hours} h"),
        (days, _, _) => format!("{days} d"),
    }
}

/// Parses a duration argument: "4h" → 14 400, "30min" → 1 800, "2d" → 172 800.
pub fn parse_duration(text: &str) -> Option<u64> {
    let (body, factor) = text
        .strip_suffix("min")
        .map(|body| (body, 60))
        .or_else(|| text.strip_suffix('h').map(|body| (body, 3_600)))
        .or_else(|| text.strip_suffix('d').map(|body| (body, 86_400)))?;
    body.parse::<u64>().ok().map(|n| n * factor)
}

/// Groups digits by three with a space: 1862 → "1 862".
pub fn format_number(n: u64) -> String {
    let text = n.to_string();
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i > 0 && (text.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// Short name of an item: its last two path components.
/// "/Users/ada/src/api/integration" → "api/integration".
pub fn item_name(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    parts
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
    fn numbers_are_grouped_by_three_with_a_space() {
        assert_eq!(format_number(0), "0");
        assert_eq!(format_number(42), "42");
        assert_eq!(format_number(1862), "1 862");
        assert_eq!(format_number(1_995_165_736_960 / (1 << 30)), "1 858");
    }

    #[test]
    fn an_item_name_keeps_two_path_components() {
        assert_eq!(
            item_name("/Users/ada/src/api/integration"),
            "api/integration"
        );
        assert_eq!(item_name("/x/p/target"), "p/target");
        assert_eq!(item_name("target"), "target");
    }

    #[test]
    fn a_duration_of_several_days_uses_d() {
        assert_eq!(format_duration(3 * 86_400 + 4 * 3_600), "3 d 4 h");
        assert_eq!(format_duration(2 * 86_400), "2 d");
        assert_eq!(parse_duration("2d"), Some(172_800));
    }
}
