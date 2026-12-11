//! Search: the query typed into the toolbar field, read as tokens that must all match.
//!
//! "harbour 2026 ★4 a7 iii" = the word harbour (file name, caption, keywords, camera, lens)
//! AND taken in 2026 AND rated 4 or more AND shot on an a7 III. It runs over the library the
//! app already holds, so it answers as you type.

use crate::library::Item;
use chrono::{Datelike, Duration, NaiveDate};

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    /// Matches text: file name, caption, keywords, camera, lens.
    Word(String),
    /// Taken on a day in [from, to].
    Dates { from: NaiveDate, to: NaiveDate, label: String },
    /// Any year, this month ("august" = every August).
    Month(u32),
    MinRating(i32),
    Favorite,
    Edited,
    Kind(&'static str),
    /// Camera model, by its marketing name ("a7 iii" → ILCE-7M3).
    Camera { model: &'static str, label: &'static str },
}

const MONTHS: [&str; 12] = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];

/// Marketing names for the bodies' EXIF models (lower case, spaces allowed in the query).
const CAMERAS: [(&str, &str, &str); 13] = [
    ("a7 iii", "ilce-7m3", "a7 III"),
    ("a7 ii", "ilce-7m2", "a7 II"),
    ("a7ii", "ilce-7m2", "a7 II"),
    ("a5000", "ilce-5000", "a5000"),
    ("a7iii", "ilce-7m3", "a7 III"),
    ("a7 iv", "ilce-7m4", "a7 IV"),
    ("a7iv", "ilce-7m4", "a7 IV"),
    ("a7r iii", "ilce-7rm3", "a7R III"),
    ("a7c", "ilce-7c", "a7C"),
    ("a6400", "ilce-6400", "a6400"),
    ("a6000", "ilce-6000", "a6000"),
    ("zv-e10", "zv-e10", "ZV-E10"),
    ("iphone", "iphone", "iPhone"),
];

pub fn parse(q: &str, today: NaiveDate) -> Vec<Token> {
    let mut out = Vec::new();
    let lower = q.to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        let next = words.get(i + 1).copied();
        // Two-word tokens first.
        if let Some(n) = next {
            let pair = format!("{w} {n}");
            if let Some(t) = two_words(&pair, today) {
                out.push(t);
                i += 2;
                continue;
            }
        }
        out.push(one_word(w, today));
        i += 1;
    }
    out
}

fn two_words(pair: &str, today: NaiveDate) -> Option<Token> {
    if let Some((_, model, label)) = CAMERAS.iter().find(|c| c.0 == pair) {
        return Some(Token::Camera { model, label });
    }
    let monday = today - Duration::days(today.weekday().num_days_from_monday() as i64);
    let first = today.with_day(1)?;
    let prev_month_end = first - Duration::days(1);
    let r = |from: NaiveDate, to: NaiveDate, label: &str| Some(Token::Dates { from, to, label: label.into() });
    match pair {
        "this week" => r(monday, today, "This Week"),
        "last week" => r(monday - Duration::days(7), monday - Duration::days(1), "Last Week"),
        "this month" => r(first, today, "This Month"),
        "last month" => r(prev_month_end.with_day(1)?, prev_month_end, "Last Month"),
        "this year" => r(NaiveDate::from_ymd_opt(today.year(), 1, 1)?, today, "This Year"),
        "last year" => {
            let y = today.year() - 1;
            r(NaiveDate::from_ymd_opt(y, 1, 1)?, NaiveDate::from_ymd_opt(y, 12, 31)?, "Last Year")
        }
        _ => {
            // "august 2026"
            let (a, b) = pair.split_once(' ')?;
            let m = month(a)?;
            let y: i32 = b.parse().ok().filter(|y| (1900..2200).contains(y))?;
            let from = NaiveDate::from_ymd_opt(y, m, 1)?;
            let to = NaiveDate::from_ymd_opt(if m == 12 { y + 1 } else { y }, if m == 12 { 1 } else { m + 1 }, 1)? - Duration::days(1);
            Some(Token::Dates { from, to, label: format!("{} {y}", title(MONTHS[m as usize - 1])) })
        }
    }
}

fn one_word(w: &str, today: NaiveDate) -> Token {
    if let Some(t) = CAMERAS.iter().find(|c| c.0 == w).map(|(_, model, label)| Token::Camera { model, label }) {
        return t;
    }
    match w {
        "today" => return Token::Dates { from: today, to: today, label: "Today".into() },
        "yesterday" => {
            let d = today - Duration::days(1);
            return Token::Dates { from: d, to: d, label: "Yesterday".into() };
        }
        "fav" | "favs" | "favourite" | "favourites" | "favorite" | "favorites" | "♥" => return Token::Favorite,
        "edited" => return Token::Edited,
        "video" | "videos" => return Token::Kind("video"),
        "raw" | "raws" => return Token::Kind("raw"),
        "screenshot" | "screenshots" => return Token::Kind("screenshot"),
        _ => {}
    }
    if let Some(r) = rating(w) {
        return Token::MinRating(r);
    }
    if let Some(m) = month(w) {
        return Token::Month(m);
    }
    if let Ok(y) = w.parse::<i32>() {
        if (1900..2200).contains(&y) {
            if let (Some(from), Some(to)) = (NaiveDate::from_ymd_opt(y, 1, 1), NaiveDate::from_ymd_opt(y, 12, 31)) {
                return Token::Dates { from, to, label: y.to_string() };
            }
        }
    }
    Token::Word(w.to_string())
}

