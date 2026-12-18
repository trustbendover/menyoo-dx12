//! Host savefile sync runtime: locate, compress, transfer, install, restore, reload.
//!
//! Guest originals are never touched until a durable backup + sentinel exists.
//! Session end (guest leave or Host disconnect) restores those originals on disk
//! and queues an in-game reload so the player returns to their own story state.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use menyoo_mp_proto::{
    assemble_save_chunks, backup_guest_saves, cache_host_save, chunk_count_for_len,
    discover_save_profile_dirs, find_active_save, guest_save_session_active, install_host_save,
    load_cached_host_save, read_validated_save, recover_guest_saves_on_startup, restore_guest_saves,
    sha256, sha256_hex, split_save_chunks, take_reload_request, validate_save_offer,
    validate_save_payload, verify_guest_backup_intact, verify_save_hash, SaveReloadKind,
    SaveSyncPacket, SAVE_ABORT_BAD_NAME, SAVE_ABORT_DISABLED, SAVE_ABORT_HASH, SAVE_ABORT_OVERSIZE,
    SAVE_SYNC_CACHE_HIT, SAVE_SYNC_CHUNK, SAVE_SYNC_COMPLETE, SAVE_SYNC_FLAG_COMPRESSED,
    SAVE_SYNC_OFFER, SAVE_SYNC_REQUEST, SAVE_SYNC_ABORT,
};

/// Session Option: automatically download + load the Host save on join (default ON).
static SAVE_SYNC_ENABLED: AtomicBool = AtomicBool::new(true);
static SAVE_SYNC_STATUS: Mutex<String> = Mutex::new(String::new());
static PENDING_RELOAD: Mutex<Option<SaveReloadKind>> = Mutex::new(None);
static RELOAD_TRIGGERED: AtomicBool = AtomicBool::new(false);
static TRANSFER_ID: AtomicU32 = AtomicU32::new(1);

#[derive(Clone, Debug, Default)]
struct GuestRx {
    transfer_id: u32,
    filename: String,
    uncompressed_len: u32,
    compressed_len: u32,
    flags: u8,
    sha256: [u8; 32],
    chunks: Vec<Option<Vec<u8>>>,
    started: Option<Instant>,
}

#[derive(Clone, Debug, Default)]
struct HostTx {
    transfer_id: u32,
    wire: Vec<u8>,
    flags: u8,
    next_chunk: u16,
    target_peer: u32,
}

#[derive(Default)]
struct SaveRuntime {
    guest_rx: Option<GuestRx>,
    host_tx: Option<HostTx>,
    profile_dir: Option<PathBuf>,
    host_save_path: Option<PathBuf>,
    session_guest: bool,
}

static SAVE_RT: Mutex<SaveRuntime> = Mutex::new(SaveRuntime {
    guest_rx: None,
    host_tx: None,
    profile_dir: None,
    host_save_path: None,
    session_guest: false,
});

/// Applies the persisted Session Option.
pub fn set_save_sync_enabled(on: bool) {
    SAVE_SYNC_ENABLED.store(on, Ordering::Relaxed);
}

/// Returns whether Host save sync is enabled.
pub fn save_sync_enabled() -> bool {
    SAVE_SYNC_ENABLED.load(Ordering::Relaxed)
}

