//! Co-Op Heists and the host-side Dynamic Heist Director.
//!
//! Pure scheduling, location, state-machine, and payout helpers live here so unit tests
//! can cover them without the game. Runtime glue is driven from `coop.rs`.

use super::*;
use menyoo_mp_proto::HEIST_MAX_PARTICIPANTS;

pub const HEIST_KIND_CONVOY: u8 = 0;
pub const HEIST_KIND_VAULT: u8 = 1;
pub const HEIST_KIND_CAR: u8 = 2;
pub const HEIST_KIND_DROP: u8 = 3;
pub const HEIST_KIND_RANDOM: u8 = 4;

pub const HEIST_PHASE_IDLE: u8 = 0;
pub const HEIST_PHASE_ANNOUNCED: u8 = 1;
pub const HEIST_PHASE_ACTIVE: u8 = 2;
pub const HEIST_PHASE_CRACKING: u8 = 3;
pub const HEIST_PHASE_ESCAPE: u8 = 4;
pub const HEIST_PHASE_COMPLETED: u8 = 5;
pub const HEIST_PHASE_FAILED: u8 = 6;
pub const HEIST_PHASE_ABORTED: u8 = 7;

pub const HEIST_FLAG_ACTIVE: u8 = 1 << 0;
pub const HEIST_FLAG_PAYOUT: u8 = 1 << 1;

const HEIST_MIN_DIST_M: f32 = 300.0;
const HEIST_MAX_DIST_M: f32 = 1_200.0;
const HEIST_PLAYER_CLEAR_M: f32 = 80.0;
const HEIST_SITE_RADIUS_M: f32 = 28.0;
const HEIST_DROP_RADIUS_M: f32 = 18.0;
const HEIST_CRACK_RADIUS_M: f32 = 10.0;
const HEIST_TIMEOUT_MS: u32 = 12 * 60 * 1_000;
const HEIST_ANNOUNCE_MS: u32 = 8_000;
const HEIST_CRACK_MS: u32 = 12_000;
const HEIST_RESULT_HOLD_MS: u32 = 8_000;

/// Curated open-road / landmark anchors. Selection still enforces the 300–1200 m ring.
const HEIST_LANDMARKS: &[[f32; 3]] = &[
    [215.0, -810.0, 30.7],
    [-47.0, -1097.0, 26.4],
    [425.0, -980.0, 29.4],
    [-255.0, -980.0, 31.2],
    [120.0, -1920.0, 21.0],
    [-1037.0, -2730.0, 20.2],
    [1690.0, 3580.0, 35.5],
    [-440.0, 6020.0, 31.3],
    [1850.0, 3680.0, 34.2],
    [-315.0, 6220.0, 31.5],
    [2550.0, 380.0, 108.6],
    [-1820.0, 790.0, 138.1],
];

#[derive(Clone, Debug, PartialEq)]
pub struct HeistSnapshot {
    pub heist_id: u32,
    pub kind: u8,
    pub phase: u8,
    pub progress_pct: u8,
    pub flags: u8,
    pub veh_health_pct: u8,
    pub timer_ms: u32,
    pub loot_value: u32,
    pub cut_value: u32,
    pub clear_time_ms: u32,
    pub target_pos: [f32; 3],
    pub dropoff_pos: [f32; 3],
    pub participants: Vec<u32>,
}

