//! Guest save protection for Story Co-Op.
//!
//! Safety invariant: a joining guest's original story saves are copied to an
//! isolated backup and recorded in a durable recovery sentinel *before* any Host
//! save is installed. Restore runs on normal leave, Host disconnect, and on the
//! next startup if a crash left the sentinel behind. Autosave during the session
//! can only rewrite the live co-op slot; restore always puts the originals back.

use std::borrow::ToOwned;
use std::format;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::string::String;
use std::time::SystemTime;
use std::vec::Vec;

use crate::save_sync::{
    is_safe_save_filename, sha256, sha256_hex, validate_save_payload, SAVE_SYNC_MAX_UNCOMPRESSED,
};

/// Durable sentinel filename written beside the guest backup.
pub const RECOVERY_SENTINEL_NAME: &str = "RECOVERY.sentinel";
/// Isolated directory (under `menyooStuff`) that holds Host saves + guest backups.
pub const COOP_SAVE_DIR_NAME: &str = "coop_saves";
/// Isolated Host-save slot name (never a guest personal filename).
pub const HOST_SLOT_NAME: &str = "host_story.save";
/// Reload request written after a save switch so the main thread can reload in-game.
pub const RELOAD_REQUEST_NAME: &str = "RELOAD.request";

const SENTINEL_MAGIC: &str = "MENYOO_COOP_SAVE_RECOVERY_V1";

/// One backed-up guest save file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestSaveFile {
    pub name: String,
    pub sha256_hex: String,
    pub size: u64,
}

/// Parsed recovery sentinel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryManifest {
    pub profile_dir: PathBuf,
    pub backup_dir: PathBuf,
    pub files: Vec<GuestSaveFile>,
    pub host_installed: bool,
}

/// Reload target after a save switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveReloadKind {
    HostSave,
    GuestSave,
}

/// Result of a restore pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreReport {
    pub restored_files: usize,
    pub reload: SaveReloadKind,
}

/// Returns true when `name` is a live GTA story save (`SGTA#####` / `.bak`).
pub fn is_story_save_filename(name: &str) -> bool {
    is_safe_save_filename(name) && name != HOST_SLOT_NAME
}

/// Locates candidate GTA story-save profile directories.
///
/// Honors `MENYOO_GTA_SAVE_DIR` first (tests / portable installs), then the
/// standard Documents Rockstar profile folders used by Legacy and Enhanced.
pub fn discover_save_profile_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(override_dir) = std::env::var("MENYOO_GTA_SAVE_DIR") {
        let p = PathBuf::from(override_dir);
        if p.is_dir() {
            out.push(p);
            return out;
        }
    }
    let mut roots = Vec::new();
    if let Some(docs) = documents_dir() {
        roots.push(docs.join("Rockstar Games").join("GTA V").join("Profiles"));
        roots.push(
            docs.join("Rockstar Games")
                .join("GTAV Enhanced")
                .join("Profiles"),
        );
        roots.push(
            docs.join("Rockstar Games")
                .join("GTA V Enhanced")
                .join("Profiles"),
        );
    }
    for root in roots {
        if let Ok(rd) = fs::read_dir(&root) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_dir() && profile_has_story_saves(&p) {
                    out.push(p);
                }
            }
        }
    }
    out
}

