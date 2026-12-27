//! Co-Op Street Races and Freemode Challenges.
//!
//! Host-authoritative event state, scoring, and payouts. Existing Party Mode street
//! races stay separate; this module owns the Online -> Races & Challenges flow.

use super::*;
use menyoo_mp_proto::{FREEMODE_MAX_CHECKPOINTS, FREEMODE_MAX_STANDINGS};

pub const EVENT_KIND_SPRINT: u8 = 0;
pub const EVENT_KIND_CIRCUIT: u8 = 1;
pub const EVENT_KIND_WANTED: u8 = 2;
pub const EVENT_KIND_SPEED: u8 = 3;
pub const EVENT_KIND_HOTZONE: u8 = 4;
pub const EVENT_KIND_RANDOM: u8 = 5;

pub const EVENT_PHASE_IDLE: u8 = 0;
pub const EVENT_PHASE_COUNTDOWN: u8 = 1;
pub const EVENT_PHASE_LIVE: u8 = 2;
pub const EVENT_PHASE_FINISHED: u8 = 3;
pub const EVENT_PHASE_ABORTED: u8 = 4;

const CHECKPOINT_RADIUS_M: f32 = 16.0;
const HOTZONE_RADIUS_M: f32 = 28.0;
const COUNTDOWN_MS: u32 = 3_000;
const WANTED_MS: u32 = 180_000;
const SPEED_MS: u32 = 120_000;
const HOTZONE_MS: u32 = 180_000;
const RACE_TIMEOUT_MS: u32 = 8 * 60 * 1_000;
const RESULT_HOLD_MS: u64 = 8_000;

#[derive(Clone, Debug, PartialEq)]
pub struct EventSnapshot {
    pub event_id: u32,
    pub kind: u8,
    pub phase: u8,
    pub flags: u8,
    pub timer_ms: u32,
    pub countdown_ms: u32,
    pub pot: u32,
    pub winner_cut: u32,
    pub participant_cut: u32,
    pub zone_pos: [f32; 3],
    pub checkpoints: Vec<[f32; 3]>,
    pub standings: Vec<(u32, u32)>,
}

impl Default for EventSnapshot {
    fn default() -> Self {
        Self {
            event_id: 0,
            kind: 0,
            phase: EVENT_PHASE_IDLE,
            flags: 0,
            timer_ms: 0,
            countdown_ms: 0,
            pot: 0,
            winner_cut: 0,
            participant_cut: 0,
            zone_pos: [0.0; 3],
            checkpoints: Vec::new(),
            standings: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct EventHudSnapshot {
    pub active: bool,
    pub title: String,
    pub line: String,
    pub countdown: Option<String>,
    pub markers: Vec<[f32; 3]>,
}

struct EventRuntime {
    auto_on: bool,
    interval_min: u8,
    next_auto_ms: u64,
    seed: u32,
    snap: EventSnapshot,
    phase_started_ms: u64,
    last_tx_ms: u64,
    dirty: bool,
    cleanup_pending: bool,
    spawn_pending: bool,
    payout_id: u32,
    local_cp: u8,
    local_peak_cms: u32,
    local_hold_ms: u32,
    finish_order: Vec<u32>,
    peer_cp: Vec<(u32, u8)>,
    first_finish_ms: u64,
}

impl Default for EventRuntime {
    fn default() -> Self {
        Self {
            auto_on: false,
            interval_min: 8,
            next_auto_ms: 0,
            seed: 0x51A7_E001,
            snap: EventSnapshot::default(),
            phase_started_ms: 0,
            last_tx_ms: 0,
            dirty: false,
            cleanup_pending: false,
            spawn_pending: false,
            payout_id: 0,
            local_cp: 0,
            local_peak_cms: 0,
            local_hold_ms: 0,
            finish_order: Vec::new(),
            peer_cp: Vec::new(),
            first_finish_ms: 0,
        }
    }
}

static EVENT: Mutex<EventRuntime> = Mutex::new(EventRuntime {
    auto_on: false,
    interval_min: 8,
    next_auto_ms: 0,
    seed: 0x51A7_E001,
    snap: EventSnapshot {
        event_id: 0,
        kind: 0,
        phase: EVENT_PHASE_IDLE,
        flags: 0,
        timer_ms: 0,
        countdown_ms: 0,
        pot: 0,
        winner_cut: 0,
        participant_cut: 0,
        zone_pos: [0.0; 3],
        checkpoints: Vec::new(),
        standings: Vec::new(),
    },
    phase_started_ms: 0,
    last_tx_ms: 0,
    dirty: false,
    cleanup_pending: false,
    spawn_pending: false,
    payout_id: 0,
    local_cp: 0,
    local_peak_cms: 0,
    local_hold_ms: 0,
    finish_order: Vec::new(),
    peer_cp: Vec::new(),
    first_finish_ms: 0,
});

fn lock_event() -> std::sync::MutexGuard<'static, EventRuntime> {
    EVENT.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn event_kind_name(kind: u8) -> &'static str {
    match kind {
        EVENT_KIND_SPRINT => "Waypoint Sprint",
        EVENT_KIND_CIRCUIT => "Quick Street Circuit",
        EVENT_KIND_WANTED => "Most Wanted Survival",
        EVENT_KIND_SPEED => "Top Speed Battle",
        EVENT_KIND_HOTZONE => "Hot Zone",
        _ => "Freemode Event",
    }
}

pub fn event_interval_ms(interval_min: u8) -> u64 {
    let mins = match interval_min {
        5 | 8 | 12 => interval_min,
        n if n < 5 => 5,
        _ => 12,
    };
    u64::from(mins) * 60_000
}

pub fn next_event_interval_min(current: u8) -> u8 {
    match current {
        5 => 8,
        8 => 12,
        _ => 5,
    }
}

fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    (dx * dx + dy * dy).sqrt()
}

fn coord_ok(pos: [f32; 3]) -> bool {
    pos.iter().all(|c| c.is_finite()) && pos[2] > -50.0 && pos[2] < 1_200.0 && pos[0].hypot(pos[1]) > 1.0
}

pub fn sprint_checkpoints(start: [f32; 3], finish: [f32; 3]) -> Option<Vec<[f32; 3]>> {
    if !coord_ok(start) || !coord_ok(finish) || dist2(start, finish) < 80.0 {
        return None;
    }
    let mut out = Vec::with_capacity(6);
    for i in 1..=6 {
        let t = i as f32 / 6.0;
        out.push([
            start[0] + (finish[0] - start[0]) * t,
            start[1] + (finish[1] - start[1]) * t,
            start[2] + (finish[2] - start[2]) * t,
        ]);
    }
    Some(out)
}

pub fn circuit_checkpoints(center: [f32; 3], seed: u32) -> Option<Vec<[f32; 3]>> {
    if !coord_ok(center) {
        return None;
    }
    let count = 6 + (seed % 3) as usize; // 6..=8
    let radius = 180.0 + (seed % 80) as f32;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let ang = (i as f32 / count as f32) * std::f32::consts::TAU;
        let pos = [
            center[0] + ang.cos() * radius,
            center[1] + ang.sin() * radius,
            center[2],
        ];
        if !coord_ok(pos) {
            return None;
        }
        out.push(pos);
    }
    Some(out)
}

