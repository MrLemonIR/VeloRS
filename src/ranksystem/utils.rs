use std::time::{SystemTime, UNIX_EPOCH};

pub const SECONDS_PER_YEAR: i64 = 31_540_000;
pub const SECONDS_PER_MONTH: i64 = 2_628_000;
pub const SECONDS_PER_WEEK: i64 = 604_800;
pub const SECONDS_PER_DAY: i64 = 86_400;
pub const SECONDS_PER_HOUR: i64 = 3_600;
pub const SECONDS_PER_MINUTE: i64 = 60;

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn get_time(seconds: i64) -> [i64; 6] {
    let seconds = seconds.max(0);
    let years = seconds / SECONDS_PER_YEAR;
    let month_rem = seconds % SECONDS_PER_YEAR;
    let months = month_rem / SECONDS_PER_MONTH;
    let day_rem = month_rem % SECONDS_PER_MONTH;
    let days = day_rem / SECONDS_PER_DAY;
    let hour_rem = day_rem % SECONDS_PER_DAY;
    let hours = hour_rem / SECONDS_PER_HOUR;
    let minute_rem = hour_rem % SECONDS_PER_HOUR;
    let minutes = minute_rem / SECONDS_PER_MINUTE;
    let secs = minute_rem % SECONDS_PER_MINUTE;
    [years, months, days, hours, minutes, secs]
}

pub fn time_text(seconds: i64) -> String {
    let labels = ["years", "months", "days", "hours", "minutes", "seconds"];
    let parts = get_time(seconds);
    let mut out: Vec<String> = Vec::new();
    for (i, value) in parts.iter().enumerate() {
        if *value != 0 || i == 5 {
            out.push(format!("{} {}", value, labels[i]));
        }
    }
    out.join(", ")
}

pub fn parse_duration(duration: &str) -> Option<i64> {
    let units: [(&str, i64); 6] = [
        ("y", SECONDS_PER_YEAR),
        ("M", SECONDS_PER_MONTH),
        ("w", SECONDS_PER_WEEK),
        ("d", SECONDS_PER_DAY),
        ("h", SECONDS_PER_HOUR),
        ("m", SECONDS_PER_MINUTE),
    ];
    let text = duration.trim();
    if text.is_empty() {
        return Some(unix_now());
    }
    let mut total: i64 = 0;
    let bytes: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == start || i >= bytes.len() {
            return None;
        }
        let number: i64 = bytes[start..i]
            .iter()
            .collect::<String>()
            .parse()
            .ok()?;
        let ch = bytes[i];
        let matched = units.iter().find(|(u, _)| {
            u.chars().next() == Some(ch) && u.len() == 1
        });
        let (_, secs) = matched?;
        i += 1;
        total = total.checked_add(number.checked_mul(*secs)?)?;
    }
    Some(unix_now().checked_add(total)?)
}
