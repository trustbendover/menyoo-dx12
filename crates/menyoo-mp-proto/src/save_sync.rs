//! `PKT_SAVE_SYNC` (11): chunked, hash-verified Host story-save transfer.
//!
//! Designed for public distribution: every inbound field is validated before any
//! filesystem write. Filenames cannot contain path separators, `..`, or drive
//! prefixes. Payload sizes are capped. SHA-256 covers the uncompressed save bytes.

use alloc::string::String;
use alloc::vec::Vec;

use crate::wire::{COOP_MAGIC, COOP_PROTO_VER, MAX_UDP_PAYLOAD, WireReader, WireWriter};

/// New `MYCP` v3 packet kind for Host savefile offer / chunk / ack traffic.
pub const PKT_SAVE_SYNC: u8 = 11;

pub const SAVE_SYNC_OFFER: u8 = 1;
pub const SAVE_SYNC_REQUEST: u8 = 2;
pub const SAVE_SYNC_CHUNK: u8 = 3;
pub const SAVE_SYNC_ACK: u8 = 4;
pub const SAVE_SYNC_COMPLETE: u8 = 5;
pub const SAVE_SYNC_ABORT: u8 = 6;
pub const SAVE_SYNC_CACHE_HIT: u8 = 7;

pub const SAVE_SYNC_FLAG_COMPRESSED: u8 = 1 << 0;
pub const SAVE_SYNC_FLAG_CACHE_QUERY: u8 = 1 << 1;

/// Hard cap on uncompressed Host save bytes (`16 MiB`).
pub const SAVE_SYNC_MAX_UNCOMPRESSED: u32 = 16 * 1024 * 1024;
/// Hard cap on compressed transfer bytes (`16 MiB`).
pub const SAVE_SYNC_MAX_COMPRESSED: u32 = 16 * 1024 * 1024;
/// Minimum plausible save payload (rejects empty / tiny junk).
pub const SAVE_SYNC_MIN_BYTES: u32 = 16;
/// Chunk payload ceiling so a full datagram stays inside the `1160 B` relay inner MTU.
pub const SAVE_SYNC_CHUNK_PAYLOAD: usize = 1024;
pub const SAVE_SYNC_MAX_FILENAME: usize = 32;
pub const SAVE_SYNC_HEADER_LEN: usize = 16;

/// SHA-256 digest length.
pub const SHA256_LEN: usize = 32;

/// Reasons carried by `SAVE_SYNC_ABORT`.
pub const SAVE_ABORT_OVERSIZE: u8 = 1;
pub const SAVE_ABORT_BAD_NAME: u8 = 2;
pub const SAVE_ABORT_HASH: u8 = 3;
pub const SAVE_ABORT_TIMEOUT: u8 = 4;
pub const SAVE_ABORT_DISABLED: u8 = 5;
pub const SAVE_ABORT_MALFORMED: u8 = 6;

/// Decoded `PKT_SAVE_SYNC` datagram.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveSyncPacket {
    pub subkind: u8,
    pub flags: u8,
    pub sender_peer_id: u32,
    pub transfer_id: u32,
    pub uncompressed_len: u32,
    pub compressed_len: u32,
    pub chunk_index: u16,
    pub chunk_count: u16,
    pub sha256: [u8; SHA256_LEN],
    pub filename: String,
    pub payload: Vec<u8>,
    pub abort_reason: u8,
}

impl Default for SaveSyncPacket {
    fn default() -> Self {
        Self {
            subkind: 0,
            flags: 0,
            sender_peer_id: 0,
            transfer_id: 0,
            uncompressed_len: 0,
            compressed_len: 0,
            chunk_index: 0,
            chunk_count: 0,
            sha256: [0; SHA256_LEN],
            filename: String::new(),
            payload: Vec::new(),
            abort_reason: 0,
        }
    }
}