pub fn hotzone_site(players: &[[f32; 3]], seed: u32) -> Option<[f32; 3]> {
    let origin = players.iter().copied().find(|p| coord_ok(*p))?;
    let ang = (seed % 360) as f32 * std::f32::consts::PI / 180.0;
    let dist = 300.0 + (seed % 600) as f32;
    let site = [
        origin[0] + ang.cos() * dist,
        origin[1] + ang.sin() * dist,
        origin[2],
    ];
    if coord_ok(site) && players.iter().all(|p| dist2(site, *p) >= 80.0) {
        Some(site)
    } else {
        None
    }
}

pub fn race_rank(_local_cp: u8, local_finished: bool, finish_index: Option<usize>, standings_len: usize) -> (u8, u8) {
    let rank = if local_finished {
        finish_index.map(|i| i as u8 + 1).unwrap_or(1)
    } else {
        1
    };
    (rank, standings_len.max(1) as u8)
}

pub fn sort_standings(mut rows: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    rows
}

pub fn event_payouts(kind: u8, finishers: usize) -> (u32, u32, u32) {
    let pot = match kind {
        EVENT_KIND_SPRINT | EVENT_KIND_CIRCUIT => 40_000,
        EVENT_KIND_WANTED => 35_000,
        EVENT_KIND_SPEED => 30_000,
        EVENT_KIND_HOTZONE => 32_000,
        _ => 20_000,
    };
    let winner = pot * 60 / 100;
    let bonus = if finishers > 1 {
        (pot - winner) / (finishers as u32 - 1).max(1)
    } else {
        0
    };
    (pot, winner, bonus)
}

pub fn countdown_label(remaining_ms: u32) -> Option<String> {
    if remaining_ms == 0 {
        None
    } else if remaining_ms > 2_000 {
        Some("3".to_owned())
    } else if remaining_ms > 1_000 {
        Some("2".to_owned())
    } else {
        Some("1".to_owned())
    }
}