fn documents_dir() -> Option<PathBuf> {
    if let Ok(user) = std::env::var("USERPROFILE") {
        let docs = PathBuf::from(user).join("Documents");
        if docs.is_dir() {
            return Some(docs);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let docs = PathBuf::from(home).join("Documents");
        if docs.is_dir() {
            return Some(docs);
        }
    }
    None
}

fn profile_has_story_saves(dir: &Path) -> bool {
    list_story_saves(dir).map(|v| !v.is_empty()).unwrap_or(false)
}

/// Lists story-save files in `dir` (non-recursive).
pub fn list_story_saves(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    for ent in fs::read_dir(dir)? {
        let ent = ent?;
        let path = ent.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_story_save_filename(name) {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

/// Picks the most recently modified story save in `dir` as the active slot.
pub fn find_active_save(dir: &Path) -> io::Result<Option<PathBuf>> {
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for path in list_story_saves(dir)? {
        let modified = fs::metadata(&path)?.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        match &best {
            Some((t, _)) if modified <= *t => {}
            _ => best = Some((modified, path)),
        }
    }
    Ok(best.map(|(_, p)| p))
}

/// Reads a save file after size + payload validation.
pub fn read_validated_save(path: &Path) -> io::Result<Vec<u8>> {
    let meta = fs::metadata(path)?;
    if meta.len() > u64::from(SAVE_SYNC_MAX_UNCOMPRESSED) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "save exceeds size cap",
        ));
    }
    let bytes = fs::read(path)?;
    validate_save_payload(&bytes).map_err(|e| {
        io::Error::new(io::ErrorKind::InvalidData, format!("invalid save payload: {e:?}"))
    })?;
    Ok(bytes)
}

fn coop_root(stuff_dir: &Path) -> PathBuf {
    stuff_dir.join(COOP_SAVE_DIR_NAME)
}

fn sentinel_path(stuff_dir: &Path) -> PathBuf {
    coop_root(stuff_dir).join(RECOVERY_SENTINEL_NAME)
}

fn reload_request_path(stuff_dir: &Path) -> PathBuf {
    coop_root(stuff_dir).join(RELOAD_REQUEST_NAME)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

fn encode_manifest(m: &RecoveryManifest) -> String {
    let mut s = String::new();
    s.push_str(SENTINEL_MAGIC);
    s.push('\n');
    s.push_str(&format!("profile_dir={}\n", m.profile_dir.display()));
    s.push_str(&format!("backup_dir={}\n", m.backup_dir.display()));
    s.push_str(&format!(
        "host_installed={}\n",
        if m.host_installed { 1 } else { 0 }
    ));
    s.push_str(&format!("file_count={}\n", m.files.len()));
    for f in &m.files {
        s.push_str(&format!(
            "file={} sha256={} size={}\n",
            f.name, f.sha256_hex, f.size
        ));
    }
    s
}

fn parse_manifest(text: &str) -> Option<RecoveryManifest> {
    let mut lines = text.lines();
    if lines.next()? != SENTINEL_MAGIC {
        return None;
    }
    let mut profile_dir = None;
    let mut backup_dir = None;
    let mut host_installed = false;
    let mut files = Vec::new();
    for line in lines {
        if let Some(v) = line.strip_prefix("profile_dir=") {
            profile_dir = Some(PathBuf::from(v));
        } else if let Some(v) = line.strip_prefix("backup_dir=") {
            backup_dir = Some(PathBuf::from(v));
        } else if let Some(v) = line.strip_prefix("host_installed=") {
            host_installed = v.trim() == "1";
        } else if let Some(v) = line.strip_prefix("file=") {
            let mut parts = v.split_whitespace();
            let name = parts.next()?.to_owned();
            if !is_story_save_filename(&name) {
                return None;
            }
            let sha = parts
                .next()
                .and_then(|p| p.strip_prefix("sha256="))?
                .to_owned();
            let size = parts
                .next()
                .and_then(|p| p.strip_prefix("size="))?
                .parse()
                .ok()?;
            files.push(GuestSaveFile {
                name,
                sha256_hex: sha,
                size,
            });
        }
    }
    Some(RecoveryManifest {
        profile_dir: profile_dir?,
        backup_dir: backup_dir?,
        files,
        host_installed,
    })
}

/// Backs up every guest story save and writes a durable sentinel.
/// Does **not** modify the live profile. Safe to call before any Host bytes land.
pub fn backup_guest_saves(stuff_dir: &Path, profile_dir: &Path) -> io::Result<RecoveryManifest> {
    let saves = list_story_saves(profile_dir)?;
    if saves.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no guest story saves found",
        ));
    }
    let backup_dir = coop_root(stuff_dir).join("guest_backup");
    if backup_dir.exists() {
        fs::remove_dir_all(&backup_dir)?;
    }
    fs::create_dir_all(&backup_dir)?;
    let mut files = Vec::new();
    for src in saves {
        let name = src
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad save name"))?
            .to_owned();
        if !is_story_save_filename(&name) {
            continue;
        }
        let bytes = fs::read(&src)?;
        let digest = sha256_hex(&sha256(&bytes));
        let dst = backup_dir.join(&name);
        atomic_write(&dst, &bytes)?;
        let verify = fs::read(&dst)?;
        if sha256(&verify) != sha256(&bytes) {
            return Err(io::Error::other("backup hash mismatch"));
        }
        files.push(GuestSaveFile {
            name,
            sha256_hex: digest,
            size: bytes.len() as u64,
        });
    }
    let manifest = RecoveryManifest {
        profile_dir: profile_dir.to_path_buf(),
        backup_dir,
        files,
        host_installed: false,
    };
    atomic_write(sentinel_path(stuff_dir).as_path(), encode_manifest(&manifest).as_bytes())?;
    Ok(manifest)
}

