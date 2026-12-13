//! The file behind the spool of a confidential body, which holds only ciphertext.
//!
//! Every byte is sealed with AES-128 in counter mode, under a key drawn for this one file that
//! never leaves the process and is wiped when the file goes. The file is unlinked like every
//! other spool, so whatever outlives the process on the disk, a page written back, a block an
//! SSD remapped, an extent a copy-on-write filesystem kept, is noise nobody holds the key to.
//!
//! Counter mode keeps the file the size of the track and lets any run of bytes be read or
//! written on its own, which is what a spool does: the decoder reads wherever it seeks, and a
//! body may write over a range in place, the way an Apple Music sample is written over with its
//! cleartext. The keystream of a byte is picked by where it is and by how many times it has been
//! written over, so no keystream ever seals two versions of a byte. One that did would leave
//! anyone who found both versions on the disk their XOR, and the first version of an Apple Music
//! sample is ciphertext anyone can download, so that XOR is the cleartext. A key of its own does
//! not prevent that; a fresh keystream for every rewrite does.
//!
//! An authenticated mode such as AES-GCM was the alternative: a tag and a nonce per page, and a
//! read or write of any byte opening and sealing its whole page. Its integrity buys nothing
//! here, since whoever can change this process's own unlinked file while it runs can change the
//! process.

use std::fs::File;
use std::io;
use std::ops::Range;
use std::sync::atomic::{Ordering, compiler_fence};

use aes::Aes128;
use aes::cipher::{InnerIvInit as _, KeyInit as _, StreamCipher as _, StreamCipherSeek as _};
use ring::rand::{SecureRandom as _, SystemRandom};

use super::{read_exact_at, write_all_at};

/// The most a write seals at once, which is what the buffer it seals into grows to.
const SCRATCH: usize = 64 * 1024;

/// AES-128 in counter mode, the whole 16-byte block counting.
type Keystream = ctr::Ctr128BE<Aes128>;

/// An unlinked file whose bytes are sealed under a key of its own. Places are where bytes sit in
/// the file, which for a ring is not where they are in the track.
pub(super) struct Sealed {
    /// Open to the spool's tests, which look at what the disk holds.
    pub(super) file: File,
    /// The key, expanded. Nothing else holds it, and it is wiped when it drops.
    cipher: Aes128,
    /// Rewrite counts of the bytes guaranteed to be on disk; `read` decodes under these.
    committed: Rewrites,
    /// Rewrite counts ever handed out for sealing; never rolled back, so a retry never reuses a
    /// keystream.
    reserved: Rewrites,
    /// One past the furthest place ever sealed. Anything written below it is a rewrite.
    touched: usize,
    /// Ranges left in an unknown state by a failed write; reading them returns an error until a
    /// later write succeeds over them.
    damaged: Vec<Range<usize>>,
    /// Where cleartext is sealed on its way into the file, kept so a write allocates nothing.
    scratch: Vec<u8>,
}

impl Sealed {
    /// Seals `file` under a key drawn from the system's random source.
    pub(super) fn new(file: File) -> io::Result<Self> {
        let mut key = aes::cipher::Key::<Aes128>::default();
        SystemRandom::new()
            .fill(key.as_mut_slice())
            .map_err(|_| io::Error::other("cannot draw a key to seal the spool"))?;
        let cipher = Aes128::new(&key);
        wipe(key.as_mut_slice());
        Ok(Self {
            file,
            cipher,
            committed: Rewrites::default(),
            reserved: Rewrites::default(),
            touched: 0,
            damaged: Vec::new(),
            scratch: Vec::new(),
        })
    }

    #[cfg(test)]
    fn with_key(file: File, key: [u8; 16]) -> Self {
        let cipher = Aes128::new(&key.into());
        Self {
            file,
            cipher,
            committed: Rewrites::default(),
            reserved: Rewrites::default(),
            touched: 0,
            damaged: Vec::new(),
            scratch: Vec::new(),
        }
    }

    /// Fills `out` with the cleartext from `place`.
    pub(super) fn read(&self, place: usize, out: &mut [u8]) -> io::Result<()> {
        let range = place..place + out.len();
        if self.is_damaged(&range) {
            return Err(io::Error::other(
                "a previous write left part of the sealed spool unreadable",
            ));
        }
        read_exact_at(&self.file, out, place as u64)?;
        apply(&self.cipher, &self.committed, place, out);
        Ok(())
    }

