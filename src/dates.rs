//! Days typed by hand, like "Dec 1", "1.12.2026" or "yesterday", for the
//! stretches of time you pick yourself in /stats.

use chrono::{Datelike, NaiveDate};

/// Month names by their first three letters, in English and Romanian.
const MONTHS: [(&str, u32); 17] = [
    ("jan", 1),
    ("ian", 1),
    ("feb", 2),
    ("mar", 3),
    ("apr", 4),
    ("may", 5),
    ("mai", 5),
    ("jun", 6),
    ("iun", 6),
    ("jul", 7),
    ("iul", 7),
    ("aug", 8),
    ("sep", 9),
    ("oct", 10),
    ("nov", 11),
    ("noi", 11),
    ("dec", 12),
];

fn month(word: &str) -> Option<u32> {
    MONTHS
        .iter()
        .find(|(start, _)| word.starts_with(start))
        .map(|(_, month)| *month)
}

/// "7", or "7th".
fn number(word: &str) -> Option<u32> {
    word.trim_end_matches(char::is_alphabetic).parse().ok()
}

fn year(word: &str) -> Option<i32> {
    let year: i32 = word.parse().ok()?;
    Some(if year < 100 { 2000 + year } else { year })
}

/// Reads a day. Numbers go day first ("1.12" is December 1st), unless the
/// year leads ("2026-12-01"). Without a year it's the last such day.
pub fn parse_day(input: &str, today: NaiveDate) -> Option<NaiveDate> {
    let input = input.trim().to_lowercase();
    match input.as_str() {
        "today" | "azi" => return Some(today),
        "yesterday" | "ieri" => return today.pred_opt(),
        _ => {}
    }
    let parts: Vec<&str> = input
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    let (day, month, year) = match parts[..] {
        [y, m, d] if y.len() == 4 && y.parse::<i32>().is_ok() => {
            (number(d)?, month(m).or_else(|| number(m))?, Some(year(y)?))
        }
        [a, b, ref rest @ ..] if rest.len() <= 1 => {
            let year = match rest {
                [y] => Some(year(y)?),
                _ => None,
            };
            match (month(a), month(b)) {
                (Some(m), _) => (number(b)?, m, year),
                (None, Some(m)) => (number(a)?, m, year),
                (None, None) => (number(a)?, number(b)?, year),
            }
        }
        _ => return None,
    };
    match year {
        Some(year) => NaiveDate::from_ymd_opt(year, month, day),
        None => (0..=4)
            .filter_map(|back| NaiveDate::from_ymd_opt(today.year() - back, month, day))
            .find(|found| *found <= today),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_days_the_way_people_write_them() {
        let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d);
        let today = d(2026, 12, 23).unwrap();
        for (typed, day) in [
            ("2026-12-01", d(2026, 12, 1)),
            ("1.12.2026", d(2026, 12, 1)),
            ("01/12/26", d(2026, 12, 1)),
            ("1.12", d(2026, 12, 1)),
            ("Dec 1", d(2026, 12, 1)),
            ("December 1st, 2025", d(2025, 12, 1)),
            ("1 decembrie", d(2026, 12, 1)),
            ("24 noiembrie 2026", d(2026, 11, 24)),
            // Not there yet this year, so it's last year's.
            ("24 dec", d(2025, 12, 24)),
            // The last leap day.
            ("feb 29", d(2024, 2, 29)),
            ("today", Some(today)),
            ("Yesterday", d(2026, 12, 22)),
            ("31.2.2026", None),
            ("december 2026", None),
            ("soon", None),
            ("", None),
        ] {
            assert_eq!(parse_day(typed, today), day, "{typed}");
        }
    }
}