/// Installs a verified Host save into the isolated co-op slot and the live
/// profile **only after** a sentinel exists. Guest originals stay in backup.
pub fn install_host_save(
    stuff_dir: &Path,
    profile_dir: &Path,
    host_filename: &str,
    host_bytes: &[u8],
) -> io::Result<PathBuf> {
    validate_save_payload(host_bytes).map_err(|e| {
        io::Error::new(io::ErrorKind::InvalidData, format!("invalid host save: {e:?}"))
    })?;
    if !is_safe_save_filename(host_filename) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsafe host save filename",
        ));
    }
    let sentinel = sentinel_path(stuff_dir);
    let text = fs::read_to_string(&sentinel)?;
    let mut manifest = parse_manifest(&text)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "corrupt recovery sentinel"))?;
    if manifest.profile_dir != profile_dir {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "sentinel profile mismatch",
        ));
    }
    // Isolated slot first — never the only copy of guest data.
    let isolated = coop_root(stuff_dir).join("host_active").join(HOST_SLOT_NAME);
    atomic_write(&isolated, host_bytes)?;

    // Live slot: overwrite only the active story save name the Host advertised,
    // or the guest's current active slot. Originals remain in backup.
    let live_name = if is_story_save_filename(host_filename) {
        host_filename.to_owned()
    } else {
        find_active_save(profile_dir)?
            .and_then(|p| p.file_name().and_then(|n| n.to_str()).map(|s| s.to_owned()))
            .unwrap_or_else(|| "SGTA50000".to_owned())
    };
    if !is_story_save_filename(&live_name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "refusing to write non-save live slot",
        ));
    }
    atomic_write(&profile_dir.join(&live_name), host_bytes)?;
    manifest.host_installed = true;
    atomic_write(&sentinel, encode_manifest(&manifest).as_bytes())?;
    write_reload_request(stuff_dir, SaveReloadKind::HostSave)?;
    Ok(isolated)
}

/// Caches a verified Host save by SHA-256 so unchanged re-joins skip download.
pub fn cache_host_save(stuff_dir: &Path, digest_hex: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    if digest_hex.len() != 64 || !digest_hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad cache key"));
    }
    validate_save_payload(bytes).map_err(|e| {
        io::Error::new(io::ErrorKind::InvalidData, format!("invalid cache payload: {e:?}"))
    })?;
    let path = coop_root(stuff_dir)
        .join("cache")
        .join(format!("{digest_hex}.sav"));
    atomic_write(&path, bytes)?;
    Ok(path)
}

/// Loads a cached Host save if the digest matches.
pub fn load_cached_host_save(stuff_dir: &Path, digest_hex: &str) -> io::Result<Option<Vec<u8>>> {
    let path = coop_root(stuff_dir)
        .join("cache")
        .join(format!("{digest_hex}.sav"));
    if !path.is_file() {
        return Ok(None);
    }
    let bytes = read_validated_save(&path)?;
    if sha256_hex(&sha256(&bytes)) != digest_hex {
        return Ok(None);
    }
    Ok(Some(bytes))
}

