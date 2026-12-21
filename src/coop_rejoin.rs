//! Crash-safe last-session persistence and unexpected-disconnect auto-rejoin.
//!
//! `menyooStuff/last_session.json` is flushed immediately on every successful Host/Join so a
//! hard GTA VI crash can still offer **Rejoin Previous Session**. Auto-rejoin only arms after
//! unexpected connection loss — never after a deliberate Leave / Kick / Ban.

use super::*;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const LAST_SESSION_SCHEMA: u32 = 1;
const AUTO_REJOIN_MAX_ATTEMPTS: u8 = 6;
const LAST_SESSION_FILE: &str = "last_session.json";

/// Saved Host/Join details used by auto-rejoin and the Online menu button.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LastSessionRecord {
    pub schema: u32,
    /// `"host"` or `"client"`.
    pub role: String,
    /// `"room"`, `"direct"`, or `"dedicated"`.
    pub mode: String,
    pub room_code: String,
    pub endpoint: String,
    pub password: String,
    pub player_name: String,
    pub player_uid: String,
    pub label: String,
    pub local_relay: bool,
    pub saved_unix: u64,
}

#[derive(Clone, Debug, Default)]
struct AutoRejoinRuntime {
    pending: bool,
    in_flight: bool,
    attempts: u8,
    next_attempt_ms: u64,
    session: Option<LastSessionRecord>,
}

static LAST_SESSION_PATH_OVERRIDE: Mutex<Option<PathBuf>> = Mutex::new(None);
static LAST_JOIN_SECRET: Mutex<String> = Mutex::new(String::new());
static AUTO_REJOIN: Mutex<AutoRejoinRuntime> = Mutex::new(AutoRejoinRuntime {
    pending: false,
    in_flight: false,
    attempts: 0,
    next_attempt_ms: 0,
    session: None,
});
static AUTO_REJOIN_PENDING: AtomicBool = AtomicBool::new(false);
static AUTO_REJOIN_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static AUTO_REJOIN_GEN: AtomicU64 = AtomicU64::new(1);
static AUTO_REJOIN_ATTEMPTS: AtomicU8 = AtomicU8::new(0);

#[cfg(test)]
static AUTO_REJOIN_TEST_ENABLE: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
static AUTO_REJOIN_DRY_RUN: AtomicBool = AtomicBool::new(false);

/// Backoff before attempt `n` (1-based): 1s, 2s, 4s, then 8s.
pub fn auto_rejoin_backoff_ms(attempt: u8) -> u64 {
    match attempt {
        0 | 1 => 1_000,
        2 => 2_000,
        3 => 4_000,
        _ => 8_000,
    }
}

pub fn last_session_path() -> PathBuf {
    if let Ok(guard) = LAST_SESSION_PATH_OVERRIDE.lock()
        && let Some(path) = guard.as_ref()
    {
        return path.clone();
    }
    crate::config::resolve_stuff_dir().join(LAST_SESSION_FILE)
}

#[cfg(test)]
pub fn set_last_session_path_for_test(path: Option<PathBuf>) {
    if let Ok(mut guard) = LAST_SESSION_PATH_OVERRIDE.lock() {
        *guard = path;
    }
}

#[cfg(test)]
pub fn set_auto_rejoin_test_enable(on: bool) {
    AUTO_REJOIN_TEST_ENABLE.store(on, Ordering::Release);
    AUTO_REJOIN_DRY_RUN.store(on, Ordering::Release);
}

pub fn remember_join_secret(secret: &str) {
    if let Ok(mut guard) = LAST_JOIN_SECRET.lock() {
        *guard = crate::config::sanitize_coop_room_password(secret);
    }
}

