//! Automatic save/restore for The Sift's wasm mob-goal state.
//!
//! State is mirrored into one entity scoreboard tag (`thesift_ai:...`) stored
//! in saved NBT, restored in `entity_tick_pre`, and rewritten periodically or
//! when a meaningful transition happens.

use mod_api::*;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};

const TAG_PREFIX: &str = "thesift_ai:";
const TAG_VERSION: u32 = 1;
const SAVE_PERIOD: u32 = 10;

#[derive(Clone, Copy, Default)]
pub struct WanderData {
    pub dest: Option<[f64; 3]>,
    pub remaining: u32,
    pub nav: u32,
    pub attempts: u32,
}

pub struct AiState {
    pub target_uuid: Option<u128>,
    pub attack_cd: i64,
    pub hits: u32,
    pub combat_ticks: u32,
    pub combat_nav: u32,
    pub strafe_dir: f64,
    pub leap_cd: u32,
    pub last_target: u32,
    pub melee_req: bool,
    pub shoot_req: bool,
    pub shoot_power: f32,
    pub shoot_at: [f64; 3],
    pub target_scans: u32,
    pub npc_scans: u32,
    pub wander: [WanderData; 2],
    pub since_save: u32,
    pub dirty: bool,
    pub loaded: bool,
    pub has_tag: bool,
    // --- specialized per-entity AI state (AI v2) ---
    pub mode: i32,
    pub timer: i32,
    pub timer2: i32,
    pub count: i32,
    pub flags: u32,
    pub ref_uuid: Option<u128>,
    pub pos: [f64; 3],
    pub pos2: [f64; 3],
    pub value: f64,
    pub tamed: bool,
    pub sitting: bool,
    pub owner: Option<u128>,
    pub color: i32,
    pub social: i64,
    pub anger_ticks: i32,
    pub goals_reset: bool,
    // --- Siftite recovery / Warden petting (AI v3) ---
    pub petting_ticks: i32,
    pub petter: Option<u128>,
    pub delivery_order: i64,
    pub delivery_owner: Option<u128>,
}

impl Default for AiState {
    fn default() -> Self {
        Self {
            target_uuid: None,
            attack_cd: 0,
            hits: 0,
            combat_ticks: 0,
            combat_nav: 0,
            strafe_dir: 1.0,
            leap_cd: 0,
            last_target: 0,
            melee_req: false,
            shoot_req: false,
            shoot_power: 1.5,
            shoot_at: [0.0; 3],
            target_scans: 0,
            npc_scans: 0,
            wander: [WanderData::default(); 2],
            since_save: 0,
            dirty: false,
            loaded: false,
            has_tag: false,
            mode: 0,
            timer: 0,
            timer2: 0,
            count: 0,
            flags: 0,
            ref_uuid: None,
            pos: [0.0; 3],
            pos2: [0.0; 3],
            value: 0.0,
            tamed: false,
            sitting: false,
            owner: None,
            color: 0,
            social: 0,
            anger_ticks: 0,
            goals_reset: false,
            petting_ticks: 0,
            petter: None,
            delivery_order: 0,
            delivery_owner: None,
        }
    }
}

static STATES: OnceLock<Mutex<HashMap<u32, AiState>>> = OnceLock::new();

fn map() -> &'static Mutex<HashMap<u32, AiState>> {
    STATES.get_or_init(Default::default)
}

pub fn lock() -> MutexGuard<'static, HashMap<u32, AiState>> {
    map().lock().unwrap_or_else(|e| e.into_inner())
}

pub fn reset() {
    lock().clear();
}

pub fn with_state<R>(id: u32, f: impl FnOnce(&mut AiState) -> R) -> R {
    let mut states = lock();
    f(states.entry(id).or_default())
}

pub fn ensure_loaded(host: &mut dyn ServerHost, entity: EntityRef, kind: &str) {
    if !kind.starts_with("the_sift:") {
        return;
    }
    {
        let states = lock();
        if states.get(&entity.id()).is_some_and(|s| s.loaded) {
            return;
        }
    }
    let tags = entity.tags(host).unwrap_or_default();
    let mut state = tags
        .iter()
        .find(|t| t.starts_with(TAG_PREFIX))
        .and_then(|t| decode(t))
        .unwrap_or_default();
    state.loaded = true;
    state.has_tag = tags.iter().any(|t| t.starts_with(TAG_PREFIX));
    state.dirty = false;
    state.since_save = 0;

    if let Some(uuid) = state.target_uuid {
        if let Some(mob) = host.mob(entity) {
            if let Some(level) = entity.level(host) {
                if let Some(target_entity) = level.entity_by_uuid(host, EntityUuid(uuid)) {
                    if target_entity.id() != entity.id() {
                        if let Some(living) = host.living(target_entity) {
                            if living.health(host).unwrap_or(0.0) > 0.0 {
                                let _ = mob.set_target(host, Some(living));
                            }
                        }
                    }
                }
            }
        }
    }
    lock().insert(entity.id(), state);
}