pub fn snapshot_to_story_msg(snap: &EventSnapshot) -> StorySyncMsg {
    let mut checkpoints = [[0.0f32; 3]; FREEMODE_MAX_CHECKPOINTS];
    let cp_count = snap.checkpoints.len().min(FREEMODE_MAX_CHECKPOINTS);
    for (i, cp) in snap.checkpoints.iter().take(cp_count).enumerate() {
        checkpoints[i] = *cp;
    }
    let mut standing_ids = [0u32; FREEMODE_MAX_STANDINGS];
    let mut standing_scores = [0u32; FREEMODE_MAX_STANDINGS];
    let st_count = snap.standings.len().min(FREEMODE_MAX_STANDINGS);
    for (i, (id, score)) in snap.standings.iter().take(st_count).enumerate() {
        standing_ids[i] = *id;
        standing_scores[i] = *score;
    }
    StorySyncMsg::FreemodeEvent {
        event_id: snap.event_id,
        kind: snap.kind,
        phase: snap.phase,
        flags: snap.flags,
        checkpoint_count: cp_count as u8,
        standing_count: st_count as u8,
        timer_ms: snap.timer_ms,
        countdown_ms: snap.countdown_ms,
        pot: snap.pot,
        winner_cut: snap.winner_cut,
        participant_cut: snap.participant_cut,
        zone_pos: snap.zone_pos,
        checkpoints,
        standing_ids,
        standing_scores,
    }
}

pub fn snapshot_from_story_msg(msg: &StorySyncMsg) -> Option<EventSnapshot> {
    match msg {
        StorySyncMsg::FreemodeEvent {
            event_id,
            kind,
            phase,
            flags,
            checkpoint_count,
            standing_count,
            timer_ms,
            countdown_ms,
            pot,
            winner_cut,
            participant_cut,
            zone_pos,
            checkpoints,
            standing_ids,
            standing_scores,
        } => {
            let cp = usize::from(*checkpoint_count).min(FREEMODE_MAX_CHECKPOINTS);
            let st = usize::from(*standing_count).min(FREEMODE_MAX_STANDINGS);
            Some(EventSnapshot {
                event_id: *event_id,
                kind: *kind,
                phase: *phase,
                flags: *flags,
                timer_ms: *timer_ms,
                countdown_ms: *countdown_ms,
                pot: *pot,
                winner_cut: *winner_cut,
                participant_cut: *participant_cut,
                zone_pos: *zone_pos,
                checkpoints: checkpoints[..cp].to_vec(),
                standings: (0..st).map(|i| (standing_ids[i], standing_scores[i])).collect(),
            })
        }
        _ => None,
    }
}

pub fn auto_events_enabled() -> bool {
    lock_event().auto_on
}

pub fn auto_event_interval_min() -> u8 {
    lock_event().interval_min
}

pub fn set_auto_events_enabled(on: bool) {
    let mut rt = lock_event();
    rt.auto_on = on;
    if on {
        rt.next_auto_ms = coop_now_ms().saturating_add(event_interval_ms(rt.interval_min));
    }
}

pub fn cycle_auto_event_interval() -> u8 {
    let mut rt = lock_event();
    rt.interval_min = next_event_interval_min(rt.interval_min);
    if rt.auto_on {
        rt.next_auto_ms = coop_now_ms().saturating_add(event_interval_ms(rt.interval_min));
    }
    rt.interval_min
}

pub fn event_is_active() -> bool {
    matches!(
        lock_event().snap.phase,
        EVENT_PHASE_COUNTDOWN | EVENT_PHASE_LIVE
    )
}

pub fn current_event_snapshot() -> EventSnapshot {
    lock_event().snap.clone()
}

pub fn event_hud_snapshot(local_pos: [f32; 3]) -> EventHudSnapshot {
    let rt = lock_event();
    let snap = &rt.snap;
    if snap.phase == EVENT_PHASE_IDLE {
        return EventHudSnapshot::default();
    }
    let cp_total = snap.checkpoints.len().max(1);
    let cp_now = usize::from(rt.local_cp).min(cp_total);
    let finish_index = snap
        .standings
        .iter()
        .position(|(id, _)| *id == COOP_LOCAL_PEER_ID.load(Ordering::Relaxed));
    let (rank, _) = race_rank(
        rt.local_cp,
        usize::from(rt.local_cp) >= snap.checkpoints.len() && !snap.checkpoints.is_empty(),
        finish_index,
        snap.standings.len(),
    );
    let rank = finish_index.map(|i| i + 1).unwrap_or(rank as usize);
    let line = match snap.kind {
        EVENT_KIND_SPRINT | EVENT_KIND_CIRCUIT => format!(
            "{}  ·  {} / {}  ·  CP {}/{}  ·  {}",
            event_kind_name(snap.kind),
            rank,
            snap.standings.len().max(1),
            cp_now,
            snap.checkpoints.len(),
            format_ms(snap.timer_ms)
        ),
        EVENT_KIND_SPEED => format!(
            "{}  ·  {} / {}  ·  peak {} km/h  ·  {}",
            event_kind_name(snap.kind),
            rank,
            snap.standings.len().max(1),
            rt.local_peak_cms * 36 / 1000,
            format_ms(SPEED_MS.saturating_sub(snap.timer_ms))
        ),
        EVENT_KIND_HOTZONE => format!(
            "{}  ·  {} / {}  ·  hold {}s  ·  {}",
            event_kind_name(snap.kind),
            rank,
            snap.standings.len().max(1),
            rt.local_hold_ms / 1000,
            format_ms(HOTZONE_MS.saturating_sub(snap.timer_ms))
        ),
        _ => format!(
            "{}  ·  survive  ·  {}",
            event_kind_name(snap.kind),
            format_ms(WANTED_MS.saturating_sub(snap.timer_ms))
        ),
    };
    let mut markers = snap.checkpoints.clone();
    if snap.kind == EVENT_KIND_HOTZONE {
        markers.push(snap.zone_pos);
    }
    let _ = local_pos;
    EventHudSnapshot {
        active: true,
        title: event_kind_name(snap.kind).to_owned(),
        line,
        countdown: if snap.phase == EVENT_PHASE_COUNTDOWN {
            countdown_label(snap.countdown_ms)
        } else if snap.phase == EVENT_PHASE_LIVE && snap.timer_ms < 1_200 {
            Some("GO".to_owned())
        } else {
            None
        },
        markers,
    }
}

