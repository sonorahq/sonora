//! Decryption of Deezer's `BF_CBC_STRIPE` audio: the stream is split into 2048-byte blocks
//! and only every third block (0, 3, 6, …) is encrypted with Blowfish CBC, the cipher reset
//! per block against a fixed IV. The per-track key derives from the track id and a master
//! secret extracted at runtime from Deezer's own web player bundle.

use anyhow::{Context as _, Result, bail};
use blowfish::Blowfish;
use blowfish::cipher::{BlockModeDecrypt, InnerIvInit, KeyInit, block_padding::NoPadding};
use md5::{Digest, Md5};

/// Deezer's encryption block size.
pub const BLOCK: usize = 2048;

/// Every third block is encrypted.
const STRIPE: usize = 3;

/// The fixed IV of the BF_CBC_STRIPE scheme.
const IV: [u8; 8] = [0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07];

/// A page of the web player; the script bundle it names carries the master secret.
const WEB_PLAYER: &str = "https://www.deezer.com/en/channels/explore/";

/// The MD5 a correctly reassembled master secret hashes to.
const SECRET_MD5: &str = "7ebf40da848f4a0fb3cc56ddbe6c2d09";

/// The last secret the extraction above produced, kept so a bundle redesign degrades to a
/// warning instead of killing playback.
pub(crate) const FALLBACK: Secret = *b"g4el58wc0zvf9na1";

/// The 16-byte master secret shared by every track.
pub type Secret = [u8; 16];