pub fn maybe_save(host: &mut dyn ServerHost, entity: EntityRef, mob: Option<MobRef>) {
    let id = entity.id();
    let mut states = lock();
    let Some(state) = states.get_mut(&id) else { return };
    if !state.loaded {
        return;
    }
    if let Some(mob) = mob {
        let new_target = mob.target(host).and_then(|t| t.entity().uuid(host));
        if new_target != state.target_uuid {
            state.target_uuid = new_target;
            state.dirty = true;
        }
    }
    state.since_save = state.since_save.saturating_add(1);
    if !state.dirty && state.since_save < SAVE_PERIOD {
        return;
    }
    state.since_save = 0;
    state.dirty = false;
    let meaningful = is_meaningful(state);
    let encoded = meaningful.then(|| encode(state));
    let had_tag = state.has_tag;
    drop(states);

    if let Some(value) = encoded {
        write_tag(host, entity, &value);
        let mut states = lock();
        if let Some(state) = states.get_mut(&id) {
            state.has_tag = true;
        }
    } else if had_tag {
        remove_tags(host, entity);
        let mut states = lock();
        if let Some(state) = states.get_mut(&id) {
            state.has_tag = false;
        }
    }
}

fn is_meaningful(st: &AiState) -> bool {
    st.target_uuid.is_some()
        || st.attack_cd > 0
        || st.combat_ticks > 0
        || st.combat_nav > 0
        || st.leap_cd > 0
        || st.wander.iter().any(|w| w.dest.is_some() || w.remaining > 0 || w.nav > 0)
        || st.mode != 0
        || st.timer != 0
        || st.timer2 != 0
        || st.count != 0
        || st.flags != 0
        || st.ref_uuid.is_some()
        || st.pos != [0.0; 3]
        || st.pos2 != [0.0; 3]
        || st.value != 0.0
        || st.tamed
        || st.sitting
        || st.owner.is_some()
        || st.color != 0
        || st.social != 0
        || st.anger_ticks != 0
        || st.petting_ticks != 0
        || st.petter.is_some()
        || st.delivery_order != 0
        || st.delivery_owner.is_some()
}

fn write_tag(host: &mut dyn ServerHost, entity: EntityRef, value: &str) {
    let tags = entity.tags(host).unwrap_or_default();
    if tags.iter().len() == 1 && tags[0] == value {
        return;
    }
    if tags.iter().any(|t| t == value)
        && tags.iter().filter(|t| t.starts_with(TAG_PREFIX)).count() == 1
    {
        return;
    }
    for t in tags.iter().filter(|t| t.starts_with(TAG_PREFIX)) {
        entity.remove_tag(host, t);
    }
    entity.add_tag(host, value);
}

fn remove_tags(host: &mut dyn ServerHost, entity: EntityRef) {
    let tags = entity.tags(host).unwrap_or_default();
    for t in tags.iter().filter(|t| t.starts_with(TAG_PREFIX)) {
        entity.remove_tag(host, t);
    }
}

fn fbits(v: f64) -> String {
    format!("{:x}", v.to_bits())
}

fn parse_fbits(s: &str) -> Option<f64> {
    u64::from_str_radix(s, 16).ok().map(f64::from_bits)
}