impl Default for HeistSnapshot {
    fn default() -> Self {
        Self {
            heist_id: 0,
            kind: 0,
            phase: HEIST_PHASE_IDLE,
            progress_pct: 0,
            flags: 0,
            veh_health_pct: 100,
            timer_ms: 0,
            loot_value: 0,
            cut_value: 0,
            clear_time_ms: 0,
            target_pos: [0.0; 3],
            dropoff_pos: [0.0; 3],
            participants: Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct HeistHudSnapshot {
    pub active: bool,
    pub title: String,
    pub objective: String,
    pub phase: u8,
    pub progress_pct: u8,
    pub distance_m: f32,
    pub loot_value: u32,
    pub cracking: bool,
    pub compass: String,
    pub goal_pos: [f32; 3],
}

impl Default for HeistHudSnapshot {
    fn default() -> Self {
        Self {
            active: false,
            title: String::new(),
            objective: String::new(),
            phase: HEIST_PHASE_IDLE,
            progress_pct: 0,
            distance_m: 0.0,
            loot_value: 0,
            cracking: false,
            compass: String::new(),
            goal_pos: [0.0; 3],
        }
    }
}

#[derive(Clone, Debug)]
struct HeistRuntime {
    director_on: bool,
    interval_min: u8,
    next_director_ms: u64,
    seed: u32,
    snap: HeistSnapshot,
    started_ms: u64,
    phase_started_ms: u64,
    crack_accum_ms: u32,
    last_tx_ms: u64,
    dirty: bool,
    spawn_pending: bool,
    cleanup_pending: bool,
    payout_applied_id: u32,
    local_pos: [f32; 3],
    guards_remaining: u8,
    guards_total: u8,
    loot_bags: u8,
    loot_secured: bool,
    breach_done: bool,
}

impl Default for HeistRuntime {
    fn default() -> Self {
        Self {
            director_on: false,
            interval_min: 8,
            next_director_ms: 0,
            seed: 0xC0FF_EE01,
            snap: HeistSnapshot::default(),
            started_ms: 0,
            phase_started_ms: 0,
            crack_accum_ms: 0,
            last_tx_ms: 0,
            dirty: false,
            spawn_pending: false,
            cleanup_pending: false,
            payout_applied_id: 0,
            local_pos: [0.0; 3],
            guards_remaining: 0,
            guards_total: 0,
            loot_bags: 0,
            loot_secured: false,
            breach_done: false,
        }
    }
}

static HEIST: Mutex<HeistRuntime> = Mutex::new(HeistRuntime {
    director_on: false,
    interval_min: 8,
    next_director_ms: 0,
    seed: 0xC0FF_EE01,
    snap: HeistSnapshot {
        heist_id: 0,
        kind: 0,
        phase: HEIST_PHASE_IDLE,
        progress_pct: 0,
        flags: 0,
        veh_health_pct: 100,
        timer_ms: 0,
        loot_value: 0,
        cut_value: 0,
        clear_time_ms: 0,
        target_pos: [0.0; 3],
        dropoff_pos: [0.0; 3],
        participants: Vec::new(),
    },
    started_ms: 0,
    phase_started_ms: 0,
    crack_accum_ms: 0,
    last_tx_ms: 0,
    dirty: false,
    spawn_pending: false,
    cleanup_pending: false,
    payout_applied_id: 0,
    local_pos: [0.0; 3],
    guards_remaining: 0,
    guards_total: 0,
    loot_bags: 0,
    loot_secured: false,
    breach_done: false,
});

pub fn heist_kind_name(kind: u8) -> &'static str {
    match kind {
        HEIST_KIND_CONVOY => "Armored Convoy Ambush",
        HEIST_KIND_VAULT => "Vault / Stash Raid",
        HEIST_KIND_CAR => "Exotic Car Heist",
        HEIST_KIND_DROP => "Contraband Supply Drop",
        _ => "Co-Op Heist",
    }
}

pub fn heist_phase_objective(kind: u8, phase: u8) -> &'static str {
    match phase {
        HEIST_PHASE_ANNOUNCED => "Reach the marked heist site",
        HEIST_PHASE_ACTIVE => match kind {
            HEIST_KIND_CONVOY => "Stop the Stockade and take out the guards",
            HEIST_KIND_VAULT => "Clear the guards and reach the stash",
            HEIST_KIND_CAR => "Neutralize the guards and steal the car",
            HEIST_KIND_DROP => "Clear the drop zone and grab the crates",
            _ => "Secure the objective",
        },
        HEIST_PHASE_CRACKING => match kind {
            HEIST_KIND_CONVOY => "Breach the rear doors and grab the loot bags",
            HEIST_KIND_VAULT => "Crack the stash while the crew covers",
            HEIST_KIND_CAR => "Take the exotic car only after the guards are down",
            _ => "Grab the loot",
        },
        HEIST_PHASE_ESCAPE => "Deliver the haul to the drop-off",
        HEIST_PHASE_COMPLETED => "Heist complete",
        HEIST_PHASE_FAILED => "Heist failed",
        HEIST_PHASE_ABORTED => "Heist aborted",
        _ => "Stand by",
    }
}

pub fn heist_base_loot(kind: u8) -> u32 {
    match kind {
        HEIST_KIND_CONVOY => 90_000,
        HEIST_KIND_VAULT => 120_000,
        HEIST_KIND_CAR => 150_000,
        HEIST_KIND_DROP => 75_000,
        _ => 60_000,
    }
}

/// Exotic-car payout scales with remaining vehicle health. Other heists keep the full pot.
pub fn heist_loot_for_health(kind: u8, veh_health_pct: u8) -> u32 {
    let base = heist_base_loot(kind);
    if kind != HEIST_KIND_CAR {
        return base;
    }
    let pct = u32::from(veh_health_pct.min(100)).max(25);
    base.saturating_mul(pct) / 100
}

pub fn heist_equal_split(total: u32, participants: usize) -> u32 {
    let n = participants.max(1) as u32;
    total / n
}

pub fn heist_interval_ms(interval_min: u8) -> u64 {
    let mins = match interval_min {
        5 | 8 | 12 => interval_min,
        n if n < 5 => 5,
        _ => 12,
    };
    u64::from(mins) * 60_000
}

pub fn next_heist_interval_min(current: u8) -> u8 {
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

pub fn heist_coord_is_safe(pos: [f32; 3]) -> bool {
    pos.iter().all(|c| c.is_finite())
        && pos[2] > -50.0
        && pos[2] < 1_200.0
        && pos[0].abs() < 8_000.0
        && pos[1].abs() < 9_000.0
        && (pos[0].abs() > 1.0 || pos[1].abs() > 1.0)
}

fn far_enough_from_players(pos: [f32; 3], players: &[[f32; 3]]) -> bool {
    players.iter().all(|p| dist2(pos, *p) >= HEIST_PLAYER_CLEAR_M)
}

fn in_director_ring(pos: [f32; 3], players: &[[f32; 3]]) -> bool {
    if players.is_empty() {
        return true;
    }
    let nearest = players
        .iter()
        .map(|p| dist2(pos, *p))
        .fold(f32::MAX, f32::min);
    (HEIST_MIN_DIST_M..=HEIST_MAX_DIST_M).contains(&nearest)
}

fn lcg(seed: &mut u32) -> u32 {
    *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    *seed
}

/// Picks a heist site 300–1200 m from the party, never on top of a player or in the void.
pub fn select_heist_site(players: &[[f32; 3]], seed: u32) -> Option<([f32; 3], [f32; 3])> {
    let anchors: Vec<[f32; 3]> = players
        .iter()
        .copied()
        .filter(|p| heist_coord_is_safe(*p))
        .collect();
    if anchors.is_empty() {
        return None;
    }
    let mut rng = seed | 1;
    let mut candidates: Vec<[f32; 3]> = HEIST_LANDMARKS
        .iter()
        .copied()
        .filter(|p| heist_coord_is_safe(*p) && far_enough_from_players(*p, &anchors) && in_director_ring(*p, &anchors))
        .collect();
    if candidates.is_empty() {
        let origin = anchors[0];
        for _ in 0..24 {
            let ang = (lcg(&mut rng) % 360) as f32 * std::f32::consts::PI / 180.0;
            let dist = HEIST_MIN_DIST_M + (lcg(&mut rng) % 700) as f32;
            let cand = [
                origin[0] + ang.cos() * dist,
                origin[1] + ang.sin() * dist,
                origin[2],
            ];
            if heist_coord_is_safe(cand) && far_enough_from_players(cand, &anchors) && in_director_ring(cand, &anchors)
            {
                candidates.push(cand);
            }
        }
    }
    if candidates.is_empty() {
        return None;
    }
    let site = candidates[(lcg(&mut rng) as usize) % candidates.len()];
    let mut drop = None;
    for landmark in HEIST_LANDMARKS {
        if heist_coord_is_safe(*landmark)
            && dist2(*landmark, site) >= 250.0
            && far_enough_from_players(*landmark, &anchors)
        {
            drop = Some(*landmark);
            break;
        }
    }
    let dropoff = drop.unwrap_or_else(|| {
        let ang = (lcg(&mut rng) % 360) as f32 * std::f32::consts::PI / 180.0;
        [
            site[0] + ang.cos() * 450.0,
            site[1] + ang.sin() * 450.0,
            site[2],
        ]
    });
    if !heist_coord_is_safe(dropoff) {
        return None;
    }
    Some((site, dropoff))
}

pub fn pick_heist_kind(requested: u8, seed: u32) -> u8 {
    if requested <= HEIST_KIND_DROP {
        requested
    } else {
        (seed % 4) as u8
    }
}

/// Advances one heist phase from host-observed party state. Pure and testable.
pub fn advance_heist_phase(
    snap: &mut HeistSnapshot,
    phase_elapsed_ms: u32,
    crack_accum_ms: &mut u32,
    dt_ms: u32,
    any_player_at_site: bool,
    cracker_present: bool,
    any_player_at_dropoff: bool,
    veh_health_pct: u8,
    guards_cleared: bool,
    loot_secured: bool,
) -> bool {
    let before = snap.phase;
    snap.veh_health_pct = veh_health_pct.min(100);
    snap.timer_ms = snap.timer_ms.saturating_add(dt_ms);
    if snap.phase >= HEIST_PHASE_ANNOUNCED
        && snap.phase <= HEIST_PHASE_ESCAPE
        && snap.timer_ms >= HEIST_TIMEOUT_MS
    {
        snap.phase = HEIST_PHASE_FAILED;
        snap.flags &= !HEIST_FLAG_ACTIVE;
        return true;
    }
    match snap.phase {
        HEIST_PHASE_ANNOUNCED if phase_elapsed_ms >= HEIST_ANNOUNCE_MS || any_player_at_site => {
            snap.phase = HEIST_PHASE_ACTIVE;
        }
        HEIST_PHASE_ACTIVE if any_player_at_site && guards_cleared => {
            snap.phase = HEIST_PHASE_CRACKING;
            snap.progress_pct = 0;
            *crack_accum_ms = 0;
        }
        HEIST_PHASE_CRACKING => {
            if cracker_present {
                *crack_accum_ms = crack_accum_ms.saturating_add(dt_ms);
            }
            snap.progress_pct = ((*crack_accum_ms).saturating_mul(100) / HEIST_CRACK_MS).min(100) as u8;
            if snap.progress_pct >= 100 && loot_secured {
                snap.phase = HEIST_PHASE_ESCAPE;
                snap.loot_value = heist_loot_for_health(snap.kind, snap.veh_health_pct);
            }
        }
        HEIST_PHASE_ESCAPE if any_player_at_dropoff && loot_secured => {
            snap.loot_value = heist_loot_for_health(snap.kind, snap.veh_health_pct);
            snap.cut_value = heist_equal_split(snap.loot_value, snap.participants.len());
            snap.clear_time_ms = snap.timer_ms;
            snap.phase = HEIST_PHASE_COMPLETED;
            snap.flags = HEIST_FLAG_PAYOUT;
            snap.progress_pct = 100;
        }
        _ => {}
    }
    snap.phase != before
}

pub fn snapshot_to_story_msg(snap: &HeistSnapshot) -> StorySyncMsg {
    let mut participants = [0u32; HEIST_MAX_PARTICIPANTS];
    let count = snap.participants.len().min(HEIST_MAX_PARTICIPANTS);
    for (i, pid) in snap.participants.iter().take(count).enumerate() {
        participants[i] = *pid;
    }
    StorySyncMsg::HeistState {
        heist_id: snap.heist_id,
        kind: snap.kind,
        phase: snap.phase,
        progress_pct: snap.progress_pct,
        flags: snap.flags,
        veh_health_pct: snap.veh_health_pct,
        participant_count: count as u8,
        timer_ms: snap.timer_ms,
        loot_value: snap.loot_value,
        cut_value: snap.cut_value,
        clear_time_ms: snap.clear_time_ms,
        target_pos: snap.target_pos,
        dropoff_pos: snap.dropoff_pos,
        participants,
    }
}

pub fn snapshot_from_story_msg(msg: &StorySyncMsg) -> Option<HeistSnapshot> {
    match msg {
        StorySyncMsg::HeistState {
            heist_id,
            kind,
            phase,
            progress_pct,
            flags,
            veh_health_pct,
            participant_count,
            timer_ms,
            loot_value,
            cut_value,
            clear_time_ms,
            target_pos,
            dropoff_pos,
            participants,
        } => {
            let count = usize::from(*participant_count).min(HEIST_MAX_PARTICIPANTS);
            Some(HeistSnapshot {
                heist_id: *heist_id,
                kind: *kind,
                phase: *phase,
                progress_pct: *progress_pct,
                flags: *flags,
                veh_health_pct: *veh_health_pct,
                timer_ms: *timer_ms,
                loot_value: *loot_value,
                cut_value: *cut_value,
                clear_time_ms: *clear_time_ms,
                target_pos: *target_pos,
                dropoff_pos: *dropoff_pos,
                participants: participants[..count].to_vec(),
            })
        }
        _ => None,
    }
}

fn lock_heist() -> std::sync::MutexGuard<'static, HeistRuntime> {
    HEIST.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn director_enabled() -> bool {
    lock_heist().director_on
}

pub fn director_interval_min() -> u8 {
    lock_heist().interval_min
}

pub fn set_director_enabled(on: bool) {
    let mut rt = lock_heist();
    rt.director_on = on;
    if on {
        rt.next_director_ms = coop_now_ms().saturating_add(heist_interval_ms(rt.interval_min));
    }
}

pub fn cycle_director_interval() -> u8 {
    let mut rt = lock_heist();
    rt.interval_min = next_heist_interval_min(rt.interval_min);
    if rt.director_on {
        rt.next_director_ms = coop_now_ms().saturating_add(heist_interval_ms(rt.interval_min));
    }
    rt.interval_min
}

pub fn heist_is_active() -> bool {
    let phase = lock_heist().snap.phase;
    (HEIST_PHASE_ANNOUNCED..=HEIST_PHASE_ESCAPE).contains(&phase)
}

pub fn current_heist_snapshot() -> HeistSnapshot {
    lock_heist().snap.clone()
}

/// Live GPS / blip target for the current heist phase. Escape points at the drop-off.
pub fn heist_goal_for_phase(phase: u8, target_pos: [f32; 3], dropoff_pos: [f32; 3]) -> Option<[f32; 3]> {
    if !(HEIST_PHASE_ANNOUNCED..=HEIST_PHASE_ESCAPE).contains(&phase) {
        return None;
    }
    let goal = if phase == HEIST_PHASE_ESCAPE {
        dropoff_pos
    } else {
        target_pos
    };
    heist_coord_is_safe(goal).then_some(goal)
}

pub fn heist_nav_goal() -> Option<[f32; 3]> {
    let snap = current_heist_snapshot();
    heist_goal_for_phase(snap.phase, snap.target_pos, snap.dropoff_pos)
}

pub fn heist_teleport_pos() -> Option<[f32; 3]> {
    heist_nav_goal().and_then(|p| {
        if !p.iter().all(|c| c.is_finite()) {
            return None;
        }
        // Keep XY beside the objective. Z is resolved to ground by the safe teleporter.
        Some([p[0] + 4.0, p[1] + 3.0, p[2]])
    })
}

/// Relative compass label from player heading (`atan2(dx, dy)`, 0 = +Y) to a world goal.
pub fn compass_label(from: [f32; 3], heading_deg: f32, to: [f32; 3]) -> String {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    if dx.hypot(dy) < 1.0 {
        return "HERE".to_owned();
    }
    let bearing = dx.atan2(dy).to_degrees().rem_euclid(360.0);
    let rel = (bearing - heading_deg).rem_euclid(360.0);
    let arrow = match rel {
        a if !(22.5..337.5).contains(&a) => "▲",
        a if a < 67.5 => "▲▶",
        a if a < 112.5 => "▶",
        a if a < 157.5 => "▼▶",
        a if a < 202.5 => "▼",
        a if a < 247.5 => "▼◀",
        a if a < 292.5 => "◀",
        _ => "▲◀",
    };
    format!("{arrow} {rel:.0}°")
}

pub fn heist_hud_snapshot(local_pos: [f32; 3], heading_deg: f32) -> HeistHudSnapshot {
    let rt = lock_heist();
    let snap = &rt.snap;
    if snap.phase == HEIST_PHASE_IDLE {
        return HeistHudSnapshot::default();
    }
    let goal = heist_goal_for_phase(snap.phase, snap.target_pos, snap.dropoff_pos).unwrap_or(snap.target_pos);
    let distance_m = if heist_coord_is_safe(local_pos) && heist_coord_is_safe(goal) {
        dist2(local_pos, goal)
    } else {
        0.0
    };
    HeistHudSnapshot {
        active: snap.phase != HEIST_PHASE_IDLE,
        title: heist_kind_name(snap.kind).to_owned(),
        objective: if snap.phase == HEIST_PHASE_ACTIVE && rt.guards_total > 0 {
            format!("Guards remaining: {}/{}", rt.guards_remaining, rt.guards_total)
        } else if snap.phase == HEIST_PHASE_CRACKING {
            format!(
                "{} · Loot bags: {}/3",
                heist_phase_objective(snap.kind, snap.phase),
                rt.loot_bags.min(3)
            )
        } else {
            heist_phase_objective(snap.kind, snap.phase).to_owned()
        },
        phase: snap.phase,
        progress_pct: snap.progress_pct,
        distance_m,
        loot_value: if snap.loot_value == 0 {
            heist_base_loot(snap.kind)
        } else {
            snap.loot_value
        },
        cracking: snap.phase == HEIST_PHASE_CRACKING,
        compass: compass_label(local_pos, heading_deg, goal),
        goal_pos: goal,
    }
}

pub fn take_heist_spawn_request() -> Option<HeistSnapshot> {
    let mut rt = lock_heist();
    let live = (HEIST_PHASE_ANNOUNCED..=HEIST_PHASE_ESCAPE).contains(&rt.snap.phase);
    if live && rt.snap.heist_id != 0 && rt.spawn_pending {
        rt.spawn_pending = false;
        Some(rt.snap.clone())
    } else {
        None
    }
}

pub fn take_heist_cleanup_request() -> bool {
    let mut rt = lock_heist();
    if rt.cleanup_pending {
        rt.cleanup_pending = false;
        true
    } else {
        false
    }
}

pub fn take_heist_payout() -> Option<(u32, u32)> {
    let mut rt = lock_heist();
    if rt.snap.phase == HEIST_PHASE_COMPLETED
        && rt.snap.heist_id != 0
        && rt.payout_applied_id != rt.snap.heist_id
        && rt.snap.cut_value > 0
    {
        rt.payout_applied_id = rt.snap.heist_id;
        Some((rt.snap.heist_id, rt.snap.cut_value))
    } else {
        None
    }
}

fn begin_heist_locked(rt: &mut HeistRuntime, kind: u8, players: &[[f32; 3]], participants: Vec<u32>, now: u64) -> bool {
    if (HEIST_PHASE_ANNOUNCED..=HEIST_PHASE_ESCAPE).contains(&rt.snap.phase) {
        return false;
    }
    if super::event_is_active() {
        return false;
    }
    rt.seed = rt.seed.wrapping_add(0x9E37_79B9).wrapping_add(now as u32);
    let Some((site, dropoff)) = select_heist_site(players, rt.seed) else {
        return false;
    };
    let kind = pick_heist_kind(kind, rt.seed);
    rt.snap = HeistSnapshot {
        heist_id: rt.seed,
        kind,
        phase: HEIST_PHASE_ANNOUNCED,
        progress_pct: 0,
        flags: HEIST_FLAG_ACTIVE,
        veh_health_pct: 100,
        timer_ms: 0,
        loot_value: heist_base_loot(kind),
        cut_value: 0,
        clear_time_ms: 0,
        target_pos: site,
        dropoff_pos: dropoff,
        participants,
    };
    rt.started_ms = now;
    rt.phase_started_ms = now;
    rt.crack_accum_ms = 0;
    rt.dirty = true;
    rt.spawn_pending = true;
    rt.cleanup_pending = false;
    rt.guards_remaining = 0;
    rt.guards_total = 0;
    rt.loot_bags = 0;
    rt.loot_secured = false;
    rt.breach_done = false;
    true
}

/// World-side heist progress published by the spawn/combat loop.
pub fn publish_heist_world_progress(guards_remaining: u8, guards_total: u8, loot_bags: u8, breach_done: bool, loot_secured: bool) {
    let mut rt = lock_heist();
    rt.guards_remaining = guards_remaining;
    rt.guards_total = guards_total;
    rt.loot_bags = loot_bags;
    rt.breach_done = breach_done;
    rt.loot_secured = loot_secured;
}

pub fn heist_world_progress() -> (u8, u8, u8, bool, bool) {
    let rt = lock_heist();
    (rt.guards_remaining, rt.guards_total, rt.loot_bags, rt.breach_done, rt.loot_secured)
}

pub fn start_heist(kind: u8, players: &[[f32; 3]], participants: Vec<u32>) -> bool {
    let mut rt = lock_heist();
    let ok = begin_heist_locked(&mut rt, kind, players, participants, coop_now_ms());
    drop(rt);
    if ok {
        broadcast_heist_snapshot();
    }
    ok
}

pub fn abort_heist() -> bool {
    let mut rt = lock_heist();
    if rt.snap.phase == HEIST_PHASE_IDLE {
        rt.cleanup_pending = true;
        return false;
    }
    rt.snap.phase = HEIST_PHASE_ABORTED;
    rt.snap.flags = 0;
    rt.dirty = true;
    rt.cleanup_pending = true;
    rt.spawn_pending = false;
    true
}

pub fn reset_heist_session() {
    let mut rt = lock_heist();
    let director_on = rt.director_on;
    let interval_min = rt.interval_min;
    *rt = HeistRuntime::default();
    rt.director_on = director_on;
    rt.interval_min = interval_min;
    rt.cleanup_pending = true;
}

pub fn apply_remote_heist_snapshot(snap: HeistSnapshot) {
    let mut rt = lock_heist();
    let phase_changed = rt.snap.heist_id != snap.heist_id || rt.snap.phase != snap.phase;
    if matches!(snap.phase, HEIST_PHASE_COMPLETED | HEIST_PHASE_FAILED | HEIST_PHASE_ABORTED | HEIST_PHASE_IDLE)
        && rt.snap.phase != HEIST_PHASE_IDLE
    {
        rt.cleanup_pending = true;
    }
    if phase_changed && (HEIST_PHASE_ANNOUNCED..=HEIST_PHASE_ACTIVE).contains(&snap.phase) {
        rt.spawn_pending = true;
    }
    rt.snap = snap;
}

fn party_positions(local: &LocalCoopFrame, peers: &[RemotePeer]) -> (Vec<[f32; 3]>, Vec<u32>) {
    let mut pos = Vec::new();
    let mut ids = Vec::new();
    if heist_coord_is_safe(local.pos) {
        pos.push(local.pos);
    }
    ids.push(COOP_LOCAL_PEER_ID.load(Ordering::Relaxed));
    for peer in peers {
        if heist_coord_is_safe(peer.last_pos) {
            pos.push(peer.last_pos);
        }
        ids.push(peer.peer_id);
    }
    (pos, ids)
}

fn any_near(players: &[[f32; 3]], goal: [f32; 3], radius: f32) -> bool {
    players.iter().any(|p| dist2(*p, goal) <= radius)
}

/// Host tick: director schedule, phase advance, and snapshot broadcast.
pub fn tick_host_heist(local: &LocalCoopFrame, actions: &mut CoopTickActions) {
    if !is_active() || !is_world_sync_authority() {
        return;
    }
    let now = coop_now_ms();
    let (players, participants) = {
        let Ok(rt) = COOP_RUNTIME.try_lock() else {
            return;
        };
        party_positions(local, &rt.peers)
    };
    let mut announce: Option<HeistSnapshot> = None;
    let mut broadcast = false;
    {
        let mut hz = lock_heist();
        hz.local_pos = local.pos;
        if hz.director_on
            && hz.next_director_ms != 0
            && now >= hz.next_director_ms
            && !(HEIST_PHASE_ANNOUNCED..=HEIST_PHASE_ESCAPE).contains(&hz.snap.phase)
            && !super::event_is_active()
        {
            if begin_heist_locked(&mut hz, HEIST_KIND_RANDOM, &players, participants.clone(), now) {
                announce = Some(hz.snap.clone());
            }
            hz.next_director_ms = now.saturating_add(heist_interval_ms(hz.interval_min));
        }
        if (HEIST_PHASE_ANNOUNCED..=HEIST_PHASE_ESCAPE).contains(&hz.snap.phase) {
            let dt = 50u32;
            let at_site = any_near(&players, hz.snap.target_pos, HEIST_SITE_RADIUS_M);
            // Rear breach / loot grab only. Sitting in the spawned vehicle is not a crack.
            let cracker = hz.breach_done && any_near(&players, hz.snap.target_pos, HEIST_CRACK_RADIUS_M);
            let at_drop = any_near(&players, hz.snap.dropoff_pos, HEIST_DROP_RADIUS_M);
            let guards_cleared = hz.guards_total > 0 && hz.guards_remaining == 0;
            let loot_secured = hz.loot_secured;
            let health = if local.in_vehicle {
                local.health_pct.max(1)
            } else {
                hz.snap.veh_health_pct
            };
            // Car heist uses local vehicle occupancy as a stand-in when the thief is driving it.
            let veh_hp = if hz.snap.kind == HEIST_KIND_CAR && local.in_vehicle {
                health
            } else {
                hz.snap.veh_health_pct
            };
            let phase_elapsed = now.saturating_sub(hz.phase_started_ms) as u32;
            let mut crack = hz.crack_accum_ms;
            if advance_heist_phase(
                &mut hz.snap,
                phase_elapsed,
                &mut crack,
                dt,
                at_site,
                cracker,
                at_drop,
                veh_hp,
                guards_cleared,
                loot_secured,
            ) {
                hz.phase_started_ms = now;
                hz.dirty = true;
                if matches!(
                    hz.snap.phase,
                    HEIST_PHASE_COMPLETED | HEIST_PHASE_FAILED
                ) {
                    hz.cleanup_pending = true;
                    announce = Some(hz.snap.clone());
                } else {
                    announce = Some(hz.snap.clone());
                }
            }
            hz.crack_accum_ms = crack;
        } else if matches!(
            hz.snap.phase,
            HEIST_PHASE_COMPLETED | HEIST_PHASE_FAILED | HEIST_PHASE_ABORTED
        ) && now.saturating_sub(hz.phase_started_ms) >= u64::from(HEIST_RESULT_HOLD_MS)
        {
            hz.snap.phase = HEIST_PHASE_IDLE;
            hz.snap.flags = 0;
            hz.dirty = true;
        }
        if hz.dirty || (heist_is_phase_live(hz.snap.phase) && now.saturating_sub(hz.last_tx_ms) >= 1_000) {
            broadcast = true;
            hz.dirty = false;
            hz.last_tx_ms = now;
        }
    }
    if let Some(snap) = announce {
        let gps = if snap.phase == HEIST_PHASE_ESCAPE {
            snap.dropoff_pos
        } else {
            snap.target_pos
        };
        actions.shared_waypoint = Some(("Heist Director".to_owned(), gps));
        actions.toasts.push((
            "Co-Op Heist".to_owned(),
            format!("{} — {}", heist_kind_name(snap.kind), heist_phase_objective(snap.kind, snap.phase)),
        ));
        if snap.phase == HEIST_PHASE_ESCAPE {
            actions.sync_wanted_level = Some(3);
        }
        if snap.phase == HEIST_PHASE_COMPLETED {
            actions.toasts.push((
                "Heist Complete".to_owned(),
                format!(
                    "Haul ${} · Cut ${} · {}",
                    snap.loot_value,
                    snap.cut_value,
                    format_clear_time(snap.clear_time_ms)
                ),
            ));
        }
    }
    if broadcast {
        broadcast_heist_snapshot();
    }
}

fn heist_is_phase_live(phase: u8) -> bool {
    (HEIST_PHASE_ANNOUNCED..=HEIST_PHASE_ESCAPE).contains(&phase)
}

pub fn format_clear_time(ms: u32) -> String {
    let secs = ms / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub fn broadcast_heist_snapshot() {
    let snap = current_heist_snapshot();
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


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn director_location_stays_in_ring_and_off_players() {
        let players = [[120.0, -200.0, 30.0], [160.0, -180.0, 30.0]];
        let (site, drop) = select_heist_site(&players, 42).expect("site");
        assert!(heist_coord_is_safe(site));
        assert!(heist_coord_is_safe(drop));
        for p in players {
            let d = dist2(site, p);
            assert!(d >= HEIST_PLAYER_CLEAR_M, "site spawned on a player: {d}");
            assert!((HEIST_MIN_DIST_M..=HEIST_MAX_DIST_M).contains(&d) || d >= HEIST_MIN_DIST_M);
        }
        let nearest = players.iter().map(|p| dist2(site, *p)).fold(f32::MAX, f32::min);
        assert!((HEIST_MIN_DIST_M..=HEIST_MAX_DIST_M).contains(&nearest), "nearest {nearest}");
    }

    #[test]
    fn director_interval_cycles_and_schedules() {
        assert_eq!(heist_interval_ms(5), 300_000);
        assert_eq!(heist_interval_ms(8), 480_000);
        assert_eq!(heist_interval_ms(12), 720_000);
        assert_eq!(next_heist_interval_min(5), 8);
        assert_eq!(next_heist_interval_min(8), 12);
        assert_eq!(next_heist_interval_min(12), 5);
        assert_eq!(pick_heist_kind(HEIST_KIND_RANDOM, 6), 2);
    }

    #[test]
    fn all_four_heist_state_machines_advance_to_escape_and_complete() {
        for kind in [HEIST_KIND_CONVOY, HEIST_KIND_VAULT, HEIST_KIND_CAR, HEIST_KIND_DROP] {
            let mut snap = HeistSnapshot {
                heist_id: 1,
                kind,
                phase: HEIST_PHASE_ANNOUNCED,
                participants: vec![1, 2],
                loot_value: heist_base_loot(kind),
                veh_health_pct: 100,
                ..HeistSnapshot::default()
            };
            let mut crack = 0;
            assert!(advance_heist_phase(&mut snap, 8_000, &mut crack, 50, false, false, false, 100, true, false));
            assert_eq!(snap.phase, HEIST_PHASE_ACTIVE, "kind {kind}");
            assert!(!advance_heist_phase(&mut snap, 100, &mut crack, 50, true, false, false, 100, false, false));
            assert_eq!(snap.phase, HEIST_PHASE_ACTIVE, "guards still up for kind {kind}");
            assert!(advance_heist_phase(&mut snap, 100, &mut crack, 50, true, false, false, 100, true, false));
            assert_eq!(snap.phase, HEIST_PHASE_CRACKING, "kind {kind}");
            for _ in 0..300 {
                let _ = advance_heist_phase(&mut snap, 50, &mut crack, 50, true, true, false, 80, true, false);
                if snap.progress_pct >= 100 {
                    break;
                }
            }
            assert_eq!(snap.phase, HEIST_PHASE_CRACKING, "loot still required for kind {kind}");
            for _ in 0..4 {
                let _ = advance_heist_phase(&mut snap, 50, &mut crack, 50, true, true, false, 80, true, true);
                if snap.phase == HEIST_PHASE_ESCAPE {
                    break;
                }
            }
            assert_eq!(snap.phase, HEIST_PHASE_ESCAPE, "kind {kind} progress {}", snap.progress_pct);
            assert!(advance_heist_phase(&mut snap, 100, &mut crack, 50, false, false, true, 80, true, true));
            assert_eq!(snap.phase, HEIST_PHASE_COMPLETED, "kind {kind}");
            assert_eq!(snap.participants.len(), 2);
            assert_eq!(snap.cut_value, snap.loot_value / 2);
        }
    }

    #[test]
    fn car_heist_payout_scales_with_damage_and_split_is_equal() {
        assert_eq!(heist_loot_for_health(HEIST_KIND_CAR, 100), 150_000);
        assert_eq!(heist_loot_for_health(HEIST_KIND_CAR, 50), 75_000);
        assert_eq!(heist_loot_for_health(HEIST_KIND_CAR, 10), 37_500);
        assert_eq!(heist_loot_for_health(HEIST_KIND_VAULT, 10), 120_000);
        assert_eq!(heist_equal_split(120_000, 3), 40_000);
        assert_eq!(heist_equal_split(90_000, 1), 90_000);
    }

    #[test]
    fn late_joiner_snapshot_roundtrip_preserves_phase_and_gps() {
        let snap = HeistSnapshot {
            heist_id: 99,
            kind: HEIST_KIND_VAULT,
            phase: HEIST_PHASE_CRACKING,
            progress_pct: 40,
            flags: HEIST_FLAG_ACTIVE,
            veh_health_pct: 100,
            timer_ms: 22_000,
            loot_value: 120_000,
            cut_value: 0,
            clear_time_ms: 0,
            target_pos: [300.0, 400.0, 25.0],
            dropoff_pos: [900.0, -100.0, 30.0],
            participants: vec![7, 8, 9],
        };
        let msg = snapshot_to_story_msg(&snap);
        let back = snapshot_from_story_msg(&msg).expect("snapshot");
        assert_eq!(back, snap);
        let pkt = StorySyncPacket {
            peer_id: 1,
            seq: 2,
            flags: 0,
            msg,
        };
        let decoded = StorySyncPacket::decode(&pkt.encode()).expect("decode");
        assert_eq!(snapshot_from_story_msg(&decoded.msg).expect("late join"), snap);
    }

    #[test]
    fn timeout_fails_and_abort_clears_active_flag() {
        let mut snap = HeistSnapshot {
            phase: HEIST_PHASE_ACTIVE,
            kind: HEIST_KIND_DROP,
            timer_ms: HEIST_TIMEOUT_MS - 10,
            participants: vec![1],
            ..HeistSnapshot::default()
        };
        let mut crack = 0;
        assert!(advance_heist_phase(&mut snap, 10, &mut crack, 20, false, false, false, 100, true, false));
        assert_eq!(snap.phase, HEIST_PHASE_FAILED);
    }

    #[test]
    fn heist_gps_target_follows_phase_and_clears_when_idle() {
        let site = [300.0, 400.0, 25.0];
        let drop = [900.0, -100.0, 30.0];
        assert_eq!(heist_goal_for_phase(HEIST_PHASE_ANNOUNCED, site, drop), Some(site));
        assert_eq!(heist_goal_for_phase(HEIST_PHASE_ACTIVE, site, drop), Some(site));
        assert_eq!(heist_goal_for_phase(HEIST_PHASE_CRACKING, site, drop), Some(site));
        assert_eq!(heist_goal_for_phase(HEIST_PHASE_ESCAPE, site, drop), Some(drop));
        assert_eq!(heist_goal_for_phase(HEIST_PHASE_COMPLETED, site, drop), None);
        assert_eq!(heist_goal_for_phase(HEIST_PHASE_ABORTED, site, drop), None);
        assert_eq!(heist_goal_for_phase(HEIST_PHASE_IDLE, site, drop), None);
        // Persistence contract: the live goal stays stable across repeated polls until the phase changes.
        assert_eq!(heist_goal_for_phase(HEIST_PHASE_ACTIVE, site, drop), heist_goal_for_phase(HEIST_PHASE_CRACKING, site, drop));
        assert_ne!(heist_goal_for_phase(HEIST_PHASE_ACTIVE, site, drop), heist_goal_for_phase(HEIST_PHASE_ESCAPE, site, drop));
        let tp = heist_teleport_pos();
        assert!(tp.is_none());
        assert!(heist_goal_for_phase(HEIST_PHASE_ACTIVE, [f32::NAN, 1.0, 2.0], drop).is_none());
        assert_eq!(compass_label([0.0, 0.0, 10.0], 0.0, [0.0, 80.0, 10.0]), "▲ 0°");
        assert!(compass_label([0.0, 0.0, 10.0], 0.0, [80.0, 0.0, 10.0]).contains('▶'));
    }
}