    /// Seals `bytes` into the file at `place`.
    pub(super) fn write(&mut self, place: usize, bytes: &[u8]) -> io::Result<()> {
        for (index, piece) in bytes.chunks(SCRATCH).enumerate() {
            let at = place + index * SCRATCH;
            let end = at + piece.len();
            // Reserve the keystream before writing so a failed attempt cannot leave it available
            // for reuse, and commit it only once the ciphertext is on disk.
            self.reserved.bump(at..end.min(self.touched));
            self.touched = self.touched.max(end);
            self.scratch.clear();
            self.scratch.extend_from_slice(piece);
            apply(&self.cipher, &self.reserved, at, &mut self.scratch);
            if let Err(error) = write_all_at(&self.file, &self.scratch, at as u64) {
                self.mark_damaged(at..end);
                return Err(error);
            }
            for (span, count) in self.reserved.spans(at..end) {
                self.committed.set(span, count);
            }
            self.clear_damaged(at..end);
        }
        Ok(())
    }

    fn is_damaged(&self, range: &Range<usize>) -> bool {
        !range.is_empty()
            && self
                .damaged
                .iter()
                .any(|bad| bad.start < range.end && range.start < bad.end)
    }

    fn mark_damaged(&mut self, range: Range<usize>) {
        if !range.is_empty() {
            self.damaged.push(range);
        }
    }

    fn clear_damaged(&mut self, range: Range<usize>) {
        if self.damaged.is_empty() || range.is_empty() {
            return;
        }
        let mut remaining = Vec::with_capacity(self.damaged.len());
        for bad in self.damaged.drain(..) {
            if range.end <= bad.start || range.start >= bad.end {
                remaining.push(bad);
            } else {
                if bad.start < range.start {
                    remaining.push(bad.start..range.start);
                }
                if range.end < bad.end {
                    remaining.push(range.end..bad.end);
                }
            }
        }
        self.damaged = remaining;
    }
}

/// How many times each byte of a sealed file has been written over, as runs: from the place of
/// each mark up to the next, every byte has been written over that mark's count of times, and
/// nothing before the first mark ever has. Neighbouring marks never share a count.
///
/// Rewrites come a range at a time, mostly in order and mostly once, so a whole track of them
/// comes to a few marks per fragment rather than one per byte or per page.
#[derive(Default)]
struct Rewrites(Vec<(usize, u64)>);

impl Rewrites {
    /// Counts one more rewrite of every byte in `range`.
    fn bump(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        let first = self.mark(range.start);
        let last = self.mark(range.end);
        for (_, count) in &mut self.0[first..last] {
            *count += 1;
        }
        // Either edge may now count the same as its neighbour outside, and merges into it.
        if self.0[last].1 == self.0[last - 1].1 {
            self.0.remove(last);
        }
        if self.0[first].1 == self.before(first) {
            self.0.remove(first);
        }
    }

    /// Sets every byte in `range` to `count`.
    fn set(&mut self, range: Range<usize>, count: u64) {
        if range.is_empty() {
            return;
        }
        let first = self.mark(range.start);
        let last = self.mark(range.end);
        self.0[first].1 = count;
        if last > first + 1 {
            self.0.drain(first + 1..last);
        }
        let last = first + 1;
        if self.0[last].1 == self.0[first].1 {
            self.0.remove(last);
        }
        if self.0[first].1 == self.before(first) {
            self.0.remove(first);
        }
    }

    /// The runs of `range` whose bytes have each been written over the same number of times,
    /// with that number, in order.
    fn spans(&self, range: Range<usize>) -> impl Iterator<Item = (Range<usize>, u64)> + '_ {
        let (mut at, end) = (range.start, range.end);
        let next = self.0.partition_point(|(place, _)| *place <= at);
        let mut count = self.before(next);
        let mut marks = self.0[next..]
            .iter()
            .take_while(move |(place, _)| *place < end);
        std::iter::from_fn(move || {
            if at >= end {
                return None;
            }
            let (until, then) = marks.next().copied().unwrap_or((end, count));
            let span = (at..until, count);
            (at, count) = (until, then);
            Some(span)
        })
    }

    /// The index of the mark at `place`, put there carrying the count already in force when
    /// there is none.
    fn mark(&mut self, place: usize) -> usize {
        let index = self.0.partition_point(|(at, _)| *at < place);
        if self.0.get(index).is_none_or(|(at, _)| *at != place) {
            self.0.insert(index, (place, self.before(index)));
        }
        index
    }

    /// The count in force just before the mark at `index`.
    fn before(&self, index: usize) -> u64 {
        index.checked_sub(1).map_or(0, |index| self.0[index].1)
    }
}