/// Derives the Blowfish key of one track: the two halves of the MD5 hex of the track id,
/// XORed against each other and against the master secret.
pub fn track_key(track_id: &str, secret: &Secret) -> Secret {
    let hash: String = Md5::digest(track_id.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let hash = hash.as_bytes();
    let mut key = [0u8; 16];
    for i in 0..16 {
        key[i] = hash[i] ^ hash[i + 16] ^ secret[i];
    }
    key
}

/// One track's Blowfish, keyed once so the key schedule is not rebuilt for every stripe.
/// Each encrypted block still starts its CBC chain afresh from the fixed IV.
pub struct Cipher {
    blowfish: Blowfish,
}

impl Cipher {
    pub fn new(key: &Secret) -> Self {
        let blowfish =
            Blowfish::new_from_slice(key).expect("a 16-byte key is within blowfish's range");
        Self { blowfish }
    }

    /// Decrypts one block in place if its index lands on an encrypted stripe. Partial blocks
    /// (only possible at the very end of a track) arrive unencrypted.
    pub fn decrypt_block(&self, block: &mut [u8], index: u64) {
        if !index.is_multiple_of(STRIPE as u64) || block.len() < BLOCK {
            return;
        }
        let decryptor =
            cbc::Decryptor::<Blowfish>::inner_iv_init(self.blowfish.clone(), &IV.into());
        if let Err(error) = decryptor.decrypt_padded::<NoPadding>(block) {
            log::warn!("deezer: cannot decrypt block {index}: {error}");
        }
    }
}

/// The body of a Deezer track: every complete stripe decrypted as it lands, so what the
/// buffer holds is always in the clear.
///
/// A partial block is kept back until the rest of it arrives, because only whole blocks are
/// encrypted, and whatever is left at the end of the track is appended as it is. Stripes count
/// from the start of the file, so a body fed a download that starts part way has to know where.
pub struct Striped {
    cipher: Cipher,
    /// The tail of the last chunk, short of a whole block.
    pending: Vec<u8>,
    /// The index in the file of the next whole block, which is what decides an encrypted
    /// stripe.
    blocks: u64,
}

impl Striped {
    pub fn new(key: &Secret) -> Self {
        Self::at(key, 0)
    }

    /// A body for a download that starts at byte `start` of the file. The byte has to fall on a
    /// block boundary, since a block is only decrypted whole.
    pub fn at(key: &Secret, start: u64) -> Self {
        debug_assert!(
            start.is_multiple_of(BLOCK as u64),
            "a striped download starts on a block boundary"
        );
        Self {
            cipher: Cipher::new(key),
            pending: Vec::with_capacity(BLOCK),
            blocks: start / BLOCK as u64,
        }
    }

    /// Decrypts the whole blocks of `blocks` in place, counting each against the file.
    fn decrypt(&mut self, blocks: &mut [u8]) {
        for block in blocks.as_chunks_mut::<BLOCK>().0 {
            self.cipher.decrypt_block(block, self.blocks);
            self.blocks += 1;
        }
    }
}

impl sound::stream::Body for Striped {
    /// Copies the whole blocks of a chunk straight to `out` and decrypts them there, so the
    /// bytes are copied once. Only the block a chunk boundary splits waits in `pending`.
    fn feed(&mut self, mut chunk: &[u8], out: &mut Vec<u8>) {
        if !self.pending.is_empty() {
            let taken = (BLOCK - self.pending.len()).min(chunk.len());
            self.pending.extend_from_slice(&chunk[..taken]);
            chunk = &chunk[taken..];
            if self.pending.len() < BLOCK {
                return;
            }
            let start = out.len();
            out.extend_from_slice(&self.pending);
            self.pending.clear();
            self.decrypt(&mut out[start..]);
        }
        let whole = chunk.len() - chunk.len() % BLOCK;
        let start = out.len();
        out.extend_from_slice(&chunk[..whole]);
        self.decrypt(&mut out[start..]);
        self.pending.extend_from_slice(&chunk[whole..]);
    }

    fn flush(&mut self, out: &mut Vec<u8>) {
        // The tail is a partial block, and partial blocks are never encrypted.
        out.extend_from_slice(&self.pending);
        self.pending.clear();
    }

    fn confidential(&self) -> bool {
        true
    }
}

/// Fetches the master secret from the web player's script bundle: two URL-encoded 8-byte hex
/// arrays, reversed and interleaved, validated against a known MD5. Falls back to the last
/// known value when the bundle no longer matches the extraction, so a bundle redesign
/// degrades to a warning instead of killing playback.
pub async fn secret(http: &reqwest::Client) -> Secret {
    match fetch_secret(http).await {
        Ok(secret) => secret,
        Err(error) => {
            log::warn!(
                "deezer: cannot extract the stream secret ({error:#}); using the last known one"
            );
            FALLBACK
        }
    }
}

async fn fetch_secret(http: &reqwest::Client) -> Result<Secret> {
    let html = http
        .get(WEB_PLAYER)
        .send()
        .await
        .context("cannot reach the deezer web player")?
        .error_for_status()
        .context("the deezer web player refused the visit")?
        .text()
        .await
        .context("cannot read the deezer web player page")?;

    let bundle = find_bundle(&html).context("the web player names no script bundle")?;
    let source = http
        .get(bundle.as_str())
        .send()
        .await
        .context("cannot fetch the web player bundle")?
        .error_for_status()
        .context("the web player bundle refused the visit")?
        .text()
        .await
        .context("cannot read the web player bundle")?;

    let first = find_half(&source, 0x61, 0x67).context("the bundle holds no first key half")?;
    let second = find_half(&source, 0x31, 0x34).context("the bundle holds no second key half")?;

    let mut secret = [0u8; 16];
    for i in 0..8 {
        secret[i * 2] = first[i];
        secret[i * 2 + 1] = second[i];
    }
    let hash: String = Md5::digest(secret)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if hash != SECRET_MD5 {
        bail!("the extracted stream secret fails validation ({hash})");
    }
    Ok(secret)
}

/// The `app-web` script url in the player page, without pulling in a regex engine.
fn find_bundle(html: &str) -> Option<String> {
    let mut rest = html;
    while let Some(at) = rest.find("app-web") {
        // walk back to the start of the url
        let head = &rest[..at];
        let Some(from) = head.rfind("https://") else {
            rest = &rest[at + 7..];
            continue;
        };
        let tail = &rest[from..];
        let Some(end) = tail.find('"') else {
            rest = &rest[at + 7..];
            continue;
        };
        let url = &tail[..end];
        if url.ends_with(".js") {
            return Some(url.to_owned());
        }
        rest = &rest[at + 7..];
    }
    None
}

/// One 8-byte half of the secret, found in the bundle as a URL-encoded hex array that starts
/// with `first` and ends with `last`: `0x61%2C…%2C0x67`. Returned reversed.
fn find_half(source: &str, first: u8, last: u8) -> Option<[u8; 8]> {
    let needle = format!("0x{first:02x}%2C");
    let terminator = format!("0x{last:02x}");
    let mut rest = source;
    while let Some(at) = rest.find(&needle) {
        let candidate = &rest[at..];
        let bytes = parse_half(candidate, &terminator);
        rest = &rest[at + needle.len()..];
        if let Some(bytes) = bytes {
            return Some(bytes);
        }
    }
    None
}

/// Parses `0xNN%2C…` up to and including `terminator` into 8 reversed bytes. None when the
/// window is not exactly 8 bytes.
fn parse_half(candidate: &str, terminator: &str) -> Option<[u8; 8]> {
    let end = candidate.find(terminator)? + terminator.len();
    if end > 8 * "0xNN%2C".len() {
        return None;
    }
    let mut bytes = Vec::with_capacity(8);
    for part in candidate[..end].split("%2C") {
        let hex = part.strip_prefix("0x")?;
        bytes.push(u8::from_str_radix(hex, 16).ok()?);
    }
    bytes.reverse();
    <[u8; 8]>::try_from(bytes.as_slice()).ok()
}

#[cfg(test)]
mod tests {
    use blowfish::cipher::BlockModeEncrypt;
    use sound::stream::Body as _;

    use super::*;

    const KEY: Secret = *b"0123456789abcdef";

    /// Seven whole blocks and a partial one of bytes that differ from block to block.
    fn plain() -> Vec<u8> {
        (0..7 * BLOCK + 777)
            .map(|at| (at * 31 + at / BLOCK * 7) as u8)
            .collect()
    }

    /// What the CDN sends for `plain`: blocks 0, 3 and 6 encrypted, each from the fixed IV.
    fn striped(plain: &[u8]) -> Vec<u8> {
        let mut file = plain.to_vec();
        let blowfish = Blowfish::new_from_slice(&KEY).unwrap();
        for (index, block) in file.chunks_mut(BLOCK).enumerate() {
            if index % STRIPE == 0 && block.len() == BLOCK {
                cbc::Encryptor::<Blowfish>::inner_iv_init(blowfish.clone(), &IV.into())
                    .encrypt_padded::<NoPadding>(block, BLOCK)
                    .unwrap();
            }
        }
        file
    }

    /// Feeds `bytes` to `body` in uneven chunks, as a download hands them over.
    fn decrypt(mut body: Striped, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for chunk in bytes.chunks(1500) {
            body.feed(chunk, &mut out);
        }
        body.flush(&mut out);
        out
    }

    /// Feeds `bytes` to `body` cut at `sizes` in turn, with `out` cleared for every chunk the
    /// way a download's staging buffer is.
    fn decrypt_cut(mut body: Striped, bytes: &[u8], sizes: &[usize]) -> Vec<u8> {
        let (mut out, mut staged, mut rest) = (Vec::new(), Vec::new(), bytes);
        for size in sizes.iter().cycle() {
            if rest.is_empty() {
                break;
            }
            let (chunk, tail) = rest.split_at((*size).min(rest.len()));
            staged.clear();
            body.feed(chunk, &mut staged);
            out.extend_from_slice(&staged);
            rest = tail;
        }
        staged.clear();
        body.flush(&mut staged);
        out.extend_from_slice(&staged);
        out
    }

    #[test]
    fn any_chunking_decrypts_to_the_same_bytes() {
        let plain = plain();
        let file = striped(&plain);
        let mut cuts: Vec<Vec<usize>> = [
            &[1][..],
            &[7],
            &[BLOCK - 1],
            &[BLOCK],
            &[BLOCK + 1],
            &[3 * BLOCK],
            &[2 * BLOCK + 5],
            &[file.len()],
            &[0, 5, 0, BLOCK + 3],
            &[1, BLOCK - 1, BLOCK, 2 * BLOCK + 1, 3],
        ]
        .iter()
        .map(|cut| cut.to_vec())
        .collect();
        // uneven reads of up to three blocks, from a fixed seed so a failure repeats
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..200 {
            cuts.push(
                (0..16)
                    .map(|_| {
                        seed ^= seed << 13;
                        seed ^= seed >> 7;
                        seed ^= seed << 17;
                        1 + seed as usize % (3 * BLOCK)
                    })
                    .collect(),
            );
        }
        for start in [0, 1, 3, 4] {
            let from = start * BLOCK;
            for sizes in &cuts {
                let body = Striped::at(&KEY, from as u64);
                assert!(
                    decrypt_cut(body, &file[from..], sizes) == plain[from..],
                    "from block {start}, cut at {sizes:?}"
                );
            }
        }
    }

    #[test]
    fn a_download_from_any_block_decrypts_as_the_whole_file_does() {
        let plain = plain();
        let file = striped(&plain);
        for block in 0..=7 {
            let start = block * BLOCK;
            let body = Striped::at(&KEY, start as u64);
            assert_eq!(
                decrypt(body, &file[start..]),
                plain[start..],
                "from block {block}"
            );
        }
    }
}