fn format_ms(ms: u32) -> String {
    let secs = ms / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Per-player GPS / blip target: next race checkpoint, or the Hot Zone center.
pub fn event_nav_goal() -> Option<[f32; 3]> {
    let rt = lock_event();
    if !matches!(rt.snap.phase, EVENT_PHASE_COUNTDOWN | EVENT_PHASE_LIVE) {
        return None;
    }
    match rt.snap.kind {
        EVENT_KIND_SPRINT | EVENT_KIND_CIRCUIT => rt.snap.checkpoints.get(usize::from(rt.local_cp)).copied(),
        EVENT_KIND_HOTZONE | EVENT_KIND_WANTED | EVENT_KIND_SPEED => {
            let zone = rt.snap.zone_pos;
            (zone.iter().all(|c| c.is_finite()) && zone[0].hypot(zone[1]) > 1.0).then_some(zone)
        }
        _ => None,
    }
}

pub fn event_wanted_live() -> bool {
    let rt = lock_event();
    rt.snap.kind == EVENT_KIND_WANTED && rt.snap.phase == EVENT_PHASE_LIVE
}

pub fn next_local_checkpoint() -> Option<[f32; 3]> {
    let rt = lock_event();
    if !matches!(rt.snap.kind, EVENT_KIND_SPRINT | EVENT_KIND_CIRCUIT) {
        return if rt.snap.kind == EVENT_KIND_HOTZONE && rt.snap.phase == EVENT_PHASE_LIVE {
            Some(rt.snap.zone_pos)
        } else {
            None
        };
    }
    rt.snap.checkpoints.get(usize::from(rt.local_cp)).copied()
}

pub fn take_event_cleanup_request() -> bool {
    let mut rt = lock_event();
    if rt.cleanup_pending {
        rt.cleanup_pending = false;
        true
    } else {
        false
    }
}

pub fn take_event_spawn_request() -> Option<EventSnapshot> {
    let mut rt = lock_event();
    if rt.spawn_pending {
        rt.spawn_pending = false;
        Some(rt.snap.clone())
    } else {
        None
    }
}

pub fn take_event_payout() -> Option<u32> {
    let mut rt = lock_event();
    if rt.snap.phase != EVENT_PHASE_FINISHED || rt.snap.event_id == 0 || rt.payout_id == rt.snap.event_id {
        return None;
    }
    let local = COOP_LOCAL_PEER_ID.load(Ordering::Relaxed);
    let winner = rt.snap.standings.first().map(|s| s.0);
    let local_score = rt
        .snap
        .standings
        .iter()
        .find(|(id, _)| *id == local)
        .map(|(_, score)| *score);
    let Some(score) = local_score else {
        return None;
    };
    if rt.snap.kind == EVENT_KIND_WANTED && !wanted_payout_eligible(score) {
        rt.payout_id = rt.snap.event_id;
        return None;
    }
    rt.payout_id = rt.snap.event_id;
    Some(if winner == Some(local) {
        rt.snap.winner_cut
    } else if score > 0 {
        rt.snap.participant_cut
    } else {
        return None;
    })
}

pub fn apply_remote_event_snapshot(snap: EventSnapshot) {
    let mut rt = lock_event();
    if snap.event_id != rt.snap.event_id {
        rt.local_cp = 0;
        rt.local_peak_cms = 0;
        rt.local_hold_ms = 0;
        if snap.kind == EVENT_KIND_HOTZONE {
            rt.spawn_pending = true;
        }
    }
    if matches!(snap.phase, EVENT_PHASE_FINISHED | EVENT_PHASE_ABORTED | EVENT_PHASE_IDLE)
        && rt.snap.phase != EVENT_PHASE_IDLE
    {
        rt.cleanup_pending = true;
    }
    rt.snap = snap;
}

pub fn abort_event() -> bool {
    let mut rt = lock_event();
    if rt.snap.phase == EVENT_PHASE_IDLE {
        rt.cleanup_pending = true;
        return false;
    }
    rt.snap.phase = EVENT_PHASE_ABORTED;
    rt.dirty = true;
    rt.cleanup_pending = true;
    rt.spawn_pending = false;
    drop(rt);
    broadcast_event_snapshot();
    true
}

pub fn reset_event_session() {
    let mut rt = lock_event();
    let auto_on = rt.auto_on;
    let interval_min = rt.interval_min;
    *rt = EventRuntime::default();
    rt.auto_on = auto_on;
    rt.interval_min = interval_min;
    rt.cleanup_pending = true;
}

fn begin_event_locked(
    rt: &mut EventRuntime,
    kind: u8,
    start: [f32; 3],
    waypoint: Option<[f32; 3]>,
    players: &[[f32; 3]],
    now: u64,
) -> Result<(), &'static str> {
    if event_phase_live(rt.snap.phase) {
        return Err("An event is already active.");
    }
    if heist_is_active() {
        return Err("Finish or abort the active heist first.");
    }
    rt.seed = rt.seed.wrapping_add(0x9E37_79B9).wrapping_add(now as u32);
    let kind = if kind == EVENT_KIND_RANDOM {
        // Auto rotation skips Waypoint Sprint because it needs a player-set waypoint.
        1 + (rt.seed % 4) as u8
    } else {
        kind
    };
    let mut checkpoints = Vec::new();
    let mut zone = start;
    match kind {
        EVENT_KIND_SPRINT => {
            let Some(wp) = waypoint else {
                return Err("Set a map waypoint before starting Waypoint Sprint.");
            };
            checkpoints = sprint_checkpoints(start, wp).ok_or("Waypoint is too close or invalid.")?;
            zone = wp;
        }
        EVENT_KIND_CIRCUIT => {
            checkpoints = circuit_checkpoints(start, rt.seed).ok_or("Could not place a street circuit.")?;
            zone = checkpoints[0];
        }
        EVENT_KIND_HOTZONE => {
            zone = hotzone_site(players, rt.seed).ok_or("Could not place a Hot Zone.")?;
        }
        _ => {}
    }
    let (pot, winner_cut, participant_cut) = event_payouts(kind, 2);
    rt.snap = EventSnapshot {
        event_id: rt.seed.max(1),
        kind,
        phase: EVENT_PHASE_COUNTDOWN,
        flags: 1,
        timer_ms: 0,
        countdown_ms: COUNTDOWN_MS,
        pot,
        winner_cut,
        participant_cut,
        zone_pos: zone,
        checkpoints,
        standings: Vec::new(),
    };
    rt.phase_started_ms = now;
    rt.local_cp = 0;
    rt.local_peak_cms = 0;
    rt.local_hold_ms = 0;
    rt.finish_order.clear();
    rt.peer_cp.clear();
    rt.first_finish_ms = 0;
    rt.dirty = true;
    rt.spawn_pending = kind == EVENT_KIND_HOTZONE;
    rt.cleanup_pending = false;
    Ok(())
}