/// XORs `buf`, which sits at `place` in the file, with its keystream, which seals cleartext and
/// opens ciphertext alike.
///
/// A byte at `place` written over `count` times takes its keystream from counter block
/// `count << 64 | place / 16`. A place stays far below 2⁶⁸, so the block index never carries
/// into the count, and no two versions of a byte take their keystream from the same block.
fn apply(cipher: &Aes128, rewrites: &Rewrites, place: usize, buf: &mut [u8]) {
    for (span, count) in rewrites.spans(place..place + buf.len()) {
        let mut iv = [0u8; 16];
        iv[..8].copy_from_slice(&count.to_be_bytes());
        let mut keystream =
            Keystream::from_core(ctr::CtrCore::inner_iv_init(cipher.clone(), &iv.into()));
        keystream.seek(span.start as u64);
        keystream.apply_keystream(&mut buf[span.start - place..span.end - place]);
    }
}

/// Overwrites `bytes` with zeros in a way the optimiser cannot drop for never being read again.
fn wipe(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: a `&mut u8` is valid, aligned and not aliased.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sealed() -> Sealed {
        Sealed::new(tempfile::tempfile().unwrap()).unwrap()
    }

    /// What the file itself holds at `place`, as anyone reading the disk would find it.
    fn raw(sealed: &Sealed, place: usize, len: usize) -> Vec<u8> {
        let mut out = vec![0; len];
        read_exact_at(&sealed.file, &mut out, place as u64).unwrap();
        out
    }

    /// Something that looks like audio: every byte different from its neighbours, and nothing
    /// a keystream of zeros could pass off as ciphertext.
    fn music(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|at| (at as u8).wrapping_mul(31).wrapping_add(seed) ^ (at >> 8) as u8)
            .collect()
    }

    /// Expected AES-128-CTR ciphertext for `plain` at `place` under a fixed `key` and rewrite `count`.
    fn expected_sealed(key: [u8; 16], count: u64, place: usize, plain: &[u8]) -> Vec<u8> {
        let cipher = Aes128::new(&key.into());
        let mut iv = [0u8; 16];
        iv[..8].copy_from_slice(&count.to_be_bytes());
        let mut keystream = Keystream::from_core(ctr::CtrCore::inner_iv_init(cipher, &iv.into()));
        keystream.seek(place as u64);
        let mut out = plain.to_vec();
        keystream.apply_keystream(&mut out);
        out
    }

    /// How many of the bytes in `a` and `b` agree. Ciphertext agrees with its cleartext about
    /// once in 256 bytes, by chance.
    fn agreeing(a: &[u8], b: &[u8]) -> usize {
        a.iter().zip(b).filter(|(a, b)| a == b).count()
    }

    #[test]
    fn rewrites_merge_into_runs() {
        let mut rewrites = Rewrites::default();
        rewrites.bump(0..10);
        rewrites.bump(10..20);
        assert_eq!(rewrites.0, vec![(0, 1), (20, 0)], "neighbours merge");
        rewrites.bump(5..15);
        assert_eq!(rewrites.0, vec![(0, 1), (5, 2), (15, 1), (20, 0)]);
        assert_eq!(
            rewrites.spans(2..25).collect::<Vec<_>>(),
            vec![(2..5, 1), (5..15, 2), (15..20, 1), (20..25, 0)]
        );
        rewrites.bump(0..5);
        rewrites.bump(15..20);
        assert_eq!(rewrites.0, vec![(0, 2), (20, 0)], "a level run is one mark");
        rewrites.bump(30..30);
        assert_eq!(
            rewrites.0,
            vec![(0, 2), (20, 0)],
            "an empty range counts nothing"
        );
        assert_eq!(
            rewrites.spans(40..48).collect::<Vec<_>>(),
            vec![(40..48, 0)]
        );
        assert_eq!(rewrites.spans(7..7).count(), 0);
    }

    #[test]
    fn a_sealed_file_holds_no_cleartext() {
        let mut sealed = sealed();
        let clear = music(3 * SCRATCH + 123, 7);
        sealed.write(0, &clear).unwrap();

        let disk = raw(&sealed, 0, clear.len());
        assert!(
            agreeing(&disk, &clear) < clear.len() / 64,
            "the disk holds ciphertext"
        );
        let mut out = vec![0; clear.len()];
        sealed.read(0, &mut out).unwrap();
        assert_eq!(out, clear);
    }

    /// Two spools never share a key, so the same track seals differently in each.
    #[test]
    fn every_file_has_a_key_of_its_own() {
        let (mut one, mut other) = (sealed(), sealed());
        let clear = music(4096, 1);
        one.write(0, &clear).unwrap();
        other.write(0, &clear).unwrap();
        assert!(agreeing(&raw(&one, 0, 4096), &raw(&other, 0, 4096)) < 4096 / 64);
    }

    /// Every rewrite at an unaligned start must seal under the next rewrite counter, matching the
    /// exact AES-128-CTR output for that counter so no keystream is ever reused across versions.
    #[test]
    fn a_rewrite_takes_a_fresh_keystream() {
        const KEY: [u8; 16] = [
            0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xa9, 0xba, 0xcb, 0xdc, 0xed,
            0xfe, 0x0f,
        ];
        let mut sealed = Sealed::with_key(tempfile::tempfile().unwrap(), KEY);
        let (first, second) = (music(1000, 3), music(1000, 200));
        sealed.write(0, &music(5000, 9)).unwrap();

        sealed.write(1234, &first).unwrap();
        assert_eq!(
            raw(&sealed, 1234, 1000),
            expected_sealed(KEY, 1, 1234, &first)
        );

        sealed.write(1234, &second).unwrap();
        assert_eq!(
            raw(&sealed, 1234, 1000),
            expected_sealed(KEY, 2, 1234, &second)
        );

        let mut out = vec![0; 1000];
        sealed.read(1234, &mut out).unwrap();
        assert_eq!(out, second);
    }

    /// A failed in-place rewrite must neither decode old bytes with the new counter nor reuse the
    /// failed attempt's counter if a later rewrite succeeds.
    #[test]
    fn a_failed_rewrite_does_not_corrupt_reads_or_reuse_its_keystream() {
        const KEY: [u8; 16] = [0x42; 16];
        let named = tempfile::NamedTempFile::new().unwrap();
        let initial = music(4096, 7);
        let replacement = music(1024, 99);

        let mut sealed = Sealed::with_key(named.reopen().unwrap(), KEY);
        sealed.write(0, &initial).unwrap();

        sealed.file = File::open(named.path()).unwrap();
        assert!(sealed.write(1024, &replacement).is_err());

        let mut out = vec![0; 1024];
        assert!(
            sealed.read(1024, &mut out).is_err(),
            "reading a range whose rewrite failed must error rather than return corrupted cleartext"
        );
        sealed.read(0, &mut out).unwrap();
        assert_eq!(out, initial[..1024], "untouched prefix still reads cleanly");
        let mut tail = vec![0; 2048];
        sealed.read(2048, &mut tail).unwrap();
        assert_eq!(
            tail,
            initial[2048..],
            "untouched suffix still reads cleanly"
        );

        sealed.file = named.reopen().unwrap();
        sealed.write(1024, &replacement).unwrap();
        assert_eq!(
            raw(&sealed, 1024, 1024),
            expected_sealed(KEY, 2, 1024, &replacement),
            "retry advances past the counter reserved by the failed attempt"
        );
        sealed.read(1024, &mut out).unwrap();
        assert_eq!(out, replacement);
    }

    #[test]
    fn a_byte_reads_back_from_anywhere_after_any_rewrites() {
        let mut sealed = sealed();
        let mut model = music(10_000, 5);
        sealed.write(0, &model).unwrap();
        for (at, len, seed) in [(1, 15, 11), (15, 2, 12), (17, 4000, 13), (3, 9000, 14)] {
            let bytes = music(len, seed);
            sealed.write(at, &bytes).unwrap();
            model[at..at + len].copy_from_slice(&bytes);
        }
        for (at, len) in [(0, 10_000), (1, 1), (16, 16), (31, 4100), (9999, 1)] {
            let mut out = vec![0; len];
            sealed.read(at, &mut out).unwrap();
            assert_eq!(out, model[at..at + len], "{len} bytes at {at}");
        }
    }
}
