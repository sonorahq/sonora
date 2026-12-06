use gpui::SharedString;
use i18n::t;

use crate::shared::hero::release_date_label;

/// A day spelled out the way release dates are, from a Unix time. No time gives no text.
pub(crate) fn stamp(seconds: Option<i64>) -> SharedString {
    seconds
        .and_then(|seconds| jiff::Timestamp::new(seconds, 0).ok())
        .and_then(|stamp| music::ReleaseDate::parse(&stamp.strftime("%Y-%m-%d").to_string()))
        .map(release_date_label)
        .unwrap_or_default()
}

/// How long ago a Unix time was, in minutes up to an hour, then by day and clock time.
pub(crate) fn relative_stamp(seconds: Option<i64>) -> SharedString {
    let Some(stamp) = seconds.and_then(|seconds| jiff::Timestamp::new(seconds, 0).ok()) else {
        return SharedString::default();
    };
    let zone = jiff::tz::TimeZone::system();
    let now = jiff::Timestamp::now();
    let played = stamp.to_zoned_datetime(zone.clone());
    let today = now.to_zoned_datetime(zone).date();
    let minutes = (now.as_second() - stamp.as_second()) / 60;
    let time = played.strftime("%H:%M").to_string();

    match (minutes, played.date()) {
        (..=0, _) => t!("date-just-now"),
        (1, _) => t!("date-minute-ago"),
        (..=59, _) => t!("date-minutes-ago", count = minutes),
        (_, day) if day == today => t!("date-today", time = &time),
        (_, day) if today.yesterday().is_ok_and(|past| past == day) => {
            t!("date-yesterday", time = &time)
        }
        _ => {
            let stamp = played.strftime("%Y-%m-%d").to_string();
            let date =
                music::ReleaseDate::parse(&stamp).map_or_else(|| stamp.into(), release_date_label);
            t!("date-time", date = &date, time = &time)
        }
    }
}

/// A count with its thousands grouped by the locale's separator.
pub(crate) fn count(value: u64) -> SharedString {
    let group = t!("number-group");
    let digits = value.to_string();
    let first = match digits.len() % 3 {
        0 => 3,
        remainder => remainder,
    };
    let mut grouped = digits[..first].to_owned();
    for chunk in digits.as_bytes()[first..].chunks(3) {
        grouped.push_str(&group);
        grouped.push_str(std::str::from_utf8(chunk).unwrap_or_default());
    }
    SharedString::from(grouped)
}

#[cfg(test)]
mod tests {
    use super::count;

    #[test]
    fn groups_count() {
        assert_eq!(count(999), "999");
        assert_eq!(count(1_234), "1,234");
        assert_eq!(count(12_345_678), "12,345,678");
    }
}