/// "★4", "4★", "4*", "*4", "★★★★".
fn rating(w: &str) -> Option<i32> {
    let stars = w.chars().filter(|c| *c == '★' || *c == '*').count();
    let digits: String = w.chars().filter(|c| c.is_ascii_digit()).collect();
    let rest = w.chars().any(|c| !(c == '★' || c == '*' || c.is_ascii_digit()));
    if stars == 0 || rest {
        return None;
    }
    let n = if digits.is_empty() { stars as i32 } else { digits.parse().ok()? };
    (1..=5).contains(&n).then_some(n)
}

fn month(w: &str) -> Option<u32> {
    if w.len() < 3 {
        return None;
    }
    MONTHS.iter().position(|m| m.starts_with(w)).map(|i| i as u32 + 1)
}

fn title(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn date_of(it: &Item) -> Option<NaiveDate> {
    let d = it.capture_dt.as_deref()?;
    NaiveDate::parse_from_str(d.get(..10)?, "%Y:%m:%d").ok()
}

pub fn matches(it: &Item, tokens: &[Token]) -> bool {
    tokens.iter().all(|t| match t {
        Token::Word(w) => {
            let hit = |s: &str| s.to_lowercase().contains(w.as_str());
            hit(&it.filename)
                || it.caption.as_deref().is_some_and(hit)
                || it.keywords.iter().any(|k| hit(k))
                || it.camera.as_deref().is_some_and(hit)
                || it.lens.as_deref().is_some_and(hit)
        }
        Token::Dates { from, to, .. } => date_of(it).is_some_and(|d| d >= *from && d <= *to),
        Token::Month(m) => date_of(it).is_some_and(|d| d.month() == *m),
        Token::MinRating(r) => it.rating >= *r,
        Token::Favorite => it.favorite,
        Token::Edited => it.has_edit,
        Token::Kind(k) => it.kind == *k,
        Token::Camera { model, .. } => it.camera.as_deref().is_some_and(|c| c.to_lowercase().contains(model)),
    })
}

/// "2026 · ★4+ · “harbour”" for the subtitle.
pub fn describe(tokens: &[Token]) -> String {
    tokens
        .iter()
        .map(|t| match t {
            Token::Word(w) => format!("“{w}”"),
            Token::Dates { label, .. } => label.clone(),
            Token::Month(m) => title(MONTHS[*m as usize - 1]),
            Token::MinRating(r) => format!("{}+", "★".repeat(*r as usize)),
            Token::Favorite => "Favourites".into(),
            Token::Edited => "Edited".into(),
            Token::Kind(k) => match *k {
                "video" => "Videos",
                "raw" => "RAW",
                _ => "Screenshots",
            }
            .into(),
            Token::Camera { label, .. } => label.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn tokens() {
        let today = d(2026, 12, 11); // a Friday
        let t = parse("Harbour 2026 ★4 a7 iii", today);
        assert_eq!(t[0], Token::Word("harbour".into()));
        assert!(matches!(t[1], Token::Dates { from, .. } if from == d(2026, 1, 1)));
        assert_eq!(t[2], Token::MinRating(4));
        assert!(matches!(t[3], Token::Camera { model: "ilce-7m3", .. }));
        assert_eq!(parse("aug", today), vec![Token::Month(8)]);
        assert!(matches!(&parse("august 2025", today)[0], Token::Dates { from, to, .. } if *from == d(2025, 8, 1) && *to == d(2025, 8, 31)));
        assert!(matches!(&parse("last week", today)[0], Token::Dates { from, to, .. } if *from == d(2026, 11, 30) && *to == d(2026, 12, 6)));
        assert_eq!(parse("3*", today), vec![Token::MinRating(3)]);
        assert_eq!(parse("**", today), vec![Token::MinRating(2)]);
        assert_eq!(parse("ma", today), vec![Token::Word("ma".into())]);
        assert_eq!(describe(&parse("fav 4★ boats", today)), "Favourites · ★★★★+ · “boats”");
    }

    #[test]
    fn matching() {
        let mut it: Item = serde_json::from_str(r#"{"id":"a","filename":"DSC1.ARW","capture_dt":"2026:08:14 18:30:00","camera":"ILCE-7M3","rating":4}"#).unwrap();
        it.keywords = vec!["Boats".into()];
        let today = d(2026, 12, 11);
        assert!(matches(&it, &parse("boat august a7iii ★3", today)));
        assert!(!matches(&it, &parse("boat july", today)));
        assert!(!matches(&it, &parse("★5", today)));
        assert!(matches(&it, &parse("dsc1", today)));
    }
}