/// Restores guest originals from backup and clears the sentinel.
/// Idempotent: missing sentinel is a no-op success.
pub fn restore_guest_saves(stuff_dir: &Path) -> io::Result<Option<RestoreReport>> {
    let sentinel = sentinel_path(stuff_dir);
    if !sentinel.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&sentinel)?;
    let manifest = parse_manifest(&text)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "corrupt recovery sentinel"))?;
    let mut restored = 0usize;
    for file in &manifest.files {
        if !is_story_save_filename(&file.name) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "sentinel listed unsafe filename",
            ));
        }
        let src = manifest.backup_dir.join(&file.name);
        let bytes = fs::read(&src)?;
        if bytes.len() as u64 != file.size || sha256_hex(&sha256(&bytes)) != file.sha256_hex {
            return Err(io::Error::other("backup file failed integrity check"));
        }
        atomic_write(&manifest.profile_dir.join(&file.name), &bytes)?;
        restored += 1;
    }
    // Remove any live story-save files that were not part of the original guest set
    // (Host slot names / co-op autosaves) so the profile matches the backup exactly.
    if let Ok(live) = list_story_saves(&manifest.profile_dir) {
        for path in live {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !manifest.files.iter().any(|f| f.name == name) {
                let _ = fs::remove_file(&path);
            }
        }
    }
    write_reload_request(stuff_dir, SaveReloadKind::GuestSave)?;
    let _ = fs::remove_file(&sentinel);
    Ok(Some(RestoreReport {
        restored_files: restored,
        reload: SaveReloadKind::GuestSave,
    }))
}

/// Startup / init crash recovery. Must run before anything else touches saves.
pub fn recover_guest_saves_on_startup(stuff_dir: &Path) -> io::Result<Option<RestoreReport>> {
    restore_guest_saves(stuff_dir)
}

/// True while a co-op save session sentinel is present (autosave must not be
/// treated as the guest's personal progress).
pub fn guest_save_session_active(stuff_dir: &Path) -> bool {
    sentinel_path(stuff_dir).is_file()
}

/// Writes a durable reload request consumed by the main-thread tick.
pub fn write_reload_request(stuff_dir: &Path, kind: SaveReloadKind) -> io::Result<()> {
    let tag = match kind {
        SaveReloadKind::HostSave => "host",
        SaveReloadKind::GuestSave => "guest",
    };
    atomic_write(
        reload_request_path(stuff_dir).as_path(),
        format!("MENYOO_COOP_RELOAD_V1\nkind={tag}\n").as_bytes(),
    )
}

/// Takes a pending reload request, if any.
pub fn take_reload_request(stuff_dir: &Path) -> Option<SaveReloadKind> {
    let path = reload_request_path(stuff_dir);
    let text = fs::read_to_string(&path).ok()?;
    let _ = fs::remove_file(&path);
    if text.contains("kind=host") {
        Some(SaveReloadKind::HostSave)
    } else if text.contains("kind=guest") {
        Some(SaveReloadKind::GuestSave)
    } else {
        None
    }
}