impl SaveSyncPacket {
    /// Encodes a validated `PKT_SAVE_SYNC` datagram (`<= 1200 B`).
    pub fn encode(&self) -> Option<Vec<u8>> {
        if !self.is_locally_valid() {
            return None;
        }
        let mut w = WireWriter::with_capacity(64 + self.payload.len() + self.filename.len());
        w.write_bytes(&COOP_MAGIC);
        w.write_u8(COOP_PROTO_VER);
        w.write_u8(PKT_SAVE_SYNC);
        w.write_u8(self.subkind);
        w.write_u8(self.flags);
        w.write_u32(self.sender_peer_id);
        w.write_u32(self.transfer_id);
        match self.subkind {
            SAVE_SYNC_OFFER => {
                w.write_u32(self.uncompressed_len);
                w.write_u32(self.compressed_len);
                w.write_u16(self.chunk_count);
                w.write_bytes(&self.sha256);
                let name = self.filename.as_bytes();
                w.write_u8(name.len() as u8);
                w.write_bytes(name);
            }
            SAVE_SYNC_REQUEST => {
                w.write_bytes(&self.sha256);
            }
            SAVE_SYNC_CHUNK => {
                w.write_u16(self.chunk_index);
                w.write_u16(self.chunk_count);
                w.write_u16(self.payload.len() as u16);
                w.write_bytes(&self.payload);
            }
            SAVE_SYNC_ACK => {
                w.write_u16(self.chunk_index);
            }
            SAVE_SYNC_COMPLETE | SAVE_SYNC_CACHE_HIT => {
                w.write_bytes(&self.sha256);
            }
            SAVE_SYNC_ABORT => {
                w.write_u8(self.abort_reason);
            }
            _ => return None,
        }
        let out = w.into_vec();
        if out.len() > MAX_UDP_PAYLOAD {
            return None;
        }
        Some(out)
    }

    /// Decodes and strictly validates a `PKT_SAVE_SYNC` datagram.
    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() < SAVE_SYNC_HEADER_LEN
            || buf.len() > MAX_UDP_PAYLOAD
            || buf[0..4] != COOP_MAGIC
            || buf[4] != COOP_PROTO_VER
            || buf[5] != PKT_SAVE_SYNC
        {
            return None;
        }
        let mut r = WireReader::new(buf);
        let _ = r.read_bytes(6)?;
        let subkind = r.read_u8()?;
        let flags = r.read_u8()?;
        let sender_peer_id = r.read_u32()?;
        let transfer_id = r.read_u32()?;
        if sender_peer_id == 0 || transfer_id == 0 {
            return None;
        }
        let mut pkt = Self {
            subkind,
            flags,
            sender_peer_id,
            transfer_id,
            ..Self::default()
        };
        match subkind {
            SAVE_SYNC_OFFER => {
                pkt.uncompressed_len = r.read_u32()?;
                pkt.compressed_len = r.read_u32()?;
                pkt.chunk_count = r.read_u16()?;
                pkt.sha256 = r.read_fixed::<SHA256_LEN>()?;
                let name_len = r.read_u8()? as usize;
                if name_len == 0 || name_len > SAVE_SYNC_MAX_FILENAME {
                    return None;
                }
                let name_bytes = r.read_bytes(name_len)?;
                pkt.filename = core::str::from_utf8(name_bytes).ok()?.into();
            }
            SAVE_SYNC_REQUEST => {
                pkt.sha256 = r.read_fixed::<SHA256_LEN>()?;
            }
            SAVE_SYNC_CHUNK => {
                pkt.chunk_index = r.read_u16()?;
                pkt.chunk_count = r.read_u16()?;
                let payload_len = r.read_u16()? as usize;
                if payload_len == 0 || payload_len > SAVE_SYNC_CHUNK_PAYLOAD {
                    return None;
                }
                pkt.payload = r.read_bytes(payload_len)?.to_vec();
            }
            SAVE_SYNC_ACK => {
                pkt.chunk_index = r.read_u16()?;
            }
            SAVE_SYNC_COMPLETE | SAVE_SYNC_CACHE_HIT => {
                pkt.sha256 = r.read_fixed::<SHA256_LEN>()?;
            }
            SAVE_SYNC_ABORT => {
                pkt.abort_reason = r.read_u8()?;
            }
            _ => return None,
        }
        if r.remaining() != 0 || !pkt.is_locally_valid() {
            return None;
        }
        Some(pkt)
    }

    fn is_locally_valid(&self) -> bool {
        if self.sender_peer_id == 0 || self.transfer_id == 0 {
            return false;
        }
        match self.subkind {
            SAVE_SYNC_OFFER => {
                validate_save_offer(
                    &self.filename,
                    self.uncompressed_len,
                    self.compressed_len,
                    self.chunk_count,
                    self.flags,
                )
                .is_ok()
                    && self.sha256 != [0; SHA256_LEN]
            }
            SAVE_SYNC_REQUEST | SAVE_SYNC_COMPLETE | SAVE_SYNC_CACHE_HIT => true,
            SAVE_SYNC_CHUNK => {
                self.chunk_count > 0
                    && self.chunk_index < self.chunk_count
                    && !self.payload.is_empty()
                    && self.payload.len() <= SAVE_SYNC_CHUNK_PAYLOAD
            }
            SAVE_SYNC_ACK => true,
            SAVE_SYNC_ABORT => self.abort_reason >= 1 && self.abort_reason <= 6,
            _ => false,
        }
    }
}

