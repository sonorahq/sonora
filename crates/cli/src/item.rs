use std::path::{self, PathBuf};

const FILE_URI: &str = "file://";

/// Whether a launch argument is an address rather than a path, so one no provider reads is
/// never tried as a file. Sonora's own scheme is case-insensitive and has no `//` when bare.
pub fn is_address(item: &str) -> bool {
    file_uri_body(item).is_none()
        && (item.contains("://")
            || item.starts_with("spotify:")
            || item
                .get(.."sonora:".len())
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("sonora:")))
}

/// An item as the running Sonora should read it. A path is made absolute against this
/// process's folder, since the running one sits in another; an address is left alone.
pub fn anchored(item: String) -> String {
    if is_address(&item) {
        return item;
    }
    match path::absolute(local_path(&item)) {
        Ok(path) => path.to_string_lossy().into_owned(),
        Err(_) => item,
    }
}

/// A bare filesystem path, or a `file://` URI decoded back into one — the two shapes an "Open
/// With" launch or drop hands us across platforms.
pub fn local_path(arg: &str) -> PathBuf {
    match file_uri_body(arg) {
        Some(rest) => PathBuf::from(file_uri_path(rest)),
        None => PathBuf::from(arg),
    }
}

fn file_uri_body(item: &str) -> Option<&str> {
    let (scheme, body) = item.split_at_checked(FILE_URI.len())?;
    scheme.eq_ignore_ascii_case(FILE_URI).then_some(body)
}

/// A `file://` URI body turned into a filesystem path. Windows `file:///C:/…`
/// keeps a slash in front of the drive, which is not a path the OS will open.
fn file_uri_path(rest: &str) -> String {
    let path = match rest.split_once('/') {
        Some((host, _)) if host.eq_ignore_ascii_case("localhost") => &rest[host.len()..],
        None if rest.eq_ignore_ascii_case("localhost") => "",
        _ => rest,
    };
    let decoded = percent_decode(path);
    #[cfg(windows)]
    {
        if let Some(drive) = decoded.strip_prefix('/')
            && drive
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
            && drive.as_bytes().get(1) == Some(&b':')
        {
            return drive.to_owned();
        }
    }
    decoded
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_sonora_link_is_an_address() {
        assert!(is_address("sonora:"));
        assert!(is_address("SONORA:"));
        assert!(is_address("sonora://"));
        assert!(!is_address("/music/sonora:"));
    }

    #[test]
    fn only_the_full_localhost_authority_is_removed() {
        assert_eq!(
            local_path("file://LocalHost/music/a%20b.flac"),
            PathBuf::from("/music/a b.flac")
        );
        assert_eq!(
            local_path("file://localhost-music/a.flac"),
            PathBuf::from("localhost-music/a.flac")
        );
        for uri in ["file://localhost", "FiLe://LocalHost", "FILE://LOCALHOST"] {
            assert_eq!(local_path(uri), PathBuf::new());
            assert!(path::absolute(local_path(uri)).is_err());
        }
        assert_eq!(local_path("file://music"), PathBuf::from("music"));
        assert_eq!(
            local_path("file://%6cocalhost/music/a%2520b.flac"),
            PathBuf::from("localhost/music/a%20b.flac")
        );
    }

    #[test]
    fn a_percent_before_a_multibyte_letter_stays_in_the_path() {
        assert_eq!(percent_decode("%가나"), "%가나");
        assert_eq!(percent_decode("%a가"), "%a가");
        assert_eq!(percent_decode("a%20b%EA%B0%80"), "a b가");
    }
}
