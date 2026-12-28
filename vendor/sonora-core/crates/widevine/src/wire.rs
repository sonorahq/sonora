//! The framing between Sonora and its CDM host process, over the host's stdin and stdout.
//!
//! A request is an op byte, a little-endian `u32` payload length and the payload. An answer is
//! a status byte, a length and a payload, and a failure carries its message as UTF-8. The host
//! sends one answer before any request, saying whether the module opened. Its payload is the
//! host's [`version`], so an app that finds a different build on disk refuses to talk to it.
//!
//! A decrypt payload is the key id length as a `u32` and the key id, then the sample count as a
//! `u32` and each sample in turn: its 16 byte IV, its subsample count as a `u32` and that many
//! clear and cipher `u32` pairs, its length as a `u32` and its bytes. Its answer is the
//! cleartext of every sample one after another, exactly as long as the samples together. A
//! sample the module refuses fails the whole request.

use std::io::{self, Read, Write};

use crate::cdm::Part;

/// How the two sides talk, counted up when what they say to each other changes.
const REVISION: u32 = 2;

/// What a host says it is in its first answer. Both sides are the same executable, so this only
/// differs when the file was replaced under a running app.
pub fn version() -> String {
    format!("{}/{REVISION}", agent::version())
}

/// The largest payload either side accepts. A license or a sample is far smaller, so a length
/// past this means the two sides are out of step.
pub const CEILING: usize = 64 << 20;

/// Asks for a license challenge. The payload is the `pssh` box and the answer the challenge.
pub const CHALLENGE: u8 = 1;
/// Hands over a license. The payload is the license and the answer is empty.
pub const UPDATE: u8 = 2;
/// Decrypts a run of samples under one key, laid out as the module docs describe.
pub const DECRYPT: u8 = 3;

/// The status of an answer that carries what was asked for.
pub const OK: u8 = 0;
/// The status of an answer that carries the reason a request failed.
pub const FAILED: u8 = 1;

/// Writes the tag and length that open a request or an answer.
pub fn put_header(to: &mut impl Write, tag: u8, len: usize) -> io::Result<()> {
    let len = u32::try_from(len)
        .ok()
        .filter(|&len| len as usize <= CEILING)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a frame is too long"))?;
    let [a, b, c, d] = len.to_le_bytes();
    to.write_all(&[tag, a, b, c, d])
}

/// Reads the tag and length that open a request or an answer. A clean end of the stream before
/// the first byte comes back as `UnexpectedEof`, which is how the host learns to exit.
pub fn take_header(from: &mut impl Read) -> io::Result<(u8, usize)> {
    let mut head = [0u8; 5];
    from.read_exact(&mut head)?;
    let [tag, a, b, c, d] = head;
    let len = u32::from_le_bytes([a, b, c, d]) as usize;
    if len > CEILING {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a frame claims {len} bytes"),
        ));
    }
    Ok((tag, len))
}

/// The length of a decrypt payload for these parts.
pub fn decrypt_len(key_id: &[u8], parts: &[Part<'_>]) -> usize {
    let samples: usize = parts
        .iter()
        .map(|part| 16 + 4 + part.subs.len() * 8 + 4 + part.len)
        .sum();
    4 + key_id.len() + 4 + samples
}

/// Writes a decrypt payload without gathering it into one buffer first. `data` holds the
/// samples back to back, each as long as its part says.
pub fn put_decrypt(
    to: &mut impl Write,
    key_id: &[u8],
    parts: &[Part<'_>],
    data: &[u8],
) -> io::Result<()> {
    to.write_all(&(key_id.len() as u32).to_le_bytes())?;
    to.write_all(key_id)?;
    to.write_all(&(parts.len() as u32).to_le_bytes())?;
    let mut at = 0;
    for part in parts {
        let sample = data.get(at..at + part.len).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "a sample runs past the batch")
        })?;
        to.write_all(part.iv)?;
        to.write_all(&(part.subs.len() as u32).to_le_bytes())?;
        for &(clear, cipher) in part.subs {
            to.write_all(&clear.to_le_bytes())?;
            to.write_all(&cipher.to_le_bytes())?;
        }
        to.write_all(&(part.len as u32).to_le_bytes())?;
        to.write_all(sample)?;
        at += part.len;
    }
    Ok(())
}

/// The head of a decrypt payload, borrowing from the frame it came in. The samples are taken
/// off `rest` one at a time with [`take_sample`].
pub struct Decrypt<'a> {
    pub key_id: &'a [u8],
    pub count: usize,
    pub rest: &'a [u8],
}

/// One sample of a decrypt payload.
pub struct Sealed<'a> {
    pub iv: &'a [u8],
    pub sample: &'a [u8],
}

/// Reads the key id and the sample count off a decrypt payload. `None` when the payload is
/// shorter than the lengths inside it say.
pub fn split_decrypt(payload: &[u8]) -> Option<Decrypt<'_>> {
    let (key_len, rest) = take_u32(payload)?;
    let (key_id, rest) = rest.split_at_checked(key_len)?;
    let (count, rest) = take_u32(rest)?;
    Some(Decrypt {
        key_id,
        count,
        rest,
    })
}

/// Takes the next sample off `rest`, filling `subs` with its flattened subsample counts. `None`
/// when the payload is shorter than the lengths inside it say.
pub fn take_sample<'a>(rest: &mut &'a [u8], subs: &mut Vec<u32>) -> Option<Sealed<'a>> {
    let (iv, tail) = rest.split_at_checked(16)?;
    let (count, tail) = take_u32(tail)?;
    let (pairs, tail) = tail.split_at_checked(count.checked_mul(8)?)?;
    let (len, tail) = take_u32(tail)?;
    let (sample, tail) = tail.split_at_checked(len)?;
    subs.clear();
    subs.extend(
        pairs
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&word| u32::from_le_bytes(word)),
    );
    *rest = tail;
    Some(Sealed { iv, sample })
}

/// Splits a little-endian `u32` off the front of `bytes`, widened to a length.
fn take_u32(bytes: &[u8]) -> Option<(usize, &[u8])> {
    let (word, rest) = bytes.split_first_chunk::<4>()?;
    Some((u32::from_le_bytes(*word) as usize, rest))
}