/// Why an offer / payload was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveSyncReject {
    BadFilename,
    PathTraversal,
    Oversize,
    Undersize,
    BadChunkCount,
    ExecutablePayload,
    HashMismatch,
}

/// Accepts only canonical story-save names (`SGTA#####`, optional `.bak`) or the
/// isolated co-op slot name `host_story.save`. Rejects path traversal.
pub fn is_safe_save_filename(name: &str) -> bool {
    if name.is_empty() || name.len() > SAVE_SYNC_MAX_FILENAME {
        return false;
    }
    if name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.contains(':')
        || name.contains('\0')
        || name.starts_with('.')
    {
        return false;
    }
    if name == "host_story.save" {
        return true;
    }
    let stem = name.strip_suffix(".bak").unwrap_or(name);
    if stem.len() != 9 {
        return false;
    }
    let bytes = stem.as_bytes();
    bytes[0..4] == *b"SGTA" && bytes[4..9].iter().all(|b| b.is_ascii_digit())
}

/// Validates an advertised Host save offer before any download starts.
pub fn validate_save_offer(
    filename: &str,
    uncompressed_len: u32,
    compressed_len: u32,
    chunk_count: u16,
    flags: u8,
) -> Result<(), SaveSyncReject> {
    if filename.contains('/')
        || filename.contains('\\')
        || filename.contains("..")
        || filename.contains(':')
    {
        return Err(SaveSyncReject::PathTraversal);
    }
    if !is_safe_save_filename(filename) {
        return Err(SaveSyncReject::BadFilename);
    }
    if uncompressed_len < SAVE_SYNC_MIN_BYTES || compressed_len < 1 {
        return Err(SaveSyncReject::Undersize);
    }
    if uncompressed_len > SAVE_SYNC_MAX_UNCOMPRESSED || compressed_len > SAVE_SYNC_MAX_COMPRESSED {
        return Err(SaveSyncReject::Oversize);
    }
    let wire_len = if (flags & SAVE_SYNC_FLAG_COMPRESSED) != 0 {
        compressed_len
    } else {
        uncompressed_len
    };
    let expect_chunks = chunk_count_for_len(wire_len);
    if chunk_count == 0 || chunk_count != expect_chunks {
        return Err(SaveSyncReject::BadChunkCount);
    }
    Ok(())
}

/// Number of MTU-safe chunks required for `wire_len` bytes.
#[inline]
pub fn chunk_count_for_len(wire_len: u32) -> u16 {
    if wire_len == 0 {
        return 0;
    }
    let n = (wire_len as usize).div_ceil(SAVE_SYNC_CHUNK_PAYLOAD);
    n.min(u16::MAX as usize) as u16
}

/// Splits a transfer blob into validated chunk packets.
pub fn split_save_chunks(
    sender_peer_id: u32,
    transfer_id: u32,
    flags: u8,
    blob: &[u8],
) -> Option<Vec<SaveSyncPacket>> {
    if sender_peer_id == 0 || transfer_id == 0 || blob.is_empty() {
        return None;
    }
    if blob.len() > SAVE_SYNC_MAX_COMPRESSED as usize {
        return None;
    }
    let chunk_count = chunk_count_for_len(blob.len() as u32);
    let mut out = Vec::with_capacity(chunk_count as usize);
    for (i, chunk) in blob.chunks(SAVE_SYNC_CHUNK_PAYLOAD).enumerate() {
        out.push(SaveSyncPacket {
            subkind: SAVE_SYNC_CHUNK,
            flags,
            sender_peer_id,
            transfer_id,
            chunk_index: i as u16,
            chunk_count,
            payload: chunk.to_vec(),
            ..SaveSyncPacket::default()
        });
    }
    Some(out)
}

