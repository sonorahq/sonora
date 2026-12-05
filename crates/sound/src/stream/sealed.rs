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
    rewrites: Rewrites,
    /// One past the furthest place written yet. Anything written below it is a rewrite.
    written: usize,
    /// Where cleartext is sealed on its way into the file, kept so a write allocates nothing.
    scratch: Vec<u8>,
}

impl Sealed {
    /// Seals `file` under a key drawn from the system's random source.
    pub(super) fn new(file: File) -> io::Result<Self> {
        let mut key = [0u8; 16];
        SystemRandom::new()
            .fill(&mut key)
            .map_err(|_| io::Error::other("cannot draw a key to seal the spool"))?;
        let cipher = Aes128::new(&key.into());
        wipe(&mut key);
        Ok(Self {
            file,
            cipher,
            rewrites: Rewrites::default(),
            written: 0,
            scratch: Vec::new(),
        })
    }

    /// Fills `out` with the cleartext from `place`.
    pub(super) fn read(&self, place: usize, out: &mut [u8]) -> io::Result<()> {
        read_exact_at(&self.file, out, place as u64)?;
        apply(&self.cipher, &self.rewrites, place, out);
        Ok(())
    }

    /// Seals `bytes` into the file at `place`.
    pub(super) fn write(&mut self, place: usize, bytes: &[u8]) -> io::Result<()> {
        let end = place + bytes.len();
        // Counted before anything is written, so a write that fails part way cannot leave its
        // keystream to be used again.
        self.rewrites.bump(place..end.min(self.written));
        self.written = self.written.max(end);
        for (index, piece) in bytes.chunks(SCRATCH).enumerate() {
            let at = place + index * SCRATCH;
            self.scratch.clear();
            self.scratch.extend_from_slice(piece);
            apply(&self.cipher, &self.rewrites, at, &mut self.scratch);
            write_all_at(&self.file, &self.scratch, at as u64)?;
        }
        Ok(())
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

    fn xor(a: &[u8], b: &[u8]) -> Vec<u8> {
        a.iter().zip(b).map(|(a, b)| a ^ b).collect()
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

    /// The XOR of two versions of a byte on the disk must not be the XOR of what they seal,
    /// which it would be under one keystream: the first version of an Apple Music sample is
    /// public ciphertext, so that would give its cleartext away.
    #[test]
    fn a_rewrite_takes_a_fresh_keystream() {
        let mut sealed = sealed();
        let (first, second) = (music(1000, 3), music(1000, 200));
        sealed.write(0, &music(5000, 9)).unwrap();
        sealed.write(1234, &first).unwrap();
        let before = raw(&sealed, 1234, 1000);
        sealed.write(1234, &second).unwrap();
        let after = raw(&sealed, 1234, 1000);

        assert!(agreeing(&xor(&before, &after), &xor(&first, &second)) < 1000 / 64);
        let mut out = vec![0; 1000];
        sealed.read(1234, &mut out).unwrap();
        assert_eq!(out, second);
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