fn encode(st: &AiState) -> String {
    let target = st.target_uuid.map_or_else(|| "-".to_string(), |u| format!("{u:x}"));
    let mut parts: Vec<String> = Vec::with_capacity(24);
    parts.push(format!("{TAG_PREFIX}2"));
    parts.push(target);
    parts.push(st.attack_cd.to_string());
    parts.push(st.hits.to_string());
    parts.push(st.combat_ticks.to_string());
    parts.push(st.combat_nav.to_string());
    parts.push(if st.strafe_dir < 0.0 { "-1".into() } else { "1".into() });
    parts.push(st.leap_cd.to_string());
    parts.push(st.target_scans.to_string());
    parts.push(st.npc_scans.to_string());
    for w in st.wander {
        match w.dest {
            Some(d) => {
                parts.push("1".into());
                parts.push(fbits(d[0]));
                parts.push(fbits(d[1]));
                parts.push(fbits(d[2]));
            }
            None => {
                parts.push("0".into());
                parts.push("0".into());
                parts.push("0".into());
                parts.push("0".into());
            }
        }
        parts.push(w.remaining.to_string());
        parts.push(w.nav.to_string());
        parts.push(w.attempts.to_string());
    }
    let refu = st.ref_uuid.map_or_else(|| "-".to_string(), |u| format!("{u:x}"));
    let owner = st.owner.map_or_else(|| "-".to_string(), |u| format!("{u:x}"));
    parts.push(refu);
    for v in st.pos { parts.push(fbits(v)); }
    for v in st.pos2 { parts.push(fbits(v)); }
    parts.push(fbits(st.value));
    parts.push(if st.tamed { "1".into() } else { "0".into() });
    parts.push(if st.sitting { "1".into() } else { "0".into() });
    parts.push(owner);
    parts.push(st.color.to_string());
    parts.push(st.social.to_string());
    parts.push(st.anger_ticks.to_string());
    let petter = st.petter.map_or_else(|| "-".to_string(), |u| format!("{u:x}"));
    let downer = st.delivery_owner.map_or_else(|| "-".to_string(), |u| format!("{u:x}"));
    parts.push(st.petting_ticks.to_string());
    parts.push(petter);
    parts.push(st.delivery_order.to_string());
    parts.push(downer);
    let count = parts.len() - 1;
    parts[0] = format!("{TAG_PREFIX}3");
    parts.join(",")
}

fn decode(tag: &str) -> Option<AiState> {
    let parts: Vec<&str> = tag.split(',').collect();
    let head = format!("{TAG_PREFIX}{TAG_VERSION}");
    let v2 = format!("{TAG_PREFIX}2");
    let v3 = format!("{TAG_PREFIX}3");
    if !(parts[0] == head && parts.len() == 24) && !(parts[0] == v2 && parts.len() == 38) && !(parts[0] == v3 && parts.len() == 42) {
        return None;
    }
    let target_uuid = match parts[1] {
        "-" => None,
        s => Some(u128::from_str_radix(s, 16).ok()?),
    };
    let mut st = AiState::default();
    st.target_uuid = target_uuid;
    st.attack_cd = parts[2].parse().ok()?;
    st.hits = parts[3].parse().ok()?;
    st.combat_ticks = parts[4].parse().ok()?;
    st.combat_nav = parts[5].parse().ok()?;
    st.strafe_dir = if parts[6] == "-1" { -1.0 } else { 1.0 };
    st.leap_cd = parts[7].parse().ok()?;
    st.target_scans = parts[8].parse().ok()?;
    st.npc_scans = parts[9].parse().ok()?;
    let mut p = 10;
    for wi in 0..2 {
        let present = parts[p] == "1";
        let x = parse_fbits(parts[p + 1])?;
        let y = parse_fbits(parts[p + 2])?;
        let z = parse_fbits(parts[p + 3])?;
        let w = &mut st.wander[wi];
        w.dest = present.then_some([x, y, z]);
        w.remaining = parts[p + 4].parse().ok()?;
        w.nav = parts[p + 5].parse().ok()?;
        w.attempts = parts[p + 6].parse().ok()?;
        p += 7;
    }
    if parts[0] == v2 || parts[0] == v3 {
        let pu = |s: &str| -> Option<Option<u128>> { if s == "-" { Some(None) } else { Some(Some(u128::from_str_radix(s, 16).ok()?)) } };
        st.ref_uuid = pu(parts[p])?; p += 1;
        st.pos = [parse_fbits(parts[p])?, parse_fbits(parts[p + 1])?, parse_fbits(parts[p + 2])?]; p += 3;
        st.pos2 = [parse_fbits(parts[p])?, parse_fbits(parts[p + 1])?, parse_fbits(parts[p + 2])?]; p += 3;
        st.value = parse_fbits(parts[p])?; p += 1;
        st.tamed = parts[p] == "1"; p += 1;
        st.sitting = parts[p] == "1"; p += 1;
        st.owner = pu(parts[p])?; p += 1;
        st.color = parts[p].parse().ok()?; p += 1;
        st.social = parts[p].parse().ok()?; p += 1;
        st.anger_ticks = parts[p].parse().ok()?; p += 1;
        if parts[0] == v3 {
            st.petting_ticks = parts[p].parse().ok()?; p += 1;
            st.petter = pu(parts[p])?; p += 1;
            st.delivery_order = parts[p].parse().ok()?; p += 1;
            st.delivery_owner = pu(parts[p])?;
        }
    }
    Some(st)
}