/// Reassembles received chunks. Returns `None` until every index is present.
pub fn assemble_save_chunks(chunks: &[Option<Vec<u8>>], expected_len: u32) -> Option<Vec<u8>> {
    if chunks.is_empty() || expected_len == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(expected_len as usize);
    for slot in chunks {
        let part = slot.as_ref()?;
        if out.len().saturating_add(part.len()) > SAVE_SYNC_MAX_COMPRESSED as usize {
            return None;
        }
        out.extend_from_slice(part);
    }
    if out.len() != expected_len as usize {
        return None;
    }
    Some(out)
}

/// Rejects executable / archive magics so a malicious Host cannot ship a DLL/EXE as a "save".
pub fn validate_save_payload(bytes: &[u8]) -> Result<(), SaveSyncReject> {
    if bytes.len() < SAVE_SYNC_MIN_BYTES as usize {
        return Err(SaveSyncReject::Undersize);
    }
    if bytes.len() > SAVE_SYNC_MAX_UNCOMPRESSED as usize {
        return Err(SaveSyncReject::Oversize);
    }
    if bytes.starts_with(b"MZ")
        || bytes.starts_with(b"\x7fELF")
        || bytes.starts_with(b"#!")
        || bytes.starts_with(b"PK\x03\x04")
    {
        return Err(SaveSyncReject::ExecutablePayload);
    }
    Ok(())
}

/// Verifies uncompressed save bytes against the advertised SHA-256.
pub fn verify_save_hash(bytes: &[u8], expect: &[u8; SHA256_LEN]) -> Result<(), SaveSyncReject> {
    validate_save_payload(bytes)?;
    if sha256(bytes) != *expect {
        return Err(SaveSyncReject::HashMismatch);
    }
    Ok(())
}

/// Compact SHA-256 (`no_std`).
pub fn sha256(data: &[u8]) -> [u8; SHA256_LEN] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).saturating_mul(8);
    let mut buf = Vec::with_capacity(data.len() + 72);
    buf.extend_from_slice(data);
    buf.push(0x80);
    while (buf.len() % 64) != 56 {
        buf.push(0);
    }
    buf.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in buf.chunks_exact(64) {
        sha256_compress(&mut h, chunk);
    }
    let mut out = [0u8; SHA256_LEN];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Lowercase hex encoding of a SHA-256 digest.