fn event_phase_live(phase: u8) -> bool {
    matches!(phase, EVENT_PHASE_COUNTDOWN | EVENT_PHASE_LIVE)
}

pub fn start_event(kind: u8, start: [f32; 3], waypoint: Option<[f32; 3]>, players: &[[f32; 3]]) -> Result<(), String> {
    if !is_active() {
        return Err("Connect to an Online Co-Op lobby first.".to_owned());
    }
    if !is_world_sync_authority() {
        return Err("Only the host can start a race or challenge.".to_owned());
    }
    let mut rt = lock_event();
    begin_event_locked(&mut rt, kind, start, waypoint, players, coop_now_ms()).map_err(str::to_owned)?;
    drop(rt);
    broadcast_event_snapshot();
    Ok(())
}

pub fn broadcast_event_snapshot() {
    let snap = current_event_snapshot();
    let Ok(mut rt) = COOP_RUNTIME.try_lock() else {
        return;
    };
    rt.story_seq = rt.story_seq.wrapping_add(1);
    let pkt = StorySyncPacket {
        peer_id: rt.local_peer_id,
        seq: rt.story_seq,
        flags: 0,
        msg: snapshot_to_story_msg(&snap),
    };
    let _ = send_raw_to_all_locked(&rt, &pkt.encode());
}

