use time::OffsetDateTime;

const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
const STEP: f64 = 1024.0;
const REPLACEMENT: char = '_';
const FORBIDDEN: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

pub fn human_size(bytes: i64) -> String {
    let bytes = bytes.max(0);
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= STEP && unit + 1 < UNITS.len() {
        value /= STEP;
        unit += 1;
    }
    let label = UNITS.get(unit).copied().unwrap_or("B");
    if unit == 0 {
        format!("{bytes} {label}")
    } else {
        format!("{value:.1} {label}")
    }
}

pub fn short_date(time: OffsetDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        time.year(),
        u8::from(time.month()),
        time.day(),
        time.hour(),
        time.minute()
    )
}

pub fn conflicts_title(count: usize, location: &str) -> String {
    match count {
        1 => format!("1 file already exists in {location}"),
        _ => format!("{count} files already exist in {location}"),
    }
}

pub fn sanitize_component(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|character| {
            if character.is_control() || FORBIDDEN.contains(&character) {
                REPLACEMENT
            } else {
                character
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        REPLACEMENT.to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn sanitize_replaces_forbidden_characters() {
        assert_eq!(sanitize_component("a/b:c?.txt"), "a_b_c_.txt");
    }

    #[test]
    fn sanitize_maps_dot_names() {
        let names: Vec<_> = ["", ".", ".."]
            .into_iter()
            .map(sanitize_component)
            .collect();
        assert_eq!(names, ["_", "_", "_"]);
    }

    #[test]
    fn sanitize_keeps_ordinary_names() {
        assert_eq!(sanitize_component("Führerschein.pdf"), "Führerschein.pdf");
    }

    #[test]
    fn small_sizes_are_shown_in_bytes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
    }

    #[test]
    fn larger_sizes_use_binary_units_with_one_decimal() {
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn negative_sizes_clamp_to_zero() {
        assert_eq!(human_size(-5), "0 B");
    }

    #[test]
    fn dates_are_zero_padded() {
        assert_eq!(
            short_date(datetime!(2026-03-04 05:06 UTC)),
            "2026-03-04 05:06"
        );
    }

    #[test]
    fn conflict_titles_agree_with_the_count() {
        assert_eq!(
            conflicts_title(1, "“Photos”"),
            "1 file already exists in “Photos”"
        );
        assert_eq!(
            conflicts_title(3, "Lost & Found"),
            "3 files already exist in Lost & Found"
        );
    }
}