pub fn sha256_hex(digest: &[u8; SHA256_LEN]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(64);
    for b in digest {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

/// Parses a 64-char lowercase/uppercase hex SHA-256 digest.
pub fn parse_sha256_hex(hex: &str) -> Option<[u8; SHA256_LEN]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; SHA256_LEN];
    let bytes = hex.as_bytes();
    for i in 0..32 {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn sha256_compress(h: &mut [u32; 8], chunk: &[u8]) {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut w = [0u32; 64];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([
            chunk[i * 4],
            chunk[i * 4 + 1],
            chunk[i * 4 + 2],
            chunk[i * 4 + 3],
        ]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let mut a = h[0];
    let mut b = h[1];
    let mut c = h[2];
    let mut d = h[3];
    let mut e = h[4];
    let mut f = h[5];
    let mut g = h[6];
    let mut hh = h[7];
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let t1 = hh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        hh = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    h[0] = h[0].wrapping_add(a);
    h[1] = h[1].wrapping_add(b);
    h[2] = h[2].wrapping_add(c);
    h[3] = h[3].wrapping_add(d);
    h[4] = h[4].wrapping_add(e);
    h[5] = h[5].wrapping_add(f);
    h[6] = h[6].wrapping_add(g);
    h[7] = h[7].wrapping_add(hh);
}

/// Nearby-first spawn priority for remote players, their vehicles, and world entities.
/// Higher score spawns first. Distance is the dominant term inside each class.
#[inline]
pub fn score_coop_spawn_priority(
    dist_m: f32,
    is_remote_player: bool,
    is_peer_vehicle: bool,
    is_mission: bool,
) -> i32 {
    if !dist_m.is_finite() || dist_m < 0.0 {
        return -1_000_000;
    }
    let dist_term = ((400.0 - dist_m.min(400.0)) * 20.0) as i32;
    let mut score = dist_term;
    if is_remote_player {
        score += 50_000;
    } else if is_peer_vehicle {
        score += 40_000;
    } else if is_mission {
        score += 20_000;
    }
    if dist_m <= 80.0 {
        score += 5_000;
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn sample_offer() -> SaveSyncPacket {
        let bytes = b"SGTA-SAVE-PAYLOAD-TEST-BYTES-0123456789";
        SaveSyncPacket {
            subkind: SAVE_SYNC_OFFER,
            flags: SAVE_SYNC_FLAG_COMPRESSED,
            sender_peer_id: 0xAABB_CCDD,
            transfer_id: 7,
            uncompressed_len: bytes.len() as u32,
            compressed_len: 24,
            chunk_count: chunk_count_for_len(24),
            sha256: sha256(bytes),
            filename: "SGTA50003".into(),
            ..SaveSyncPacket::default()
        }
    }

    #[test]
    fn sha256_matches_known_empty_and_abc_vectors() {
        assert_eq!(
            sha256_hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn save_sync_offer_chunk_roundtrip_and_hash_verify() {
        let offer = sample_offer();
        let raw = offer.encode().expect("encode offer");
        assert!(raw.len() <= 1160);
        assert_eq!(SaveSyncPacket::decode(&raw).unwrap(), offer);

        let blob: Vec<u8> = (0..2500).map(|i| (i % 251) as u8).collect();
        let chunks = split_save_chunks(1, 9, 0, &blob).unwrap();
        assert_eq!(chunks.len(), 3);
        let mut slots = vec![None; chunks.len()];
        for c in &chunks {
            let enc = c.encode().unwrap();
            assert!(enc.len() <= 1160);
            let dec = SaveSyncPacket::decode(&enc).unwrap();
            slots[dec.chunk_index as usize] = Some(dec.payload);
        }
        let assembled = assemble_save_chunks(&slots, blob.len() as u32).unwrap();
        assert_eq!(assembled, blob);
        let digest = sha256(&assembled);
        assert!(verify_save_hash(&assembled, &digest).is_ok());
        let mut bad = digest;
        bad[0] ^= 0xff;
        assert_eq!(
            verify_save_hash(&assembled, &bad),
            Err(SaveSyncReject::HashMismatch)
        );
    }

    #[test]
    fn save_sync_rejects_oversize_traversal_and_executables() {
        assert!(!is_safe_save_filename("../SGTA50000"));
        assert!(!is_safe_save_filename("..\\SGTA50000"));
        assert!(!is_safe_save_filename("C:\\saves\\SGTA50000"));
        assert!(!is_safe_save_filename("foo/SGTA50000"));
        assert!(is_safe_save_filename("SGTA50000"));
        assert!(is_safe_save_filename("SGTA50015.bak"));
        assert_eq!(
            validate_save_offer("../x", 64, 64, 1, 0),
            Err(SaveSyncReject::PathTraversal)
        );
        assert_eq!(
            validate_save_offer("SGTA50000", SAVE_SYNC_MAX_UNCOMPRESSED + 1, 64, 1, 0),
            Err(SaveSyncReject::Oversize)
        );
        assert_eq!(
            validate_save_payload(b"MZ\x90\x00this-is-not-a-save!!!!"),
            Err(SaveSyncReject::ExecutablePayload)
        );

        let mut evil = sample_offer();
        evil.filename = "../SGTA50000".into();
        assert!(evil.encode().is_none());

        let mut huge = sample_offer();
        huge.uncompressed_len = SAVE_SYNC_MAX_UNCOMPRESSED + 8;
        huge.compressed_len = 24;
        assert!(huge.encode().is_none());
    }

    #[test]
    fn spawn_priority_prefers_nearby_players_then_vehicles() {
        let player = score_coop_spawn_priority(40.0, true, false, false);
        let veh = score_coop_spawn_priority(40.0, false, true, false);
        let mission = score_coop_spawn_priority(40.0, false, false, true);
        let traffic = score_coop_spawn_priority(40.0, false, false, false);
        let far_player = score_coop_spawn_priority(200.0, true, false, false);
        assert!(player > veh && veh > mission && mission > traffic);
        assert!(player > far_player);
    }
}
