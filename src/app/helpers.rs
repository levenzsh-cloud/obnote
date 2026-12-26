//! AppView: helpers (split from main.rs, mechanical move).

/// (line, column-in-chars) of a byte offset.

pub(crate) fn line_col_of(text: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(text.len());
    let mut line = 0;
    let mut line_start = 0;
    for (i, ch) in text.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            line_start = i + 1;
        }
    }
    (line, text[line_start..offset].chars().count())
}

/// Byte offset of (line, column-in-chars), clamped to the text.
pub(crate) fn offset_of_line_col(text: &str, line: usize, col: usize) -> usize {
    let mut cur = 0;
    let mut start = 0;
    for (i, ch) in text.char_indices() {
        if cur == line {
            break;
        }
        if ch == '\n' {
            cur += 1;
            start = i + 1;
        }
    }
    if cur < line {
        return text.len();
    }
    let line_text = &text[start..];
    let line_end = line_text.find('\n').unwrap_or(line_text.len());
    let mut offset = start;
    for ch in line_text[..line_end].chars().take(col) {
        offset += ch.len_utf8();
    }
    offset.min(start + line_end)
}

/// Local UTC offset in seconds. Pure std has no tz database; use
/// the TZ environment when it is a plain POSIX offset form, else
/// fall back to the system `date +%z` once per call site cache is
/// overkill — schedules check 1/s, so cache in a static.
/// "MM-DD HH:MM" in local time (fixed offset, no tz database).
pub(crate) fn format_unix_local(unix_secs: i64) -> String {
    let local = unix_secs + local_tz_offset_secs(unix_secs);
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let _year = if m <= 2 { y + 1 } else { y };
    format!(
        "{:02}-{:02} {:02}:{:02}",
        m,
        d,
        secs / 3600,
        (secs % 3600) / 60
    )
}

pub(crate) fn local_tz_offset_secs(_now_unix: i64) -> i64 {
    use std::sync::OnceLock;
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        // `date +%z` prints +HHMM / -HHMM in local time.
        let out = std::process::Command::new("date")
            .arg("+%z")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .unwrap_or_default();
        let out = out.trim();
        if out.len() == 5 {
            let sign = if out.starts_with('-') { -1 } else { 1 };
            let hours: i64 = out[1..3].parse().unwrap_or(0);
            let mins: i64 = out[3..5].parse().unwrap_or(0);
            return sign * (hours * 3600 + mins * 60);
        }
        0
    })
}