/// During an active co-op session, re-assert that the guest backup is intact.
/// Autosave may rewrite live slots; originals in backup must stay unchanged.
pub fn verify_guest_backup_intact(stuff_dir: &Path) -> io::Result<bool> {
    let sentinel = sentinel_path(stuff_dir);
    if !sentinel.is_file() {
        return Ok(true);
    }
    let text = fs::read_to_string(&sentinel)?;
    let manifest = parse_manifest(&text)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "corrupt recovery sentinel"))?;
    for file in &manifest.files {
        let bytes = fs::read(manifest.backup_dir.join(&file.name))?;
        if sha256_hex(&sha256(&bytes)) != file.sha256_hex {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let p = std::env::temp_dir().join(format!("menyoo-guest-save-{tag}-{nanos}"));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn write_save(dir: &Path, name: &str, body: &[u8]) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(name), body).unwrap();
    }

    #[test]
    fn guest_saves_survive_host_install_leave_and_crash() {
        let root = temp_root("roundtrip");
        let stuff = root.join("menyooStuff");
        let profile = root.join("profile");
        let guest_a = b"GUEST-SAVE-ORIGINAL-SLOT-00-DATA!!!!";
        let guest_b = b"GUEST-SAVE-ORIGINAL-SLOT-03-DATA!!!!";
        write_save(&profile, "SGTA50000", guest_a);
        write_save(&profile, "SGTA50003", guest_b);

        let manifest = backup_guest_saves(&stuff, &profile).unwrap();
        assert_eq!(manifest.files.len(), 2);
        assert!(guest_save_session_active(&stuff));

        let host = b"HOST-SAVE-STORY-WORLD-STATE-BYTES!!!!";
        install_host_save(&stuff, &profile, "SGTA50000", host).unwrap();
        assert_eq!(fs::read(profile.join("SGTA50000")).unwrap(), host);
        // Guest originals remain untouched in backup.
        assert_eq!(
            fs::read(stuff.join("coop_saves/guest_backup/SGTA50000")).unwrap(),
            guest_a
        );
        assert_eq!(fs::read(profile.join("SGTA50003")).unwrap(), guest_b);

        // Simulated co-op autosave overwrites the live slot only.
        write_save(&profile, "SGTA50000", b"COOP-AUTOSAVE-MUST-NOT-KEEP-GUEST!!");
        assert!(verify_guest_backup_intact(&stuff).unwrap());

        let report = restore_guest_saves(&stuff).unwrap().unwrap();
        assert_eq!(report.restored_files, 2);
        assert_eq!(report.reload, SaveReloadKind::GuestSave);
        assert_eq!(fs::read(profile.join("SGTA50000")).unwrap(), guest_a);
        assert_eq!(fs::read(profile.join("SGTA50003")).unwrap(), guest_b);
        assert!(!guest_save_session_active(&stuff));
        assert_eq!(
            take_reload_request(&stuff),
            Some(SaveReloadKind::GuestSave)
        );

        // Crash path: backup + install, then "crash" without restore; startup recovers.
        backup_guest_saves(&stuff, &profile).unwrap();
        install_host_save(&stuff, &profile, "SGTA50000", host).unwrap();
        write_save(&profile, "SGTA50000", b"CRASHED-MID-COOP-HOST-WORLD-BYTES!!");
        let recovered = recover_guest_saves_on_startup(&stuff).unwrap().unwrap();
        assert_eq!(recovered.restored_files, 2);
        assert_eq!(fs::read(profile.join("SGTA50000")).unwrap(), guest_a);
        assert_eq!(fs::read(profile.join("SGTA50003")).unwrap(), guest_b);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn failed_or_partial_transfer_never_touches_guest_saves() {
        let root = temp_root("partial");
        let stuff = root.join("menyooStuff");
        let profile = root.join("profile");
        let guest = b"GUEST-SAVE-MUST-STAY-UNTOUCHED!!!!!";
        write_save(&profile, "SGTA50001", guest);

        // No backup yet: install must refuse and leave the guest file alone.
        let err = install_host_save(&stuff, &profile, "SGTA50001", b"HOST-SAVE-BYTES-SHOULD-NOT-LAND!!");
        assert!(err.is_err());
        assert_eq!(fs::read(profile.join("SGTA50001")).unwrap(), guest);

        backup_guest_saves(&stuff, &profile).unwrap();
        // Path-traversal filename rejected.
        assert!(install_host_save(&stuff, &profile, "../SGTA50001", b"HOST-SAVE-BYTES-SHOULD-NOT-LAND!!").is_err());
        assert_eq!(fs::read(profile.join("SGTA50001")).unwrap(), guest);
        // Executable payload rejected.
        assert!(install_host_save(&stuff, &profile, "SGTA50001", b"MZ\x90\x00not-a-real-save-file!!!!").is_err());
        assert_eq!(fs::read(profile.join("SGTA50001")).unwrap(), guest);

        restore_guest_saves(&stuff).unwrap();
        assert_eq!(fs::read(profile.join("SGTA50001")).unwrap(), guest);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hash_cache_skips_unchanged_host_save() {
        let root = temp_root("cache");
        let stuff = root.join("menyooStuff");
        let bytes = b"HOST-SAVE-CACHE-PAYLOAD-BYTES!!!!!!";
        let hex = sha256_hex(&sha256(bytes));
        cache_host_save(&stuff, &hex, bytes).unwrap();
        let loaded = load_cached_host_save(&stuff, &hex).unwrap().unwrap();
        assert_eq!(loaded, bytes);
        let _ = fs::remove_dir_all(&root);
    }
}