fn remembered_join_secret() -> String {
    LAST_JOIN_SECRET
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

fn host_room_secret() -> String {
    COOP_ROOM_PASSWORD
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn json_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn encode_last_session(rec: &LastSessionRecord) -> String {
    format!(
        "{{\n  \"schema\": {},\n  \"role\": \"{}\",\n  \"mode\": \"{}\",\n  \"room_code\": \"{}\",\n  \"endpoint\": \"{}\",\n  \"password\": \"{}\",\n  \"player_name\": \"{}\",\n  \"player_uid\": \"{}\",\n  \"label\": \"{}\",\n  \"local_relay\": {},\n  \"saved_unix\": {}\n}}\n",
        rec.schema,
        json_escape(&rec.role),
        json_escape(&rec.mode),
        json_escape(&rec.room_code),
        json_escape(&rec.endpoint),
        json_escape(&rec.password),
        json_escape(&rec.player_name),
        json_escape(&rec.player_uid),
        json_escape(&rec.label),
        if rec.local_relay { "true" } else { "false" },
        rec.saved_unix
    )
}

fn json_string_field(raw: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let start = raw.find(&needle)?;
    let after_key = &raw[start + needle.len()..];
    let colon = after_key.find(':')?;
    let mut rest = after_key[colon + 1..].trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    rest = &rest[1..];
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    let code = u32::from_str_radix(&hex, 16).ok()?;
                    out.push(char::from_u32(code)?);
                }
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

fn json_u64_field(raw: &str, key: &str) -> Option<u64> {
    let needle = format!("\"{key}\"");
    let start = raw.find(&needle)?;
    let after_key = &raw[start + needle.len()..];
    let colon = after_key.find(':')?;
    let rest = after_key[colon + 1..].trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn json_bool_field(raw: &str, key: &str) -> Option<bool> {
    let needle = format!("\"{key}\"");
    let start = raw.find(&needle)?;
    let after_key = &raw[start + needle.len()..];
    let colon = after_key.find(':')?;
    let rest = after_key[colon + 1..].trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

pub fn parse_last_session_json(raw: &str) -> Option<LastSessionRecord> {
    let schema = json_u64_field(raw, "schema").unwrap_or(0) as u32;
    if schema != 0 && schema != LAST_SESSION_SCHEMA {
        return None;
    }
    let role = json_string_field(raw, "role").unwrap_or_default();
    let mode = json_string_field(raw, "mode").unwrap_or_default();
    if role.is_empty() || mode.is_empty() {
        return None;
    }
    Some(LastSessionRecord {
        schema: LAST_SESSION_SCHEMA,
        role,
        mode,
        room_code: json_string_field(raw, "room_code").unwrap_or_default(),
        endpoint: json_string_field(raw, "endpoint").unwrap_or_default(),
        password: json_string_field(raw, "password").unwrap_or_default(),
        player_name: json_string_field(raw, "player_name").unwrap_or_default(),
        player_uid: json_string_field(raw, "player_uid").unwrap_or_default(),
        label: json_string_field(raw, "label").unwrap_or_default(),
        local_relay: json_bool_field(raw, "local_relay").unwrap_or(false),
        saved_unix: json_u64_field(raw, "saved_unix").unwrap_or(0),
    })
}

/// Writes `last_session.json` and flushes it to disk immediately (crash-safe).
pub fn persist_last_session(rec: &LastSessionRecord) -> Result<PathBuf, String> {
    let path = last_session_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create menyooStuff failed: {e}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    let body = encode_last_session(rec);
    {
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| format!("open last_session tmp failed: {e}"))?;
        file.write_all(body.as_bytes())
            .map_err(|e| format!("write last_session tmp failed: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("flush last_session tmp failed: {e}"))?;
    }
    fs::rename(&tmp, &path).map_err(|e| format!("replace last_session.json failed: {e}"))?;
    if let Ok(file) = File::open(&path) {
        let _ = file.sync_all();
    }
    Ok(path)
}

pub fn load_last_session() -> Option<LastSessionRecord> {
    let raw = fs::read_to_string(last_session_path()).ok()?;
    parse_last_session_json(&raw)
}

pub fn last_session_menu_tag() -> Option<String> {
    let rec = load_last_session()?;
    if !rec.label.is_empty() {
        Some(rec.label)
    } else if !rec.room_code.is_empty() {
        Some(rec.room_code)
    } else if !rec.endpoint.is_empty() {
        Some(rec.endpoint)
    } else {
        Some("Saved".to_owned())
    }
}

fn persist_from_runtime(password: &str) {
    let Ok(rt) = COOP_RUNTIME.lock() else {
        return;
    };
    if rt.mode == COOP_MODE_OFF {
        return;
    }
    let role = if rt.mode == COOP_MODE_HOST { "host" } else { "client" };
    let (mode, endpoint, room_code, label) = if rt.is_dedicated_server {
        (
            "dedicated",
            rt.remote_display.clone(),
            String::new(),
            if rt.remote_display.is_empty() {
                "Dedicated Server".to_owned()
            } else {
                format!("Dedicated {}", rt.remote_display)
            },
        )
    } else if !rt.room_code.is_zero() {
        let code = rt.room_code.format_string();
        let ep = if !rt.relay_display.is_empty() {
            rt.relay_display.clone()
        } else {
            configured_relay_addr()
        };
        (
            "room",
            ep,
            code.clone(),
            format!("Room {code}"),
        )
    } else if rt.mode == COOP_MODE_HOST {
        (
            "direct",
            rt.bind_display.clone(),
            String::new(),
            if rt.bind_display.is_empty() {
                "Direct Host".to_owned()
            } else {
                format!("Host {}", rt.bind_display)
            },
        )
    } else {
        (
            "direct",
            rt.remote_display.clone(),
            String::new(),
            if rt.remote_display.is_empty() {
                "Direct Join".to_owned()
            } else {
                format!("Host {}", rt.remote_display)
            },
        )
    };
    let rec = LastSessionRecord {
        schema: LAST_SESSION_SCHEMA,
        role: role.to_owned(),
        mode: mode.to_owned(),
        room_code,
        endpoint,
        password: crate::config::sanitize_coop_room_password(password),
        player_name: rt.player_name.clone(),
        player_uid: rt.dedicated_player_uid.clone(),
        label,
        local_relay: rt.embedded_relay.is_some(),
        saved_unix: unix_now(),
    };
    drop(rt);
    if let Err(err) = persist_last_session(&rec) {
        tracing::warn!("[COOP] Failed to persist last_session.json: {err}");
    }
}

/// Called immediately after a successful Host / Join so a crash still leaves rejoin details.
pub fn persist_active_session() {
    let password = if COOP_MODE.load(Ordering::Relaxed) == COOP_MODE_HOST {
        host_room_secret()
    } else {
        remembered_join_secret()
    };
    persist_from_runtime(&password);
}

fn auto_rejoin_allowed() -> bool {
    #[cfg(test)]
    {
        AUTO_REJOIN_TEST_ENABLE.load(Ordering::Acquire)
    }
    #[cfg(not(test))]
    {
        true
    }
}

fn set_pending_flag(pending: bool) {
    AUTO_REJOIN_PENDING.store(pending, Ordering::Release);
}

pub fn has_pending_auto_rejoin() -> bool {
    AUTO_REJOIN_PENDING.load(Ordering::Acquire) || AUTO_REJOIN_IN_FLIGHT.load(Ordering::Acquire)
}

pub fn auto_rejoin_attempts() -> u8 {
    AUTO_REJOIN_ATTEMPTS.load(Ordering::Relaxed)
}

/// Arms auto-rejoin after unexpected connection loss. No-op when disabled or no saved session.
pub fn arm_auto_rejoin(reason: &str) {
    if !auto_rejoin_allowed() {
        return;
    }
    let Some(session) = load_last_session() else {
        return;
    };
    let now = coop_now_ms();
    if let Ok(mut st) = AUTO_REJOIN.lock() {
        if st.pending || st.in_flight {
            return;
        }
        st.pending = true;
        st.in_flight = false;
        st.attempts = 0;
        st.next_attempt_ms = now.saturating_add(auto_rejoin_backoff_ms(1));
        st.session = Some(session);
    }
    AUTO_REJOIN_ATTEMPTS.store(0, Ordering::Relaxed);
    set_pending_flag(true);
    push_async_toast(
        "Online Co-Op".to_owned(),
        "Connection lost — rejoining…".to_owned(),
    );
    tracing::warn!("[COOP] Unexpected disconnect ({reason}) — auto-rejoin armed");
}

/// Cancels auto-rejoin after a deliberate Leave / new Host / new Join.
pub fn cancel_auto_rejoin(notify: bool) {
    let was_pending = has_pending_auto_rejoin();
    AUTO_REJOIN_GEN.fetch_add(1, Ordering::AcqRel);
    if let Ok(mut st) = AUTO_REJOIN.lock() {
        *st = AutoRejoinRuntime::default();
    }
    AUTO_REJOIN_IN_FLIGHT.store(false, Ordering::Release);
    AUTO_REJOIN_ATTEMPTS.store(0, Ordering::Relaxed);
    set_pending_flag(false);
    if notify && was_pending {
        push_async_toast("Online Co-Op".to_owned(), "Rejoin cancelled.".to_owned());
    }
}

fn disconnect_blocks_auto_rejoin(reason: &str) -> bool {
    let lower = reason.to_ascii_lowercase();
    lower.contains("kicked")
        || lower.contains("banned")
        || lower.contains("host left or disconnected")
}

/// Unexpected teardown helper: persist is already on disk; arm retries unless the drop was deliberate.
pub fn note_unexpected_disconnect(reason: &str) {
    if disconnect_blocks_auto_rejoin(reason) {
        return;
    }
    arm_auto_rejoin(reason);
}

fn rejoin_session_blocking(session: &LastSessionRecord) -> Result<String, String> {
    let name = if session.player_name.trim().is_empty() {
        "Player"
    } else {
        session.player_name.as_str()
    };
    match (session.role.as_str(), session.mode.as_str()) {
        ("host", "room") if session.local_relay => {
            start_local_relay_and_create_room(name).map(|(code, _)| code)
        }
        ("host", "room") => create_room(&session.endpoint, name),
        ("host", "direct") => host_lobby(0, name),
        ("client", "dedicated") => join_dedicated_server(
            &session.endpoint,
            name,
            &session.password,
            &session.player_uid,
        ),
        ("client", "direct") => join_lobby(&session.endpoint, name),
        ("client", _) if !session.password.is_empty() => join_room_by_code_with_secret(
            &session.endpoint,
            &session.room_code,
            Some(&session.password),
            name,
        ),
        ("client", _) => join_room_by_code(&session.endpoint, &session.room_code, name),
        _ => Err("Saved session is incomplete.".to_owned()),
    }
}

fn finish_rejoin_success() {
    if let Ok(mut st) = AUTO_REJOIN.lock() {
        *st = AutoRejoinRuntime::default();
    }
    AUTO_REJOIN_IN_FLIGHT.store(false, Ordering::Release);
    AUTO_REJOIN_ATTEMPTS.store(0, Ordering::Relaxed);
    set_pending_flag(false);
    persist_active_session();
    push_async_toast("Online Co-Op".to_owned(), "Rejoined session!".to_owned());
}

fn finish_rejoin_exhausted() {
    if let Ok(mut st) = AUTO_REJOIN.lock() {
        *st = AutoRejoinRuntime::default();
    }
    AUTO_REJOIN_IN_FLIGHT.store(false, Ordering::Release);
    set_pending_flag(false);
    push_async_toast(
        "Online Co-Op".to_owned(),
        "Could not rejoin. Use Rejoin Previous Session.".to_owned(),
    );
}

fn spawn_rejoin_attempt(session: LastSessionRecord, attempt: u8, epoch: u64) {
    AUTO_REJOIN_IN_FLIGHT.store(true, Ordering::Release);
    std::thread::spawn(move || {
        if AUTO_REJOIN_GEN.load(Ordering::Acquire) != epoch {
            AUTO_REJOIN_IN_FLIGHT.store(false, Ordering::Release);
            return;
        }
        #[cfg(test)]
        let result = if AUTO_REJOIN_DRY_RUN.load(Ordering::Acquire) {
            Err("dry-run".to_owned())
        } else {
            rejoin_session_blocking(&session)
        };
        #[cfg(not(test))]
        let result = rejoin_session_blocking(&session);

        if AUTO_REJOIN_GEN.load(Ordering::Acquire) != epoch {
            AUTO_REJOIN_IN_FLIGHT.store(false, Ordering::Release);
            return;
        }
        match result {
            Ok(_) => finish_rejoin_success(),
            Err(err) => {
                tracing::warn!("[COOP] Auto-rejoin attempt {attempt}/{AUTO_REJOIN_MAX_ATTEMPTS} failed: {err}");
                AUTO_REJOIN_IN_FLIGHT.store(false, Ordering::Release);
                if attempt >= AUTO_REJOIN_MAX_ATTEMPTS {
                    finish_rejoin_exhausted();
                } else if let Ok(mut st) = AUTO_REJOIN.lock() {
                    st.in_flight = false;
                    st.pending = true;
                    st.next_attempt_ms =
                        coop_now_ms().saturating_add(auto_rejoin_backoff_ms(attempt.saturating_add(1)));
                    set_pending_flag(true);
                }
            }
        }
    });
}

/// Pumps scheduled auto-rejoin attempts. Safe to call while offline.
pub fn tick_auto_rejoin() {
    if !has_pending_auto_rejoin() || is_active() || is_connecting() {
        if is_active() && has_pending_auto_rejoin() && !AUTO_REJOIN_IN_FLIGHT.load(Ordering::Acquire)
        {
            finish_rejoin_success();
        }
        return;
    }
    if AUTO_REJOIN_IN_FLIGHT.load(Ordering::Acquire) {
        return;
    }
    let now = coop_now_ms();
    let mut launch: Option<(LastSessionRecord, u8, u64)> = None;
    if let Ok(mut st) = AUTO_REJOIN.lock() {
        if !st.pending || st.in_flight || now < st.next_attempt_ms {
            return;
        }
        let Some(session) = st.session.clone() else {
            *st = AutoRejoinRuntime::default();
            set_pending_flag(false);
            return;
        };
        st.attempts = st.attempts.saturating_add(1);
        st.in_flight = true;
        st.pending = true;
        AUTO_REJOIN_ATTEMPTS.store(st.attempts, Ordering::Relaxed);
        launch = Some((session, st.attempts, AUTO_REJOIN_GEN.load(Ordering::Acquire)));
    }
    if let Some((session, attempt, epoch)) = launch {
        push_async_toast(
            "Online Co-Op".to_owned(),
            format!("Rejoining… ({attempt}/{AUTO_REJOIN_MAX_ATTEMPTS})"),
        );
        spawn_rejoin_attempt(session, attempt, epoch);
    }
}

/// 1-click Online menu action: rejoin the crash-saved session immediately.
pub fn start_rejoin_previous_session_async() -> bool {
    let Some(session) = load_last_session() else {
        push_async_toast(
            "Online Co-Op".to_owned(),
            "No previous session saved yet.".to_owned(),
        );
        return false;
    };
    cancel_auto_rejoin(false);
    if COOP_CONNECTING.swap(true, Ordering::AcqRel) {
        return false;
    }
    std::thread::spawn(move || {
        match rejoin_session_blocking(&session) {
            Ok(_) => {
                persist_active_session();
                push_async_toast("Online Co-Op".to_owned(), "Rejoined session!".to_owned());
            }
            Err(e) => push_async_toast("Rejoin Failed".to_owned(), e),
        }
        COOP_CONNECTING.store(false, Ordering::Release);
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_session_path() -> PathBuf {
        std::env::temp_dir().join(format!(
            "menyoo_last_session_{}_{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ))
    }

    #[test]
    fn last_session_json_roundtrip_and_immediate_flush() {
        let _guard = crate::TEST_INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = temp_session_path();
        set_last_session_path_for_test(Some(path.clone()));
        let rec = LastSessionRecord {
            schema: 1,
            role: "client".into(),
            mode: "room".into(),
            room_code: "K7M-9P2".into(),
            endpoint: "127.0.0.1:27019".into(),
            password: "s3cret".into(),
            player_name: "Sverre".into(),
            player_uid: String::new(),
            label: "Room K7M-9P2".into(),
            local_relay: false,
            saved_unix: 1_777_000_000,
        };
        persist_last_session(&rec).expect("persist");
        assert!(path.exists(), "last_session.json must exist immediately after persist");
        let loaded = load_last_session().expect("load");
        assert_eq!(loaded, rec);
        assert_eq!(last_session_menu_tag().as_deref(), Some("Room K7M-9P2"));
        let _ = fs::remove_file(&path);
        set_last_session_path_for_test(None);
    }

    #[test]
    fn auto_rejoin_state_transitions_backoff_cancel_and_exhaust() {
        let _guard = crate::TEST_INPUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = temp_session_path();
        set_last_session_path_for_test(Some(path.clone()));
        set_auto_rejoin_test_enable(true);
        cancel_auto_rejoin(false);

        persist_last_session(&LastSessionRecord {
            schema: 1,
            role: "client".into(),
            mode: "room".into(),
            room_code: "AAA-BBB".into(),
            endpoint: "127.0.0.1:27019".into(),
            password: String::new(),
            player_name: "Tester".into(),
            player_uid: String::new(),
            label: "Room AAA-BBB".into(),
            local_relay: false,
            saved_unix: 1,
        })
        .expect("persist");

        note_unexpected_disconnect("You were kicked from this lobby by the host.");
        assert!(!has_pending_auto_rejoin(), "kick must not auto-rejoin");

        note_unexpected_disconnect("Lost connection to relay room — disconnected cleanly.");
        assert!(has_pending_auto_rejoin(), "unexpected loss must arm auto-rejoin");
        assert_eq!(auto_rejoin_attempts(), 0);
        assert_eq!(auto_rejoin_backoff_ms(1), 1_000);
        assert_eq!(auto_rejoin_backoff_ms(2), 2_000);
        assert_eq!(auto_rejoin_backoff_ms(3), 4_000);
        assert_eq!(auto_rejoin_backoff_ms(4), 8_000);

        cancel_auto_rejoin(true);
        assert!(!has_pending_auto_rejoin(), "manual cancel must stop retries");

        note_unexpected_disconnect("Host timed out.");
        assert!(has_pending_auto_rejoin());
        // Force the first attempt immediately.
        if let Ok(mut st) = AUTO_REJOIN.lock() {
            st.next_attempt_ms = 0;
        }
        tick_auto_rejoin();
        std::thread::sleep(Duration::from_millis(40));
        assert!(auto_rejoin_attempts() >= 1);

        // Exhaust remaining dry-run attempts.
        for _ in 0..12 {
            if let Ok(mut st) = AUTO_REJOIN.lock() {
                st.next_attempt_ms = 0;
                st.in_flight = false;
            }
            AUTO_REJOIN_IN_FLIGHT.store(false, Ordering::Release);
            tick_auto_rejoin();
            std::thread::sleep(Duration::from_millis(20));
            if !has_pending_auto_rejoin() {
                break;
            }
        }
        assert!(
            !has_pending_auto_rejoin(),
            "retries must stop after the backoff budget is exhausted"
        );

        let _ = fs::remove_file(&path);
        set_auto_rejoin_test_enable(false);
        set_last_session_path_for_test(None);
        cancel_auto_rejoin(false);
    }
}
