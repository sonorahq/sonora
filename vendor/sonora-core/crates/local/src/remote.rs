//! Whether a music folder lives on network storage, where every stat is a round trip to the
//! server and a scan that stats each file can take minutes.

use std::path::PathBuf;

/// `DRIVE_REMOTE` from `GetDriveTypeW`, which the windows crate keeps behind a much larger
/// feature.
#[cfg(windows)]
const DRIVE_REMOTE: u32 = 4;
/// Room for a volume path of up to `MAX_PATH` characters and its terminating NUL.
#[cfg(windows)]
const VOLUME_PATH: usize = 261;

/// Filesystem types that reach their files over the network, as Linux names them in
/// `/proc/self/mountinfo`. FUSE filesystems carry their program's name after `fuse.`.
#[cfg(target_os = "linux")]
const NETWORK: &[&str] = &[
    "nfs",
    "nfs4",
    "cifs",
    "smb3",
    "smbfs",
    "ncpfs",
    "afs",
    "ceph",
    "glusterfs",
    "lustre",
    "gpfs",
    "9p",
    "davfs",
    "fuse.sshfs",
    "fuse.rclone",
    "fuse.gvfsd-fuse",
    "fuse.kio-fuse",
    "fuse.smbnetfs",
    "fuse.s3fs",
    "fuse.curlftpfs",
    "fuse.glusterfs",
];

/// One mounted filesystem: where it is mounted and whether it is on network storage.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Mount {
    point: PathBuf,
    remote: bool,
}

/// Whether any of `roots`, or a filesystem mounted somewhere below one of them, is on network
/// storage. Anything that cannot be found out counts as local.
pub fn any(roots: &[PathBuf]) -> bool {
    let roots: Vec<PathBuf> = roots
        .iter()
        .map(|root| std::fs::canonicalize(root).unwrap_or_else(|_| root.clone()))
        .collect();
    let remote = platform(&roots);
    if remote {
        log::debug!("local: a music folder is on network storage, so Refresh stays quick");
    }
    remote
}

#[cfg(target_os = "linux")]
fn platform(roots: &[PathBuf]) -> bool {
    let mountinfo = match std::fs::read_to_string("/proc/self/mountinfo") {
        Ok(mountinfo) => mountinfo,
        Err(error) => {
            log::warn!("local: cannot read the mount table: {error}");
            return false;
        }
    };
    reaches_remote(&mounts(&mountinfo), roots)
}

#[cfg(target_os = "macos")]
fn platform(roots: &[PathBuf]) -> bool {
    use std::ffi::CStr;
    use std::os::unix::ffi::OsStrExt as _;

    let mut table: *mut libc::statfs = std::ptr::null_mut();
    // SAFETY: getmntinfo points `table` at a buffer it owns and returns how many entries it holds.
    let count = unsafe { libc::getmntinfo(&mut table, libc::MNT_NOWAIT) };
    let Ok(count) = usize::try_from(count) else {
        return false;
    };
    if table.is_null() {
        return false;
    }
    // SAFETY: the buffer holds `count` entries and stays valid until the next getmntinfo call.
    let table = unsafe { std::slice::from_raw_parts(table, count) };
    let mounts: Vec<Mount> = table
        .iter()
        .map(|entry| {
            // SAFETY: f_mntonname is a NUL-terminated path the kernel filled in.
            let point = unsafe { CStr::from_ptr(entry.f_mntonname.as_ptr()) };
            Mount {
                point: PathBuf::from(std::ffi::OsStr::from_bytes(point.to_bytes())),
                remote: entry.f_flags & libc::MNT_LOCAL as u32 == 0,
            }
        })
        .collect();
    reaches_remote(&mounts, roots)
}

#[cfg(windows)]
fn platform(roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| windows_remote(root))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn platform(_roots: &[PathBuf]) -> bool {
    false
}

/// Whether a folder on Windows is on a network share, either named by a UNC path or on a drive
/// letter mapped to one.
#[cfg(windows)]
fn windows_remote(root: &std::path::Path) -> bool {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};
    use windows::core::HSTRING;

    let text = root.to_string_lossy();
    if text.starts_with(r"\\?\UNC\") || (text.starts_with(r"\\") && !text.starts_with(r"\\?\")) {
        return true;
    }
    let plain = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let mut volume = [0u16; VOLUME_PATH];
    // SAFETY: both strings are valid for the call and the buffer length is passed with it.
    if unsafe { GetVolumePathNameW(&HSTRING::from(plain), &mut volume) }.is_err() {
        return false;
    }
    let end = volume
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(volume.len());
    let volume = HSTRING::from_wide(&volume[..end]);
    // SAFETY: the volume path is a valid NUL-terminated string for the call.
    unsafe { GetDriveTypeW(&volume) == DRIVE_REMOTE }
}

/// Every mount in a Linux `mountinfo` table, in the order they were mounted.
#[cfg(target_os = "linux")]
fn mounts(mountinfo: &str) -> Vec<Mount> {
    mountinfo
        .lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let point = before.split(' ').nth(4)?;
            let kind = after.split(' ').next()?;
            Some(Mount {
                point: PathBuf::from(unescape(point)),
                remote: is_network(kind),
            })
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn is_network(kind: &str) -> bool {
    NETWORK.contains(&kind)
}

/// A mount point with the octal escapes `mountinfo` writes for spaces, tabs, newlines and
/// backslashes turned back into those characters.
#[cfg(target_os = "linux")]
fn unescape(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = bytes
            .get(at + 1..at + 4)
            .filter(|_| bytes[at] == b'\\')
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        match code {
            Some(code) => {
                out.push(code);
                at += 4;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether a root sits on a remote mount or a remote mount sits below a root. The mount that
/// holds a root is the deepest one above it, and the last of several stacked on one point.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn reaches_remote(mounts: &[Mount], roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| {
        let holder = mounts
            .iter()
            .filter(|mount| root.starts_with(&mount.point))
            .max_by_key(|mount| mount.point.components().count());
        holder.is_some_and(|mount| mount.remote)
            || mounts
                .iter()
                .any(|mount| mount.remote && mount.point.starts_with(root))
    })
}