/// Live HUD / menu status line (`Syncing Host save 42%`, `Restoring your save`, ...).
pub fn save_sync_status() -> String {
    SAVE_SYNC_STATUS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

fn set_status(msg: impl Into<String>) {
    if let Ok(mut g) = SAVE_SYNC_STATUS.lock() {
        *g = msg.into();
    }
}

fn stuff_dir() -> PathBuf {
    crate::config::resolve_stuff_dir()
}

fn zlib_compress(raw: &[u8]) -> Vec<u8> {
    let mut compressed = vec![0u8; zlib_rs::compress_bound(raw.len())];
    let (out, _) = zlib_rs::compress_slice(&mut compressed, raw, zlib_rs::DeflateConfig::new(6));
    out.to_vec()
}

fn zlib_decompress(comp: &[u8], expect_len: usize) -> Option<Vec<u8>> {
    let mut raw = vec![0u8; expect_len];
    let mut inflate = zlib_rs::Inflate::new(true, 15);
    let mut in_pos = 0usize;
    let mut out_pos = 0usize;
    loop {
        match inflate.decompress(
            &comp[in_pos..],
            &mut raw[out_pos..],
            zlib_rs::InflateFlush::NoFlush,
        ) {
            Ok(zlib_rs::Status::StreamEnd) => {
                out_pos = inflate.total_out() as usize;
                break;
            }
            Ok(zlib_rs::Status::Ok) => {
                let ni = inflate.total_in() as usize;
                let no = inflate.total_out() as usize;
                if ni == in_pos && no == out_pos {
                    return None;
                }
                in_pos = ni;
                out_pos = no;
            }
            _ => return None,
        }
    }
    if out_pos != expect_len {
        return None;
    }
    raw.truncate(out_pos);
    Some(raw)
}

fn resolve_profile_dir() -> Option<PathBuf> {
    discover_save_profile_dirs().into_iter().next()
}

fn locate_active_save() -> Option<(PathBuf, PathBuf, Vec<u8>)> {
    let profile = resolve_profile_dir()?;
    let path = find_active_save(&profile).ok().flatten()?;
    let bytes = read_validated_save(&path).ok()?;
    Some((profile, path, bytes))
}

/// Crash recovery: restore guest originals before anything else touches saves.
pub fn recover_on_startup() {
    let dir = stuff_dir();
    match recover_guest_saves_on_startup(&dir) {
        Ok(Some(report)) => {
            set_status("Restored your original save after an unexpected exit");
            queue_reload(SaveReloadKind::GuestSave);
            tracing::info!(
                "[COOP] Crash-recovery restored {} guest save file(s)",
                report.restored_files
            );
        }
        Ok(None) => {}
        Err(err) => {
            tracing::warn!("[COOP] Guest save crash-recovery failed: {err}");
            set_status("Save recovery failed — originals kept in coop_saves/guest_backup");
        }
    }
}

fn queue_reload(kind: SaveReloadKind) {
    if let Ok(mut g) = PENDING_RELOAD.lock() {
        *g = Some(kind);
    }
    RELOAD_TRIGGERED.store(true, Ordering::Release);
}

/// Takes a pending in-game reload (Host save on join, guest save on leave).
pub fn take_pending_reload() -> Option<SaveReloadKind> {
    if let Ok(mut g) = PENDING_RELOAD.lock()
        && let Some(kind) = g.take()
    {
        return Some(kind);
    }
    take_reload_request(&stuff_dir())
}

/// True after a save switch requested an in-game reload.
pub fn reload_was_triggered() -> bool {
    RELOAD_TRIGGERED.load(Ordering::Acquire)
}

/// Marks the in-game reload as consumed by the main thread.
pub fn mark_reload_handled() {
    RELOAD_TRIGGERED.store(false, Ordering::Release);
}

/// Guest join: backup originals first, then request the Host save.
pub fn begin_guest_session() {
    if !save_sync_enabled() {
        set_status("");
        return;
    }
    recover_on_startup();
    let Some(profile) = resolve_profile_dir() else {
        set_status("Host save sync skipped — no local story saves found");
        return;
    };
    match backup_guest_saves(&stuff_dir(), &profile) {
        Ok(_) => {
            if let Ok(mut rt) = SAVE_RT.lock() {
                rt.session_guest = true;
                rt.profile_dir = Some(profile);
            }
            set_status("Protecting your saves — waiting for Host world");
        }
        Err(err) => {
            tracing::warn!("[COOP] Guest save backup failed: {err}");
            set_status("Could not protect local saves — Host save sync skipped");
        }
    }
}

/// Host session: remember the active save so joining guests can download it.
pub fn begin_host_session() {
    recover_on_startup();
    if let Some((profile, path, _)) = locate_active_save() {
        if let Ok(mut rt) = SAVE_RT.lock() {
            rt.profile_dir = Some(profile);
            rt.host_save_path = Some(path);
        }
    }
}

/// Session end: restore guest originals on disk and trigger an in-game reload.
pub fn end_guest_session_restore_and_reload() {
    let dir = stuff_dir();
    let was_guest = SAVE_RT
        .lock()
        .map(|rt| rt.session_guest)
        .unwrap_or(false)
        || guest_save_session_active(&dir);
    if let Ok(mut rt) = SAVE_RT.lock() {
        rt.guest_rx = None;
        rt.session_guest = false;
    }
    if !was_guest {
        return;
    }
    set_status("Restoring your original save");
    match restore_guest_saves(&dir) {
        Ok(Some(report)) => {
            queue_reload(SaveReloadKind::GuestSave);
            set_status("Your save restored — reloading your Story");
            tracing::info!(
                "[COOP] Restored {} guest save file(s) and queued Story reload",
                report.restored_files
            );
        }
        Ok(None) => {
            set_status("");
        }
        Err(err) => {
            tracing::warn!("[COOP] Guest save restore failed: {err}");
            set_status("Save restore failed — originals remain in coop_saves/guest_backup");
        }
    }
}

/// Builds a Host offer for `peer_id` if a valid active save is available.
pub fn host_offer_for_peer(local_peer_id: u32, peer_id: u32) -> Option<SaveSyncPacket> {
    if !save_sync_enabled() || local_peer_id == 0 || peer_id == 0 {
        return None;
    }
    let (_profile, path, bytes) = locate_active_save()?;
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("SGTA50000")
        .to_owned();
    let compressed = zlib_compress(&bytes);
    let (wire, flags) = if compressed.len() < bytes.len() {
        (compressed, SAVE_SYNC_FLAG_COMPRESSED)
    } else {
        (bytes.clone(), 0)
    };
    let digest = sha256(&bytes);
    let transfer_id = TRANSFER_ID.fetch_add(1, Ordering::Relaxed).max(1);
    let offer = SaveSyncPacket {
        subkind: SAVE_SYNC_OFFER,
        flags,
        sender_peer_id: local_peer_id,
        transfer_id,
        uncompressed_len: bytes.len() as u32,
        compressed_len: wire.len() as u32,
        chunk_count: chunk_count_for_len(wire.len() as u32),
        sha256: digest,
        filename,
        ..SaveSyncPacket::default()
    };
    validate_save_offer(
        &offer.filename,
        offer.uncompressed_len,
        offer.compressed_len,
        offer.chunk_count,
        offer.flags,
    )
    .ok()?;
    if let Ok(mut rt) = SAVE_RT.lock() {
        rt.host_tx = Some(HostTx {
            transfer_id,
            wire,
            flags,
            next_chunk: 0,
            target_peer: peer_id,
        });
        rt.host_save_path = Some(path);
    }
    Some(offer)
}

/// Guest: handle an inbound save-sync packet. Returns packets to send back.
pub fn handle_guest_packet(local_peer_id: u32, pkt: &SaveSyncPacket) -> Vec<SaveSyncPacket> {
    let mut out = Vec::new();
    if !save_sync_enabled() {
        out.push(SaveSyncPacket {
            subkind: SAVE_SYNC_ABORT,
            sender_peer_id: local_peer_id,
            transfer_id: pkt.transfer_id.max(1),
            abort_reason: SAVE_ABORT_DISABLED,
            ..SaveSyncPacket::default()
        });
        return out;
    }
    match pkt.subkind {
        SAVE_SYNC_OFFER => {
            if validate_save_offer(
                &pkt.filename,
                pkt.uncompressed_len,
                pkt.compressed_len,
                pkt.chunk_count,
                pkt.flags,
            )
            .is_err()
            {
                out.push(SaveSyncPacket {
                    subkind: SAVE_SYNC_ABORT,
                    sender_peer_id: local_peer_id,
                    transfer_id: pkt.transfer_id,
                    abort_reason: if pkt.filename.contains("..") {
                        SAVE_ABORT_BAD_NAME
                    } else {
                        SAVE_ABORT_OVERSIZE
                    },
                    ..SaveSyncPacket::default()
                });
                return out;
            }
            let hex = sha256_hex(&pkt.sha256);
            if let Ok(Some(cached)) = load_cached_host_save(&stuff_dir(), &hex) {
                if apply_verified_host_save(&pkt.filename, &cached, &pkt.sha256) {
                    out.push(SaveSyncPacket {
                        subkind: SAVE_SYNC_CACHE_HIT,
                        sender_peer_id: local_peer_id,
                        transfer_id: pkt.transfer_id,
                        sha256: pkt.sha256,
                        ..SaveSyncPacket::default()
                    });
                    return out;
                }
            }
            if let Ok(mut rt) = SAVE_RT.lock() {
                rt.guest_rx = Some(GuestRx {
                    transfer_id: pkt.transfer_id,
                    filename: pkt.filename.clone(),
                    uncompressed_len: pkt.uncompressed_len,
                    compressed_len: pkt.compressed_len,
                    flags: pkt.flags,
                    sha256: pkt.sha256,
                    chunks: vec![None; pkt.chunk_count as usize],
                    started: Some(Instant::now()),
                });
            }
            set_status("Downloading Host save 0%");
            out.push(SaveSyncPacket {
                subkind: SAVE_SYNC_REQUEST,
                flags: pkt.flags,
                sender_peer_id: local_peer_id,
                transfer_id: pkt.transfer_id,
                sha256: pkt.sha256,
                ..SaveSyncPacket::default()
            });
        }
        SAVE_SYNC_CHUNK => {
            let mut finished = None;
            if let Ok(mut rt) = SAVE_RT.lock()
                && let Some(rx) = rt.guest_rx.as_mut()
                && rx.transfer_id == pkt.transfer_id
                && (pkt.chunk_index as usize) < rx.chunks.len()
            {
                rx.chunks[pkt.chunk_index as usize] = Some(pkt.payload.clone());
                let got = rx.chunks.iter().filter(|c| c.is_some()).count();
                let pct = (got * 100) / rx.chunks.len().max(1);
                set_status(format!("Downloading Host save {pct}%"));
                if rx.chunks.iter().all(|c| c.is_some()) {
                    finished = Some(rx.clone());
                }
            }
            if let Some(rx) = finished {
                finish_guest_download(local_peer_id, rx, &mut out);
            }
        }
        SAVE_SYNC_CACHE_HIT | SAVE_SYNC_COMPLETE | SAVE_SYNC_ABORT | SAVE_SYNC_REQUEST => {}
        _ => {}
    }
    out
}

fn finish_guest_download(local_peer_id: u32, rx: GuestRx, out: &mut Vec<SaveSyncPacket>) {
    let Some(wire) = assemble_save_chunks(&rx.chunks, rx.compressed_len) else {
        set_status("Host save transfer incomplete — your saves were not changed");
        return;
    };
    let raw = if (rx.flags & SAVE_SYNC_FLAG_COMPRESSED) != 0 {
        match zlib_decompress(&wire, rx.uncompressed_len as usize) {
            Some(v) => v,
            None => {
                set_status("Host save decompress failed — your saves were not changed");
                return;
            }
        }
    } else {
        wire
    };
    if verify_save_hash(&raw, &rx.sha256).is_err() {
        set_status("Host save hash mismatch — your saves were not changed");
        out.push(SaveSyncPacket {
            subkind: SAVE_SYNC_ABORT,
            sender_peer_id: local_peer_id,
            transfer_id: rx.transfer_id,
            abort_reason: SAVE_ABORT_HASH,
            ..SaveSyncPacket::default()
        });
        return;
    }
    if apply_verified_host_save(&rx.filename, &raw, &rx.sha256) {
        out.push(SaveSyncPacket {
            subkind: SAVE_SYNC_COMPLETE,
            sender_peer_id: local_peer_id,
            transfer_id: rx.transfer_id,
            sha256: rx.sha256,
            ..SaveSyncPacket::default()
        });
    }
    if let Ok(mut rt) = SAVE_RT.lock() {
        rt.guest_rx = None;
    }
}

fn apply_verified_host_save(filename: &str, bytes: &[u8], digest: &[u8; 32]) -> bool {
    if validate_save_payload(bytes).is_err() || sha256(bytes) != *digest {
        set_status("Host save rejected — your saves were not changed");
        return false;
    }
    let dir = stuff_dir();
    if !guest_save_session_active(&dir) {
        // Backup must exist before any live write.
        let Some(profile) = resolve_profile_dir() else {
            set_status("No local profile — Host save kept in isolated cache only");
            let _ = cache_host_save(&dir, &sha256_hex(digest), bytes);
            return false;
        };
        if backup_guest_saves(&dir, &profile).is_err() {
            set_status("Could not protect local saves — Host save not installed");
            return false;
        }
    }
    let Some(profile) = SAVE_RT
        .lock()
        .ok()
        .and_then(|rt| rt.profile_dir.clone())
        .or_else(resolve_profile_dir)
    else {
        return false;
    };
    if install_host_save(&dir, &profile, filename, bytes).is_err() {
        set_status("Host save install failed — restoring your originals");
        let _ = restore_guest_saves(&dir);
        queue_reload(SaveReloadKind::GuestSave);
        return false;
    }
    let _ = cache_host_save(&dir, &sha256_hex(digest), bytes);
    queue_reload(SaveReloadKind::HostSave);
    set_status("Host save ready — loading Host Story world");
    true
}

/// Host: handle guest REQUEST / CACHE_HIT / COMPLETE. Returns chunk packets to send.
pub fn handle_host_packet(local_peer_id: u32, pkt: &SaveSyncPacket) -> Vec<SaveSyncPacket> {
    let mut out = Vec::new();
    if pkt.subkind == SAVE_SYNC_REQUEST {
        let tx = SAVE_RT.lock().ok().and_then(|rt| rt.host_tx.clone());
        let Some(tx) = tx else {
            return out;
        };
        if tx.transfer_id != pkt.transfer_id {
            return out;
        }
        if let Ok(mut rt) = SAVE_RT.lock()
            && let Some(live) = rt.host_tx.as_mut()
        {
            live.next_chunk = 0;
        }
        if let Some(chunks) = split_save_chunks(local_peer_id, tx.transfer_id, tx.flags, &tx.wire) {
            // Pace: first window of 8 chunks; remaining chunks flush from tick.
            for chunk in chunks.into_iter().take(8) {
                out.push(chunk);
            }
            if let Ok(mut rt) = SAVE_RT.lock()
                && let Some(live) = rt.host_tx.as_mut()
            {
                live.next_chunk = 8;
            }
            set_status("Sending Host save to guest");
        }
    }
    out
}

/// Peer currently receiving the Host save, if any.
pub fn host_tx_target_peer() -> Option<u32> {
    SAVE_RT
        .lock()
        .ok()
        .and_then(|rt| rt.host_tx.as_ref().map(|tx| tx.target_peer))
        .filter(|id| *id != 0)
}

/// Host tick: continue paced chunk transmission.
pub fn host_tick_chunks(local_peer_id: u32) -> Vec<SaveSyncPacket> {
    let mut out = Vec::new();
    let Ok(mut rt) = SAVE_RT.lock() else {
        return out;
    };
    let Some(tx) = rt.host_tx.as_mut() else {
        return out;
    };
    let Some(chunks) = split_save_chunks(local_peer_id, tx.transfer_id, tx.flags, &tx.wire) else {
        return out;
    };
    let start = tx.next_chunk as usize;
    if start >= chunks.len() {
        return out;
    }
    let end = (start + 8).min(chunks.len());
    out.extend(chunks[start..end].iter().cloned());
    tx.next_chunk = end as u16;
    out
}

/// Guest tick: abort a stalled transfer without touching originals.
pub fn guest_tick_timeout() {
    let stalled = SAVE_RT.lock().ok().and_then(|rt| {
        rt.guest_rx.as_ref().and_then(|rx| {
            rx.started
                .filter(|t| t.elapsed() > Duration::from_secs(45))
                .map(|_| ())
        })
    });
    if stalled.is_some() {
        if let Ok(mut rt) = SAVE_RT.lock() {
            rt.guest_rx = None;
        }
        set_status("Host save sync timed out — your saves were not changed");
    }
    if guest_save_session_active(&stuff_dir()) {
        let _ = verify_guest_backup_intact(&stuff_dir());
    }
}

/// Test helper: override the discovered profile directory.
#[cfg(test)]
pub fn test_set_profile_dir(dir: PathBuf) {
    if let Ok(mut rt) = SAVE_RT.lock() {
        rt.profile_dir = Some(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn zlib_roundtrip_and_session_restore_reload() {
        let raw = b"SGTA-HOST-SAVE-COMPRESS-ME-PLEASE-0123456789abcdef";
        let comp = zlib_compress(raw);
        let back = zlib_decompress(&comp, raw.len()).unwrap();
        assert_eq!(back, raw);

        let root = std::env::temp_dir().join(format!(
            "menyoo-coop-save-rt-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&root);
        let stuff = root.join("menyooStuff");
        let profile = root.join("profile");
        fs::create_dir_all(&stuff).unwrap();
        fs::create_dir_all(&profile).unwrap();
        let guest = b"GUEST-ORIGINAL-SAVE-BYTES-KEEP-ME!!";
        fs::write(profile.join("SGTA50000"), guest).unwrap();
        crate::config::set_default_stuff_dir(stuff.clone());
        test_set_profile_dir(profile.clone());
        backup_guest_saves(&stuff, &profile).unwrap();
        if let Ok(mut rt) = SAVE_RT.lock() {
            rt.session_guest = true;
            rt.profile_dir = Some(profile.clone());
        }
        let host = b"HOST-WORLD-SAVE-BYTES-FOR-COOP!!!!";
        assert!(apply_verified_host_save("SGTA50000", host, &sha256(host)));
        assert_eq!(fs::read(profile.join("SGTA50000")).unwrap(), host);
        assert_eq!(take_pending_reload(), Some(SaveReloadKind::HostSave));

        end_guest_session_restore_and_reload();
        assert_eq!(fs::read(profile.join("SGTA50000")).unwrap(), guest);
        assert_eq!(take_pending_reload(), Some(SaveReloadKind::GuestSave));
        let _ = fs::remove_dir_all(&root);
    }
}
