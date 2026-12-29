use gpui::SharedString;
use i18n::t;
pub(crate) use logic::text::{fold, folded, fuzzy, holds, lapsed};

/// A count as lists of comments, likes and plays put it: in full under a thousand, else
/// shortened, as in 2.7K, with the fraction written the way the active language writes it.
pub(crate) fn short(count: u64) -> SharedString {
    let separator = i18n::language().decimal_separator();
    let tenths = |unit: u64| {
        let scaled = count * 10 / unit;
        match scaled.is_multiple_of(10) || scaled >= 100 {
            true => (scaled / 10).to_string(),
            false => format!("{}{separator}{}", scaled / 10, scaled % 10),
        }
    };
    match count {
        0..1_000 => SharedString::from(count.to_string()),
        1_000..1_000_000 => t!("comments-count-thousands", value = tenths(1_000)),
        _ => t!("comments-count-millions", value = tenths(1_000_000)),
    }
}