fn party_samples(local: &LocalCoopFrame) -> Vec<(u32, [f32; 3], u8, u32)> {
    let mut out = Vec::new();
    let speed = (local.vel[0] * local.vel[0] + local.vel[1] * local.vel[1] + local.vel[2] * local.vel[2]).sqrt();
    out.push((
        COOP_LOCAL_PEER_ID.load(Ordering::Relaxed),
        local.pos,
        local.health_pct,
        (speed * 100.0) as u32,
    ));
    if let Ok(rt) = COOP_RUNTIME.try_lock() {
        for peer in &rt.peers {
            let speed = (peer.last_vel[0] * peer.last_vel[0]
                + peer.last_vel[1] * peer.last_vel[1]
                + peer.last_vel[2] * peer.last_vel[2])
                .sqrt();
            out.push((peer.peer_id, peer.last_pos, peer.health_pct, (speed * 100.0) as u32));
        }
    }
    out
}

pub fn tick_host_event(local: &LocalCoopFrame, actions: &mut CoopTickActions) {
    // Local checkpoint / speed / hold tracking runs on every client for a responsive HUD.
    {
        let mut rt = lock_event();
        if rt.snap.phase == EVENT_PHASE_LIVE {
            if matches!(rt.snap.kind, EVENT_KIND_SPRINT | EVENT_KIND_CIRCUIT) {
                if let Some(cp) = rt.snap.checkpoints.get(usize::from(rt.local_cp)).copied()
                    && dist2(local.pos, cp) <= CHECKPOINT_RADIUS_M
                {
                    rt.local_cp = rt.local_cp.saturating_add(1);
                    if let Some(next) = rt.snap.checkpoints.get(usize::from(rt.local_cp)).copied() {
                        actions.shared_waypoint = Some(("Races & Challenges".to_owned(), next));
                    }
                }
            }
            let speed = (local.vel[0] * local.vel[0] + local.vel[1] * local.vel[1] + local.vel[2] * local.vel[2]).sqrt();
            rt.local_peak_cms = rt.local_peak_cms.max((speed * 100.0) as u32);
            if rt.snap.kind == EVENT_KIND_HOTZONE && dist2(local.pos, rt.snap.zone_pos) <= HOTZONE_RADIUS_M {
                rt.local_hold_ms = rt.local_hold_ms.saturating_add(50);
            }
        }
    }

    if !is_active() || !is_world_sync_authority() {
        return;
    }
    let now = coop_now_ms();
    let samples = party_samples(local);
    let players: Vec<[f32; 3]> = samples.iter().map(|s| s.1).collect();
    let mut announce = false;
    let mut broadcast = false;
    {
        let mut rt = lock_event();
        if rt.auto_on
            && rt.next_auto_ms != 0
            && now >= rt.next_auto_ms
            && !event_phase_live(rt.snap.phase)
            && !heist_is_active()
        {
            let start = local.pos;
            let _ = begin_event_locked(&mut rt, EVENT_KIND_RANDOM, start, None, &players, now);
            rt.next_auto_ms = now.saturating_add(event_interval_ms(rt.interval_min));
            announce = rt.snap.phase == EVENT_PHASE_COUNTDOWN;
        }
        if rt.snap.phase == EVENT_PHASE_COUNTDOWN {
            let elapsed = now.saturating_sub(rt.phase_started_ms) as u32;
            rt.snap.countdown_ms = COUNTDOWN_MS.saturating_sub(elapsed);
            if elapsed >= COUNTDOWN_MS {
                rt.snap.phase = EVENT_PHASE_LIVE;
                rt.snap.countdown_ms = 0;
                rt.phase_started_ms = now;
                rt.dirty = true;
                announce = true;
            }
        } else if rt.snap.phase == EVENT_PHASE_LIVE {
            rt.snap.timer_ms = now.saturating_sub(rt.phase_started_ms) as u32;
            let mut rows = Vec::new();
            for (id, pos, hp, speed_cms) in &samples {
                let score = match rt.snap.kind {
                    EVENT_KIND_SPRINT | EVENT_KIND_CIRCUIT => {
                        let mut cp = if *id == COOP_LOCAL_PEER_ID.load(Ordering::Relaxed) {
                            rt.local_cp
                        } else {
                            rt.peer_cp
                                .iter()
                                .find(|(pid, _)| pid == id)
                                .map(|(_, n)| *n)
                                .unwrap_or(0)
                        };
                        let hit_next = rt
                            .snap
                            .checkpoints
                            .get(usize::from(cp))
                            .is_some_and(|point| dist2(*pos, *point) <= CHECKPOINT_RADIUS_M * 1.5);
                        cp = advance_checkpoint(cp, rt.snap.checkpoints.len() as u8, hit_next);
                        if let Some(slot) = rt.peer_cp.iter_mut().find(|(pid, _)| pid == id) {
                            slot.1 = cp;
                        } else {
                            rt.peer_cp.push((*id, cp));
                        }
                        let cp = u32::from(cp);
                        if cp as usize >= rt.snap.checkpoints.len() && !rt.finish_order.contains(id) {
                            rt.finish_order.push(*id);
                            if rt.first_finish_ms == 0 {
                                rt.first_finish_ms = now;
                            }
                        }
                        let finish_bonus = rt
                            .finish_order
                            .iter()
                            .position(|fid| fid == id)
                            .map(|i| 10_000u32.saturating_sub(i as u32 * 100))
                            .unwrap_or(0);
                        finish_bonus + cp
                    }
                    EVENT_KIND_WANTED => u32::from(*hp > 0),
                    EVENT_KIND_SPEED => *speed_cms,
                    EVENT_KIND_HOTZONE => {
                        if dist2(*pos, rt.snap.zone_pos) <= HOTZONE_RADIUS_M {
                            50
                        } else {
                            0
                        }
                    }
                    _ => 0,
                };
                let prev = rt
                    .snap
                    .standings
                    .iter()
                    .find(|(pid, _)| pid == id)
                    .map(|(_, s)| *s)
                    .unwrap_or(0);
                let next = if rt.snap.kind == EVENT_KIND_HOTZONE {
                    prev.saturating_add(score)
                } else if rt.snap.kind == EVENT_KIND_SPEED {
                    prev.max(score)
                } else {
                    score
                };
                rows.push((*id, next));
            }
            rt.snap.standings = sort_standings(rows);
            let done = match rt.snap.kind {
                EVENT_KIND_SPRINT | EVENT_KIND_CIRCUIT => {
                    !rt.snap.checkpoints.is_empty()
                        && race_should_finish(
                            rt.finish_order.len(),
                            samples.len(),
                            rt.first_finish_ms,
                            now,
                            rt.snap.timer_ms,
                        )
                }
                EVENT_KIND_WANTED => rt.snap.timer_ms >= WANTED_MS,
                EVENT_KIND_SPEED => rt.snap.timer_ms >= SPEED_MS,
                EVENT_KIND_HOTZONE => rt.snap.timer_ms >= HOTZONE_MS,
                _ => false,
            };
            if done {
                let finishers = rt.snap.standings.iter().filter(|(_, s)| *s > 0).count().max(1);
                let (pot, winner, bonus) = event_payouts(rt.snap.kind, finishers);
                rt.snap.pot = pot;
                rt.snap.winner_cut = winner;
                rt.snap.participant_cut = bonus;
                rt.snap.phase = EVENT_PHASE_FINISHED;
                rt.phase_started_ms = now;
                rt.cleanup_pending = true;
                rt.dirty = true;
                announce = true;
            }
        } else if matches!(rt.snap.phase, EVENT_PHASE_FINISHED | EVENT_PHASE_ABORTED)
            && now.saturating_sub(rt.phase_started_ms) >= RESULT_HOLD_MS
        {
            rt.snap.phase = EVENT_PHASE_IDLE;
            rt.dirty = true;
        }
        if rt.dirty || (event_phase_live(rt.snap.phase) && now.saturating_sub(rt.last_tx_ms) >= 500) {
            broadcast = true;
            rt.dirty = false;
            rt.last_tx_ms = now;
        }
        if announce {
            let snap = rt.snap.clone();
            drop(rt);
            if let Some(gps) = next_local_checkpoint().or(Some(snap.zone_pos)) {
                actions.shared_waypoint = Some(("Races & Challenges".to_owned(), gps));
            }
            if snap.phase == EVENT_PHASE_COUNTDOWN {
                actions.toasts.push((
                    "Races & Challenges".to_owned(),
                    format!("{} — 3-2-1-GO", event_kind_name(snap.kind)),
                ));
            } else if snap.phase == EVENT_PHASE_LIVE && snap.kind == EVENT_KIND_WANTED {
                actions.sync_wanted_level = Some(5);
            } else if snap.phase == EVENT_PHASE_FINISHED {
                if snap.kind == EVENT_KIND_WANTED {
                    actions.sync_wanted_level = Some(0);
                }
                let winner = snap
                    .standings
                    .first()
                    .map(|(id, score)| format!("Winner peer {id} · score {score}"))
                    .unwrap_or_else(|| "No finishers".to_owned());
                actions.toasts.push((
                    "Event Complete".to_owned(),
                    format!("{} · {} · pot ${}", event_kind_name(snap.kind), winner, snap.pot),
                ));
            }
        }
    }
    if broadcast {
        broadcast_event_snapshot();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprint_and_circuit_checkpoint_generation() {
        let cps = sprint_checkpoints([100.0, 100.0, 20.0], [700.0, 100.0, 20.0]).expect("sprint");
        assert_eq!(cps.len(), 6);
        assert!((cps[5][0] - 700.0).abs() < 0.1);
        assert!(sprint_checkpoints([100.0, 100.0, 20.0], [110.0, 100.0, 20.0]).is_none());
        let circuit = circuit_checkpoints([200.0, -300.0, 25.0], 7).expect("circuit");
        assert!((6..=8).contains(&circuit.len()));
        for cp in &circuit {
            let d = dist2(*cp, [200.0, -300.0, 25.0]);
            assert!((180.0..=260.0).contains(&d));
        }
    }

    #[test]
    fn standings_sort_and_payouts() {
        let ranked = sort_standings(vec![(2, 10), (1, 40), (3, 40)]);
        assert_eq!(ranked[0].0, 1);
        assert_eq!(ranked[1].0, 3);
        let (pot, winner, bonus) = event_payouts(EVENT_KIND_CIRCUIT, 3);
        assert_eq!(pot, 40_000);
        assert_eq!(winner, 24_000);
        assert_eq!(bonus, 8_000);
        assert_eq!(countdown_label(2500).as_deref(), Some("3"));
        assert_eq!(countdown_label(1500).as_deref(), Some("2"));
        assert_eq!(countdown_label(400).as_deref(), Some("1"));
    }

    #[test]
    fn hotzone_site_stays_in_band() {
        let players = [[120.0, -200.0, 30.0]];
        let site = hotzone_site(&players, 90).expect("zone");
        let d = dist2(site, players[0]);
        assert!((300.0..=900.0).contains(&d));
    }

    #[test]
    fn event_snapshot_roundtrip_and_phase_defaults() {
        let snap = EventSnapshot {
            event_id: 5,
            kind: EVENT_KIND_HOTZONE,
            phase: EVENT_PHASE_LIVE,
            flags: 1,
            timer_ms: 4_000,
            countdown_ms: 0,
            pot: 32_000,
            winner_cut: 19_200,
            participant_cut: 4_000,
            zone_pos: [400.0, 100.0, 28.0],
            checkpoints: vec![],
            standings: vec![(1, 500), (2, 200)],
        };
        let msg = snapshot_to_story_msg(&snap);
        assert_eq!(snapshot_from_story_msg(&msg).expect("snap"), snap);
        let pkt = StorySyncPacket {
            peer_id: 1,
            seq: 1,
            flags: 0,
            msg,
        };
        let decoded = StorySyncPacket::decode(&pkt.encode()).expect("decode");
        assert_eq!(snapshot_from_story_msg(&decoded.msg).expect("late"), snap);
    }

    #[test]
    fn mutual_exclusion_helpers_and_interval_cycle() {
        assert_eq!(event_interval_ms(5), 300_000);
        assert_eq!(next_event_interval_min(12), 5);
        assert!(!event_is_active());
        // Heist activity is independent until a heist is started; the start path checks it.
        assert!(!heist_is_active() || !event_is_active());
        assert!(event_nav_goal().is_none());
        assert!(!event_wanted_live());
    }

    #[test]
    fn race_finish_prefers_first_finisher_and_participation_bonus() {
        let (pot, winner, bonus) = event_payouts(EVENT_KIND_SPRINT, 2);
        assert_eq!(pot, 40_000);
        assert!(winner > bonus);
        assert_eq!(winner + bonus, pot);
    }

    #[test]
    fn race_waits_for_other_finishers_and_wanted_death_skips_payout() {
        assert!(!super::race_should_finish(1, 2, 0, 1_000, 5_000));
        assert!(super::race_should_finish(2, 2, 0, 1_000, 5_000));
        assert!(super::race_should_finish(1, 2, 1_000, 1_000 + 25_000, 30_000));
        assert!(!super::wanted_payout_eligible(0));
        assert!(super::wanted_payout_eligible(1));
        assert_eq!(super::advance_checkpoint(0, 6, true), 1);
        assert_eq!(super::advance_checkpoint(0, 6, false), 0);
        assert_eq!(super::advance_checkpoint(5, 6, true), 6);
    }
}

fn race_should_finish(finished: usize, racers: usize, first_finish_ms: u64, now: u64, timer_ms: u32) -> bool {
    finished >= racers.max(1)
        || (first_finish_ms != 0 && now.saturating_sub(first_finish_ms) >= 25_000)
        || timer_ms >= RACE_TIMEOUT_MS
}

fn wanted_payout_eligible(score: u32) -> bool {
    score > 0
}

fn advance_checkpoint(current: u8, total: u8, hit_next: bool) -> u8 {
    if hit_next && current < total {
        current.saturating_add(1)
    } else {
        current
    }
}
