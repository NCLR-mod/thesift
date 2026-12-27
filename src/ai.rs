//! Mob AI for The Sift: a faithful re-implementation of the original mod's
//! per-entity goal selectors, state machines and custom projectiles.
//!
//! Vanilla template goals (zombie melee, witch potions, phantom swoop, ...)
//! are cleared on first tick and replaced by the logic below, executed from
//! `entity_tick_post` (ServerHost) so interactions, damage, spawning and block
//! edits are all authoritative server-side.

use mod_api::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::ai_save;

pub fn register(r: &mut dyn Registrar) {
    for id in ALL {
        r.entity_tick_each(&format!("the_sift:{id}"));
    }
    // Goals are driven from entity_tick_post; register one inert goal so the
    // engine still reports entity_tick_listened for every mob kind.
    for id in ALL {
        r.wasm_goal::<IdleGoal>(&format!("the_sift:{id}"), 8, false);
    }
    r.entity_tick_each("the_sift:mini_rift");
    // The original mod mixes into vanilla Warden: it pets calm DarkSniffers
    // and never targets Sculker-family mobs. Drive that from entity ticks.
    r.entity_tick_each("minecraft:warden");
}

const ALL: &[&str] = &[
    "blub", "dark_sniffer", "echo_golem", "monarch", "monarch_echo", "nester",
    "nuzzle", "pollinator", "scavenger", "seedling", "singer", "slabber", "stalker",
    "siftite_return",
];

#[derive(Default)]
struct IdleGoal;
impl WasmGoal for IdleGoal {
    fn name(&self) -> &'static str { "TheSiftIdle" }
    fn can_use(&mut self, _cx: &mut WasmGoalCx<'_>) -> bool { false }
}

pub fn on_wasm_goal(host: &dyn Host, event: &mut WasmMobGoalEvent<'_>) -> Option<WasmGoalAnswer> {
    mod_api::dispatch_registered_wasm_goal(host, event.kind, event.instance, event.op, event.mob)
}

pub fn on_entity_pre(host: &mut dyn ServerHost, entity: EntityRef, kind: &str) {
    ai_save::ensure_loaded(host, entity, kind);
}

static SEED: AtomicU64 = AtomicU64::new(1);
fn next_seed() -> u64 { SEED.fetch_add(1, Ordering::Relaxed) }
fn rnd(n: u64) -> u32 {
    (((next_seed().wrapping_mul(6364136223846793005) >> 17) % n.max(1)) as u32)
}
fn rndf() -> f64 {
    ((next_seed().wrapping_mul(6364136223846793005) >> 11) as f64) / ((1u64 << 53) as f64)
}
fn pseudo_rand(seed: u64) -> f64 {
    let x = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    ((x >> 11) as f64) / ((1u64 << 53) as f64)
}

// ---------------------------------------------------------------------------
// geometry / entity helpers
// ---------------------------------------------------------------------------

fn dist_sqr(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0]; let dy = a[1] - b[1]; let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}
fn hdist_sqr(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0]; let dz = a[2] - b[2];
    dx * dx + dz * dz
}
fn dist(a: [f64; 3], b: [f64; 3]) -> f64 { dist_sqr(a, b).sqrt() }
fn norm(v: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1e-9 { [0.0; 3] } else { [v[0] / l, v[1] / l, v[2] / l] }
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] { [a[0] + b[0], a[1] + b[1], a[2] + b[2]] }
fn mul(a: [f64; 3], s: f64) -> [f64; 3] { [a[0] * s, a[1] * s, a[2] * s] }
fn clamp(v: f64, a: f64, b: f64) -> f64 { v.max(a).min(b) }
fn floor(v: [f64; 3]) -> [i32; 3] { [v[0].floor() as i32, v[1].floor() as i32, v[2].floor() as i32] }

fn kind_id(host: &dyn Host, e: EntityRef) -> String {
    e.kind(host).map(|k| k.id(host)).unwrap_or_default()
}
fn is_player(host: &dyn Host, e: EntityRef) -> bool { kind_id(host, e) == "minecraft:player" }
fn short_kind(host: &dyn Host, e: EntityRef) -> String {
    let k = kind_id(host, e);
    k.strip_prefix("the_sift:").unwrap_or(&k).to_owned()
}
fn alive_living(host: &dyn Host, e: EntityRef) -> Option<LivingRef> {
    let l = host.living(e)?;
    (l.health(host)? > 0.0).then_some(l)
}
fn los(host: &dyn Host, a: EntityRef, b: EntityRef) -> bool {
    match host.living(a) {
        Some(l) => l.has_line_of_sight(host, b) != Some(false),
        None => true,
    }
}
fn eye(host: &dyn Host, e: EntityRef) -> [f64; 3] {
    let p = e.position(host).unwrap_or([0.0; 3]);
    [p[0], p[1] + e.eye_height(host).unwrap_or(1.6) as f64, p[2]]
}
fn entity_uuid(host: &mut dyn ServerHost, e: EntityRef) -> Option<u128> { e.uuid(host) }

fn player_ok(host: &dyn Host, living: LivingRef, e: EntityRef) -> bool {
    if let Some(player) = living.player(host) {
        if let Some(gm) = player.game_mode(host) {
            if matches!(gm, GameMode::Creative | GameMode::Spectator) { return false; }
        }
    }
    let _ = e;
    living.health(host).unwrap_or(0.0) > 0.0
}
fn disguised(host: &dyn Host, living: LivingRef) -> bool {
    living.equipment(host, EquipmentSlot::Head)
        .is_some_and(|s| s.item().id(host) == "the_sift:sifter_cap")
}
fn is_sifter_member(host: &dyn Host, e: EntityRef) -> bool {
    matches!(short_kind(host, e).as_str(), "seedling" | "nester" | "pollinator")
}
fn is_sculker(host: &dyn Host, e: EntityRef) -> bool {
    let k = kind_id(host, e);
    if k == "minecraft:warden" { return true; }
    matches!(short_kind(host, e).as_str(), "scavenger" | "stalker" | "dark_sniffer" | "monarch")
        || host.entity_type_in_tag(&k, "the_sift:sculkers")
}
fn is_sifter_enemy(host: &dyn Host, e: EntityRef) -> bool {
    matches!(short_kind(host, e).as_str(), "scavenger" | "stalker" | "dark_sniffer")
}

fn play(host: &mut dyn ServerHost, level: LevelRef, at: [f64; 3], id: &str, vol: f32, pitch: f32) {
    let _ = level.play_sound(host, id, at, SoundSource::Neutral, vol, pitch);
}
fn hurt(host: &mut dyn ServerHost, attacker: Option<EntityRef>, victim: EntityRef, amount: f32) {
    let _ = victim.hurt(host, "minecraft:mob_attack", amount, attacker, attacker);
}

fn spawn_at(host: &mut dyn ServerHost, level: LevelRef, kind: &str, pos: [f64; 3], reason: SpawnReason) -> Option<EntityRef> {
    level.spawn_mob(host, kind, pos, reason)
}

fn block_name(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> String {
    let Some(state) = level.block_state(host, pos) else { return "minecraft:air".into() };
    let raw = host.block_state_string(state).unwrap_or_default();
    raw.split(['[', '{']).next().unwrap_or("").to_owned()
}
fn is_passable(name: &str) -> bool {
    name == "minecraft:air" || name == "minecraft:water" || name == "minecraft:cave_air" || name == "minecraft:void_air"
}
fn solid_at(host: &dyn Host, level: LevelRef, pos: [i32; 3]) -> bool {
    !is_passable(&block_name(host, level, pos))
}

fn find_block_near(host: &mut dyn ServerHost, level: LevelRef, center: [f64; 3], block_id: &str, hr: i32, vr: i32) -> Option<[i32; 3]> {
    let cx = center[0].floor() as i32 >> 4;
    let cz = center[2].floor() as i32 >> 4;
    let cr = (hr >> 4) + 1;
    let key = host.block_key(block_id)?;
    let min_y = center[1].floor() as i32 - vr;
    let max_y = center[1].floor() as i32 + vr;
    let mut best: Option<(f64, [i32; 3])> = None;
    for ccx in (cx - cr)..=(cx + cr) {
        for ccz in (cz - cr)..=(cz + cr) {
            let Some(chunk) = level.chunk_ref(host, [ccx, ccz]) else { continue };
            let Some(sections) = chunk.sections_with_block(host, key) else { continue };
            for sy in sections {
                let y0 = sy * 16;
                if y0 + 16 < min_y || y0 > max_y { continue; }
                for x in (ccx * 16)..(ccx * 16 + 16) {
                    for z in (ccz * 16)..(ccz * 16 + 16) {
                        if (x - center[0].floor() as i32).abs() > hr || (z - center[2].floor() as i32).abs() > hr { continue; }
                        for y in y0.max(min_y)..=(y0 + 15).min(max_y) {
                            if block_name(host, level, [x, y, z]) == block_id {
                                let p = [x as f64 + 0.5, y as f64 + 0.5, z as f64 + 0.5];
                                let d = dist_sqr(center, p);
                                if best.is_none_or(|(bd, _)| d < bd) { best = Some((d, [x, y, z])); }
                            }
                        }
                    }
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

fn find_entities(host: &dyn Host, level: LevelRef, center: [f64; 3], range: f64, vrange: f64) -> Vec<EntityRef> {
    level.entities_in(host, [center[0] - range, center[1] - vrange, center[2] - range],
                      [center[0] + range, center[1] + vrange, center[2] + range]).unwrap_or_default()
}

fn nearest_player_where(host: &dyn Host, level: LevelRef, center: [f64; 3], range: f64, creat: bool) -> Option<(LivingRef, EntityRef, [f64; 3])> {
    let mut best: Option<(f64, LivingRef, EntityRef, [f64; 3])> = None;
    for e in find_entities(host, level, center, range, range) {
        if !is_player(host, e) { continue; }
        let Some(l) = alive_living(host, e) else { continue };
        if !creat && !player_ok(host, l, e) { continue; }
        let Some(p) = e.position(host) else { continue };
        let d = dist_sqr(center, p);
        if d <= range * range && best.is_none_or(|(bd, _, _, _)| d < bd) {
            best = Some((d, l, e, p));
        }
    }
    best.map(|(_, l, e, p)| (l, e, p))
}

fn set_target(host: &mut dyn ServerHost, mob: MobRef, target: Option<LivingRef>) -> bool {
    let cur = mob.target(host).map(|t| t.entity().id());
    let new = target.map(|t| t.entity().id());
    if cur == new { return target.is_some(); }
    mob.set_target(host, target)
}
fn stop(host: &mut dyn ServerHost, mob: MobRef) { let _ = mob.stop(host); }
fn move_to(host: &mut dyn ServerHost, mob: MobRef, at: [f64; 3], speed: f64) { let _ = mob.move_to(host, at, speed); }
fn look(host: &mut dyn ServerHost, mob: MobRef, at: [f64; 3]) { let _ = mob.look_at(host, at); }

fn target_pair(host: &dyn Host, mob: MobRef) -> Option<(LivingRef, EntityRef, [f64; 3])> {
    let t = mob.target(host)?;
    let e = t.entity();
    let _ = alive_living(host, e)?;
    let p = e.position(host)?;
    Some((t, e, p))
}

fn wander(host: &mut dyn ServerHost, mob: MobRef, pos: [f64; 3], radius: f64, speed: f64) {
    let a = rndf() * std::f64::consts::TAU;
    let d = 2.0 + rndf() * radius;
    let dest = [pos[0] + a.cos() * d, pos[1], pos[2] + a.sin() * d];
    move_to(host, mob, dest, speed);
}

// ---------------------------------------------------------------------------
// virtual projectiles (server-tick physics)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum ProjKind { Pollinator, Scavenger, MonarchBlast, MonarchSummon }

struct VProj {
    kind: ProjKind,
    dim: String,
    owner: EntityRef,
    owner_uuid: Option<u128>,
    target_uuid: Option<u128>,
    target_pos: [f64; 3],
    pos: [f64; 3],
    vel: [f64; 3],
    age: i32,
    max_age: i32,
    hit_done: bool,
}

static PROJS: std::sync::OnceLock<std::sync::Mutex<Vec<VProj>>> = std::sync::OnceLock::new();
fn projs() -> &'static std::sync::Mutex<Vec<VProj>> { PROJS.get_or_init(Default::default) }
static TICK_SEEN: std::sync::OnceLock<std::sync::Mutex<Vec<u32>>> = std::sync::OnceLock::new();
fn tick_seen() -> &'static std::sync::Mutex<Vec<u32>> { TICK_SEEN.get_or_init(Default::default) }

fn launch_projectile(host: &mut dyn ServerHost, kind: ProjKind, level: LevelRef, owner: EntityRef,
                     target_uuid: Option<u128>, pos: [f64; 3], vel: [f64; 3], target_pos: [f64; 3], max_age: i32) {
    let dim = level.dimension().id(host).map(|s| s.to_string()).unwrap_or_default();
    let owner_uuid = entity_uuid(host, owner);
    projs().lock().unwrap().push(VProj {
        kind, dim, owner, owner_uuid, target_uuid, target_pos, pos, vel, age: 0, max_age, hit_done: false,
    });
}

fn entity_in_box(host: &dyn Host, level: LevelRef, a: [f64; 3], b: [f64; 3], inflate: f64) -> Vec<EntityRef> {
    let min = [a[0].min(b[0]) - inflate, a[1].min(b[1]) - inflate, a[2].min(b[2]) - inflate];
    let max = [a[0].max(b[0]) + inflate, a[1].max(b[1]) + inflate, a[2].max(b[2]) + inflate];
    level.entities_in(host, min, max).unwrap_or_default()
}
fn seg_point_dist2(a: [f64; 3], b: [f64; 3], p: [f64; 3]) -> f64 {
    let ab = sub(b, a);
    let l2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
    let t = if l2 < 1e-9 { 0.0 } else { (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1] + (p[2] - a[2]) * ab[2]) / l2).clamp(0.0, 1.0) };
    dist_sqr(p, [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t])
}

fn tick_projectiles(host: &mut dyn ServerHost) {
    let mut list = std::mem::take(&mut *projs().lock().unwrap());
    let mut keep = Vec::new();
    for mut p in list.drain(..) {
        let Some(level) = host.level(&p.dim) else { continue };
        p.age += 1;
        if p.age > p.max_age { continue; }
        let prev = p.pos;
        let mut remove = false;
        match p.kind {
            ProjKind::Pollinator => {
                p.vel[1] -= 0.045;
                p.pos = add(p.pos, p.vel);
                // Impact with ground or any non-sifter living entity.
                let hit_block = solid_at(host, level, floor(p.pos));
                let mut hit_entity = false;
                for e in entity_in_box(host, level, prev, p.pos, 0.35) {
                    if Some(e.id()) == Some(p.owner.id()) || e.id() == 0 { continue; }
                    let Some(l) = alive_living(host, e) else { continue };
                    if is_sifter_member(host, e) { continue; }
                    if dist_sqr(p.pos, e.position(host).unwrap_or(p.pos)) <= 1.3 * 1.3 {
                        hit_entity = true;
                        let _ = l;
                        break;
                    }
                }
                if hit_block || hit_entity {
                    // Area cloud: radius 1.75, 60 ticks, Instant Damage-like pulses.
                    let center = p.pos;
                    let owner_uuid = p.owner_uuid;
                    let mut n = 0;
                    for e in find_entities(host, level, center, 1.75, 1.5) {
                        let Some(l) = alive_living(host, e) else { continue };
                        if is_sifter_member(host, e) { continue; }
                        if dist_sqr(center, e.position(host).unwrap_or(center)) <= 1.75 * 1.75 {
                            let _ = l;
                            // Instant damage II ≈ 6 magic damage per pulse
                            let src = owner_uuid.and_then(|u| level.entity_by_uuid(host, EntityUuid(u)));
                            let _ = e.hurt(host, "minecraft:magic", 6.0, None, src);
                            n += 1;
                        }
                    }
                    let _ = n;
                    play(host, level, center, "the_sift:entity.pollinator.drool", 0.9, 1.0);
                    remove = true;
                }
            }
            ProjKind::Scavenger => {
                // Homing: drag + steering to eye of target.
                if let Some(tu) = p.target_uuid {
                    if let Some(te) = level.entity_by_uuid(host, EntityUuid(tu)) {
                        if alive_living(host, te).is_some() {
                            let eye_t = eye(host, te);
                            let want = norm(sub(eye_t, p.pos));
                            let cur = norm(p.vel);
                            let steer = norm([cur[0] * 0.86 + want[0] * 0.14, cur[1] * 0.86 + want[1] * 0.14, cur[2] * 0.86 + want[2] * 0.14]);
                            p.vel = mul(steer, 0.32);
                        }
                    }
                }
                p.pos = add(p.pos, p.vel);
                let hit_block = solid_at(host, level, floor(p.pos));
                let mut hit_victim = None;
                for e in entity_in_box(host, level, prev, p.pos, 0.4) {
                    if e.id() == p.owner.id() { continue; }
                    if alive_living(host, e).is_none() { continue; }
                    if is_sculker(host, e) && short_kind(host, e).as_str() != "monarch" { continue; }
                    if matches!(short_kind(host, e).as_str(), "scavenger" | "stalker" | "dark_sniffer") { continue; }
                    if seg_point_dist2(prev, p.pos, eye(host, e)) <= 0.8 * 0.8 {
                        hit_victim = Some(e); break;
                    }
                }
                if let Some(v) = hit_victim {
                    let src = p.owner_uuid.and_then(|u| level.entity_by_uuid(host, EntityUuid(u)));
                    let _ = v.hurt(host, "minecraft:indirect_magic", 6.0, None, src);
                    remove = true;
                } else if hit_block {
                    remove = true;
                }
            }
            ProjKind::MonarchBlast => {
                p.pos = add(p.pos, p.vel);
                let hit_block = solid_at(host, level, floor(p.pos));
                let hit_target = p.target_uuid.and_then(|u| level.entity_by_uuid(host, EntityUuid(u)))
                    .map(|e| dist_sqr(p.pos, eye(host, e)) <= 1.8 * 1.8).unwrap_or(false);
                if hit_block || hit_target || p.age >= 80 {
                    let center = p.pos;
                    let src = p.owner_uuid.and_then(|u| level.entity_by_uuid(host, EntityUuid(u)));
                    for e in find_entities(host, level, center, 3.0, 2.0) {
                        if alive_living(host, e).is_none() { continue; }
                        if is_sculker(host, e) { continue; }
                        let ep = e.position(host).unwrap_or(center);
                        let d = dist([center[0], center[1], center[2]], ep);
                        if d > 3.0 { continue; }
                        let dmg = (4.0 + 8.0 * (1.0 - d / 3.0)) as f32;
                        let _ = e.hurt(host, "minecraft:indirect_magic", dmg, None, src);
                        if let Some(v) = e.velocity(host) {
                            let kb = norm([ep[0] - center[0], 0.0, ep[2] - center[2]]);
                            let _ = e.set_velocity(host, [v[0] + kb[0] * 0.6, v[1], v[2] + kb[2] * 0.6]);
                        }
                    }
                    play(host, level, center, "the_sift:entity.monarch.impact", 1.2, 0.9);
                    remove = true;
                }
            }
            ProjKind::MonarchSummon => {
                p.vel[1] -= 0.04;
                p.pos = add(p.pos, p.vel);
                let below = [p.pos[0], p.pos[1] - 0.15, p.pos[2]];
                if solid_at(host, level, floor(below)) || p.age >= p.max_age {
                    if !p.hit_done && p.age < p.max_age {
                        // Find standable spot within 3 blocks and summon a stalker/scavenger.
                        let kind = if rnd(2) == 0 { "the_sift:stalker" } else { "the_sift:scavenger" };
                        let mut spot = None;
                        for _ in 0..12 {
                            let ox = (rndf() - 0.5) * 6.0;
                            let oz = (rndf() - 0.5) * 6.0;
                            let bx = [p.pos[0] + ox, p.pos[1], p.pos[2] + oz];
                            let fp = floor(bx);
                            if is_passable(&block_name(host, level, [fp[0], fp[1], fp[2]]))
                                && is_passable(&block_name(host, level, [fp[0], fp[1] + 1, fp[2]]))
                                && solid_at(host, level, [fp[0], fp[1] - 1, fp[2]]) {
                                spot = Some([fp[0] as f64 + 0.5, fp[1] as f64, fp[2] as f64 + 0.5]);
                                break;
                            }
                        }
                        if let Some(sp) = spot {
                            if let Some(mob_e) = spawn_at(host, level, kind, sp, SpawnReason::MobSummoned) {
                                if let Some(m) = host.mob(mob_e) {
                                    let _ = m.set_persistence_required(host);
                                    if let Some(owner_e) = src_owner(host, level, p.owner_uuid) {
                                        let _ = mob_e.add_tag(host, &format!("the_sift.monarch_owner={}", p.owner_uuid.unwrap_or(0)));
                                        if let Some(t) = host.mob(owner_e).and_then(|om| om.target(host)) {
                                            let _ = m.set_target(host, Some(t));
                                        }
                                    }
                                }
                            }
                        }
                    }
                    remove = true;
                }
            }
        }
        if !remove { keep.push(p); }
    }
    projs().lock().unwrap().extend(keep);
}

fn src_owner(host: &dyn Host, level: LevelRef, u: Option<u128>) -> Option<EntityRef> {
    u.and_then(|u| level.entity_by_uuid(host, EntityUuid(u)))
}

pub fn on_server_tick(host: &mut dyn ServerHost) {
    tick_recovery(host);
    tick_projectiles(host);
    // Sculker population crowding (every 100 ticks, offset per entity).
    let Some(level) = host.level("minecraft:overworld") else { return };
    let now = level.game_time(host).unwrap_or(0) as u32;
    let mut seen = tick_seen().lock().unwrap();
    if seen.first() == Some(&now) { return; }
    *seen = vec![now];
    drop(seen);
    if (now % 100) != 0 { return; }
    let mut ents: Vec<EntityRef> = Vec::new();
    let mut coords: Vec<[i32; 2]> = Vec::new();
    for pl in host.players().server_players() {
        let pe = pl.entity();
        if let Some(pp) = pe.position(host) {
                let cx = pp[0].floor() as i32 >> 4;
                let cz = pp[2].floor() as i32 >> 4;
                for dx in -4..=4 { for dz in -4..=4 {
                    if coords.contains(&[cx + dx, cz + dz]) { continue; }
                    coords.push([cx + dx, cz + dz]);
                }}
                for e in find_entities(host, level, pp, 48.0, 32.0) {
                    if !ents.iter().any(|x| x.id() == e.id()) { ents.push(e); }
                }
        }
    }
    let mut count_stalker = 0; let mut count_scav = 0; let mut count_sniff = 0;
    for e in &ents {
        match short_kind(host, *e).as_str() {
            "stalker" => count_stalker += 1,
            "scavenger" => count_scav += 1,
            "dark_sniffer" => count_sniff += 1,
            _ => {}
        }
    }
    for e in ents {
        let k = short_kind(host, e);
        if !matches!(k.as_str(), "stalker" | "scavenger" | "dark_sniffer") { continue; }
        let Some(id) = e.id().checked_add(now) else { continue };
        if id % 100 != 0 { continue; }
        if let Some(m) = host.mob(e) {
            if m.persistence_required(host).unwrap_or(false) { continue; }
        }
        if e.tags(host).unwrap_or_default().iter().any(|t| t.starts_with("the_sift.monarch_owner=")) { continue; }
        let combined_ok = count_stalker + count_scav <= 6;
        let same_ok = match k.as_str() {
            "stalker" => count_stalker <= 4,
            "scavenger" => count_scav <= 3,
            _ => count_sniff <= 2,
        };
        if !same_ok || !combined_ok {
            let _ = e.discard(host);
        }
    }
}

pub fn on_server_stopped() {
    ai_save::reset();
    projs().lock().unwrap().clear();
    rifts().clear();
    returns().clear();
    WARDENS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).clear();
    let mut rec = recovery().lock().unwrap_or_else(|e| e.into_inner());
    rec.pending.clear();
    rec.due_at.clear();
    drop(rec);
    RECOVERY_LOADED.store(false, Ordering::Relaxed);
}

// ---------------------------------------------------------------------------
// entity tick dispatch
// ---------------------------------------------------------------------------

pub fn on_entity_tick(host: &mut dyn ServerHost, entity: EntityRef, kind: &str) {
    let _ = next_seed();
    if kind == "minecraft:warden" {
        if let (Some(level), Some(mob), Some(pos)) = (entity.level(host), host.mob(entity), entity.position(host)) {
            tick_warden(host, level, mob, entity, pos);
        }
        return;
    }
    if !kind.starts_with("the_sift:") { return; }
    if matches!(kind, "the_sift:singer" | "the_sift:echo_golem" | "the_sift:monarch") {
        let ticks = entity.level(host).and_then(|l| l.game_time(host)).unwrap_or(0);
        if (ticks + i64::from(entity.id())).rem_euclid(6) == 0 {
            crate::client::emit_ambient_particles(host, entity, kind);
        }
    }
    let Some(level) = entity.level(host) else { return };
    let Some(mob) = host.mob(entity) else { return };
    let Some(pos) = entity.position(host) else { return };
    let sid = entity.id();
    let reset = ai_save::with_state(sid, |st| {
        if st.goals_reset { true } else { st.goals_reset = true; false }
    });
    if !reset {
        let _ = mob.reset_goals(host);
        setup_template(host, mob, entity, kind);
    }
    let k = kind.strip_prefix("the_sift:").unwrap_or(kind);
    match k {
        "seedling" => tick_seedling(host, level, mob, entity, pos),
        "nester" => tick_nester(host, level, mob, entity, pos),
        "pollinator" => tick_pollinator(host, level, mob, entity, pos),
        "scavenger" => tick_scavenger(host, level, mob, entity, pos),
        "stalker" => tick_stalker(host, level, mob, entity, pos),
        "dark_sniffer" => tick_dark_sniffer(host, level, mob, entity, pos),
        "blub" => tick_blub(host, level, mob, entity, pos),
        "nuzzle" => tick_nuzzle(host, level, mob, entity, pos),
        "slabber" => tick_slabber(host, level, mob, entity, pos),
        "singer" => tick_singer(host, level, mob, entity, pos),
        "echo_golem" => tick_echo_golem(host, level, mob, entity, pos),
        "monarch" => tick_monarch(host, level, mob, entity, pos),
        "monarch_echo" => tick_monarch_echo(host, level, mob, entity, pos),
        "siftite_return" => tick_siftite_return(host, level, mob, entity, pos),
        "mini_rift" => tick_mini_rift(host, level, mob, entity, pos),
        _ => {}
    }
    ai_save::maybe_save(host, entity, Some(mob));
}

fn setup_template(host: &mut dyn ServerHost, mob: MobRef, entity: EntityRef, kind: &str) {
    match kind {
        "the_sift:stalker" => {
            ai_save::with_state(entity.id(), |st| st.mode = -1);
            let l = mob.living();
            let _ = l.set_attribute_base(host, "minecraft:max_health", 35.0);
            let _ = l.set_attribute_base(host, "minecraft:movement_speed", 0.35);
            let _ = l.set_attribute_base(host, "minecraft:attack_damage", 4.0);
            let _ = l.set_attribute_base(host, "minecraft:step_height", 1.0);
            let _ = l.set_health(host, 35.0);
        }
        "the_sift:scavenger" => {
            let l = mob.living();
            let _ = l.set_attribute_base(host, "minecraft:max_health", 35.0);
            let _ = l.set_health(host, 35.0);
            let _ = l.set_attribute_base(host, "minecraft:movement_speed", 0.32);
            let _ = entity.set_no_gravity(host, true);
        }
        "the_sift:monarch" | "the_sift:monarch_echo" => {
            let _ = mob.set_persistence_required(host);
            let _ = entity.set_no_gravity(host, true);
            if kind == "the_sift:monarch_echo" {
                let l = mob.living();
                let _ = l.set_attribute_base(host, "minecraft:max_health", 200.0);
                let _ = l.set_health(host, 200.0);
            }
        }
        "the_sift:singer" | "the_sift:echo_golem" => {
            let _ = mob.set_persistence_required(host);
            if kind == "the_sift:singer" {
                // Natural singers default to permanent ROAMING.
                ai_save::with_state(entity.id(), |st| { if st.mode == 0 { st.mode = 3; } });
            }
        }
        "the_sift:siftite_return" => {
            let _ = entity.set_no_gravity(host, true);
            let _ = entity.set_invulnerable(host, true);
            if let Some(l) = host.living(entity) { let _ = l.set_attribute_base(host, "minecraft:movement_speed", 0.4); }
        }
        "the_sift:mini_rift" => {
            let _ = mob.set_persistence_required(host);
            let _ = mob.set_no_ai(host, true);
            let _ = entity.set_no_gravity(host, true);
            let _ = entity.set_invulnerable(host, true);
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Sifter family: Seedling / Nester / Pollinator
// ---------------------------------------------------------------------------

fn sifter_find_target(host: &dyn Host, level: LevelRef, mob: MobRef, self_e: EntityRef, pos: [f64; 3]) -> Option<(LivingRef, EntityRef, [f64; 3])> {
    let mut best: Option<(f64, LivingRef, EntityRef, [f64; 3])> = None;
    for e in find_entities(host, level, pos, 24.0, 16.0) {
        if e.id() == self_e.id() { continue; }
        let Some(l) = alive_living(host, e) else { continue };
        if is_player(host, e) {
            if !player_ok(host, l, e) { continue; }
            if disguised(host, l) { continue; }
        } else if !is_sifter_enemy(host, e) { continue; }
        let Some(ep) = e.position(host) else { continue };
        if !los(host, self_e, e) { continue; }
        let d = dist_sqr(pos, ep);
        if best.is_none_or(|(bd, _, _, _)| d < bd) { best = Some((d, l, e, ep)); }
    }
    // HurtByTarget: latest attacker overrides.
    if let Some(att) = mob.living().last_attacker(host) {
        if att.id() != self_e.id() && att.id() != 0 {
            if let Some(l) = alive_living(host, att) {
                if !(is_player(host, att) && !player_ok(host, l, att)) {
                    if let Some(ap) = att.position(host) { return Some((l, att, ap)); }
                }
            }
        }
    }
    best.map(|(_, l, e, p)| (l, e, p))
}

fn sifter_target_tick(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) -> Option<(LivingRef, EntityRef, [f64; 3])> {
    let sid = entity.id();
    if let Some((l, e, p)) = target_pair(host, mob) {
        let ok = alive_living(host, e).is_some()
            && dist_sqr(pos, p) <= 48.0 * 48.0
            && (!is_player(host, e) || (player_ok(host, l, e) && !disguised(host, l)))
            && (is_player(host, e) || is_sifter_enemy(host, e));
        if ok { return Some((l, e, p)); }
        set_target(host, mob, None);
    }
    let due = ai_save::with_state(sid, |st| {
        st.target_scans = st.target_scans.wrapping_add(1);
        st.target_scans <= 1 || st.target_scans % 10 == 0
    });
    if !due { return None; }
    if let Some((l, e, p)) = sifter_find_target(host, level, mob, entity, pos) {
        set_target(host, mob, Some(l));
        return Some((l, e, p));
    }
    None
}

fn within_melee(host: &dyn Host, a: EntityRef, b: EntityRef) -> f64 {
    let pa = a.position(host).unwrap_or([0.0; 3]);
    let pb = b.position(host).unwrap_or(pa);
    hdist_sqr(pa, pb).sqrt()
}

fn tick_seedling(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let sid = entity.id();
    let (mode, timer, cd) = ai_save::with_state(sid, |st| (st.mode, st.timer, st.attack_cd));
    let low_t = (cd - 1).max(0);
    ai_save::with_state(sid, |st| st.attack_cd = low_t);
    if mode == 1 {
        let nt = timer + 1;
        if nt == 8 { play(host, level, pos, "the_sift:entity.seedling.bite", 0.8, 1.0); }
        if nt == 13 {
            if let Some((_, te, _)) = target_pair(host, mob) {
                if within_melee(host, entity, te) <= 2.5 && los(host, entity, te) {
                    hurt(host, Some(entity), te, 4.0);
                }
            }
        }
        ai_save::with_state(sid, |st| st.timer = nt);
        if nt >= 14 { ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; }); }
        // Continue approaching while biting when far.
        if let Some((_, _, tp)) = target_pair(host, mob) {
            if dist_sqr(pos, tp) > 6.25 { move_to(host, mob, tp, 1.25); }
        }
        return;
    }
    let Some((_, te, tp)) = sifter_target_tick(host, level, mob, entity, pos) else {
        if rnd(80) == 0 { wander(host, mob, pos, 6.0, 0.65); }
        return;
    };
    let d2 = dist_sqr(pos, tp);
    if d2 > 6.25 {
        move_to(host, mob, tp, 1.25);
        if d2 < 5.0 && rnd(20) == 0 { let _ = mob.jump(host); }
    } else {
        stop(host, mob);
        { let _ep = eye(host, te); look(host, mob, _ep); }
        if cd == 0 && los(host, entity, te) {
            ai_save::with_state(sid, |st| { st.mode = 1; st.timer = 0; st.attack_cd = 30; });
        }
    }
}

fn tick_nester(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let sid = entity.id();
    let (mode, timer, cd, count) = ai_save::with_state(sid, |st| (st.mode, st.timer, st.attack_cd, st.count));
    ai_save::with_state(sid, |st| { st.attack_cd = (st.attack_cd - 1).max(0); st.count = st.count.wrapping_add(1); });
    if mode == 1 {
        // Ram in progress (8 ticks, impulse at age 1, damage at age 2).
        let nt = timer + 1;
        let dir = ai_save::with_state(sid, |st| st.pos2);
        if nt == 1 {
            if let Some(v) = entity.velocity(host) {
                let _ = entity.set_velocity(host, [v[0] + dir[0] * 0.06, v[1], v[2] + dir[2] * 0.06]);
            }
        }
        if nt == 2 {
            if let Some((_, te, tp)) = target_pair(host, mob) {
                if within_melee(host, entity, te) <= 2.6 && los(host, entity, te) {
                    hurt(host, Some(entity), te, 5.0);
                    let _ = tp;
                }
            }
        }
        if nt >= 8 {
            ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; });
        } else {
            ai_save::with_state(sid, |st| st.timer = nt);
        }
        return;
    }
    let Some((_, te, tp)) = sifter_target_tick(host, level, mob, entity, pos) else {
        ai_save::with_state(sid, |st| st.timer = 0);
        if rnd(100) == 0 { wander(host, mob, pos, 6.0, 0.6); }
        return;
    };
    let d2 = dist_sqr(pos, tp);
    let tid = te.id();
    let changed = ai_save::with_state(sid, |st| {
        let old = st.flags;
        st.flags = tid;
        old != tid
    });
    if changed && is_player(host, te) && los(host, entity, te) {
        ai_save::with_state(sid, |st| st.timer = 32);
    }
    let warn = ai_save::with_state(sid, |st| st.timer);
    if warn > 0 {
        // 32-tick warning when a new player target is acquired in sight.
        stop(host, mob);
        { let _ep = eye(host, te); look(host, mob, _ep); }
        let wt = warn - 1;
        ai_save::with_state(sid, |st| st.timer = wt);
        return;
    }
    if d2 > 4.0 {
        move_to(host, mob, tp, 1.18);
    } else {
        stop(host, mob);
        { let _ep = eye(host, te); look(host, mob, _ep); }
        if cd == 0 && los(host, entity, te) {
            let dir = norm([tp[0] - pos[0], 0.0, tp[2] - pos[2]]);
            ai_save::with_state(sid, |st| {
                st.mode = 1; st.timer = 0; st.attack_cd = 30; st.pos2 = dir; st.count = 0;
            });
            let _ = count;
        }
    }
}

fn tick_pollinator(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let sid = entity.id();
    let (mode, timer, cd, los_ticks) = ai_save::with_state(sid, |st| (st.mode, st.timer, st.attack_cd, st.timer2));
    ai_save::with_state(sid, |st| st.attack_cd = (st.attack_cd - 1).max(0));
    // AvoidEnemyGoal (radius 6).
    let mut frightened: Option<[f64; 3]> = None;
    for e in find_entities(host, level, pos, 6.0, 4.0) {
        if e.id() == entity.id() { continue; }
        let Some(l) = alive_living(host, e) else { continue };
        let enemy = if is_player(host, e) {
            (!disguised(host, l) || mob.target(host).is_some_and(|t| t.entity().id() == e.id())) && player_ok(host, l, e)
        } else { is_sifter_enemy(host, e) };
        if enemy {
            if let Some(ep) = e.position(host) {
                frightened = Some(ep);
                break;
            }
        }
    }
    let Some((_, te, tp)) = sifter_target_tick(host, level, mob, entity, pos) else {
        if mode == 1 { ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; }); }
        if let Some(ep) = frightened {
            let away = add(pos, mul(norm(sub(pos, ep)), 7.0));
            move_to(host, mob, away, 1.15);
        } else if rnd(90) == 0 { wander(host, mob, pos, 7.0, 0.9); }
        return;
    };
    if let Some(ep) = frightened {
        if mode == 1 { ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; }); }
        let away = add(pos, mul(norm(sub(pos, ep)), 7.0));
        move_to(host, mob, away, 1.35);
        return;
    }
    let d2 = dist_sqr(pos, tp);
    let d = d2.sqrt();
    if mode == 1 {
        let nt = timer + 1;
        if nt == 6 && los(host, entity, te) {
            let from = eye(host, entity);
            let to = eye(host, te);
            let delta = sub(to, from);
            let vel = mul(norm(delta), 0.55);
            let _ = mob.look_at(host, to);
            let tu = entity_uuid(host, te);
            let lvl = level;
            launch_projectile(host, ProjKind::Pollinator, lvl, entity, tu, from, vel, to, 200);
            play(host, lvl, from, "the_sift:entity.pollinator.spit", 0.9, 1.0);
        }
        ai_save::with_state(sid, |st| st.timer = nt);
        if nt >= 12 || d2 < 36.0 || alive_living(host, te).is_none() {
            ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; });
            stop(host, mob);
        }
        return;
    }
    // RangedAttackGoal state tracking.
    let visible = los(host, entity, te);
    let new_los = if visible { (los_ticks + 1).min(8) } else { 0 };
    ai_save::with_state(sid, |st| st.timer2 = new_los);
    if d2 < 36.0 { stop(host, mob); }
    else if d > 14.0 || new_los < 8 { move_to(host, mob, tp, 1.0); }
    else {
        stop(host, mob);
        { let _ep = eye(host, te); look(host, mob, _ep); }
        if cd == 0 && visible {
            ai_save::with_state(sid, |st| { st.mode = 1; st.timer = 0; st.attack_cd = 50 + rnd(21) as i64; });
            play(host, level, pos, "the_sift:entity.pollinator.inhale", 0.9, 1.0);
        }
    }
}

// ---------------------------------------------------------------------------
// Sculkers: Scavenger / Stalker / DarkSniffer
// ---------------------------------------------------------------------------

fn sculker_find_target(host: &dyn Host, level: LevelRef, mob: MobRef, self_e: EntityRef, pos: [f64; 3], range: f64, require_los: bool) -> Option<(LivingRef, EntityRef, [f64; 3])> {
    let mut best: Option<(f64, LivingRef, EntityRef, [f64; 3])> = None;
    for e in find_entities(host, level, pos, range, 16.0) {
        if e.id() == self_e.id() { continue; }
        let Some(l) = alive_living(host, e) else { continue };
        if is_player(host, e) {
            if !player_ok(host, l, e) { continue; }
        } else if !is_sifter_member(host, e) { continue; }
        if require_los && !los(host, self_e, e) { continue; }
        let Some(ep) = e.position(host) else { continue };
        let d = dist_sqr(pos, ep);
        if best.is_none_or(|(bd, _, _, _)| d < bd) { best = Some((d, l, e, ep)); }
    }
    if let Some(att) = mob.living().last_attacker(host) {
        if att.id() != self_e.id() && att.id() != 0 {
            if let Some(l) = alive_living(host, att) {
                let ok = if is_player(host, att) { player_ok(host, l, att) } else { is_sifter_member(host, att) };
                if ok && !(require_los && !los(host, self_e, att)) {
                    if let Some(ap) = att.position(host) { return Some((l, att, ap)); }
                }
            }
        }
    }
    best.map(|(_, l, e, p)| (l, e, p))
}

fn sculker_target_tick(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3], require_los: bool) -> Option<(LivingRef, EntityRef, [f64; 3])> {
    let sid = entity.id();
    if let Some((l, e, p)) = target_pair(host, mob) {
        let ok = alive_living(host, e).is_some()
            && dist_sqr(pos, p) <= 32.0 * 32.0
            && (if is_player(host, e) { player_ok(host, l, e) } else { is_sifter_member(host, e) });
        if ok { return Some((l, e, p)); }
        set_target(host, mob, None);
    }
    let due = ai_save::with_state(sid, |st| {
        st.target_scans = st.target_scans.wrapping_add(1);
        st.target_scans % 10 == 0 || st.target_scans == 1
    });
    if !due { return None; }
    if let Some((l, e, p)) = sculker_find_target(host, level, mob, entity, pos, 24.0, require_los) {
        set_target(host, mob, Some(l));
        return Some((l, e, p));
    }
    None
}

fn tick_scavenger(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let sid = entity.id();
    let (mode, windup, cd, los_ticks, drift, nav_cd) = ai_save::with_state(sid, |st| {
        (st.mode, st.timer, st.attack_cd, st.timer2, st.value, st.count)
    });
    ai_save::with_state(sid, |st| {
        st.attack_cd = (st.attack_cd - 1).max(0);
        st.count = (st.count - 1).max(0);
    });
    // Hover physics: stay 0.8 blocks above the ground below.
    let fp = floor(pos);
    let mut ground_y = pos[1] - 3.0;
    for dy in 0..6 {
        if solid_at(host, level, [fp[0], fp[1] - dy, fp[2]]) { ground_y = (fp[1] - dy + 1) as f64; break; }
    }
    let desired = ground_y + 0.8;
    let vel = entity.velocity(host).unwrap_or([0.0; 3]);
    let lift = clamp((desired - pos[1]) * 0.08 - vel[1] * 0.35, -0.14, 0.09);
    let mut dx = 0.0; let mut dz = 0.0;
    let mut moving = false;

    if windup > 0 {
        let nw = windup - 1;
        ai_save::with_state(sid, |st| st.timer = nw);
        if nw == 0 {
            if let Some((_, te, _)) = target_pair(host, mob) {
                if los(host, entity, te) {
                    let from = eye(host, entity);
                    let to = eye(host, te);
                    let dir = norm(sub(to, from));
                    let start = add(from, mul(dir, 0.8));
                    let tu = entity_uuid(host, te);
                    launch_projectile(host, ProjKind::Scavenger, level, entity, tu, start, mul(dir, 0.32), to, 200);
                    play(host, level, from, "the_sift:entity.scavenger.launch", 0.8, 0.75 + rndf() as f32 * 0.2);
                }
            }
        }
        stop(host, mob);
    } else if let Some((_, te, tp)) = sculker_target_tick(host, level, mob, entity, pos, false) {
        let d = dist(pos, tp);
        let visible = los(host, entity, te);
        let nl = if visible { (los_ticks + 1).min(8) } else { 0 };
        ai_save::with_state(sid, |st| st.timer2 = nl);
        if d < 6.0 {
            let away = norm([pos[0] - tp[0], 0.0, pos[2] - tp[2]]);
            dx = away[0] * 0.18; dz = away[2] * 0.18; moving = true;
        } else if d > 14.0 || nl < 8 {
            if nav_cd == 0 {
                let dir = norm([tp[0] - pos[0], 0.0, tp[2] - pos[2]]);
                dx = dir[0] * 0.18; dz = dir[2] * 0.18; moving = true;
                ai_save::with_state(sid, |st| st.count = 10);
            }
        }
        if visible && d <= 16.0 && cd == 0 && nl >= 8 {
            ai_save::with_state(sid, |st| { st.timer = 6; st.attack_cd = 55 + rnd(16) as i64; });
        }
        let _ = mode;
    }
    let _ = moving;
    if drift > 0.0 {
        ai_save::with_state(sid, |st| st.value = 0.0);
        let _ = entity.set_velocity(host, [vel[0] * 0.8, lift, vel[2] * 0.8]);
    } else {
        let _ = entity.set_velocity(host, [vel[0] * 0.6 + dx, lift, vel[2] * 0.6 + dz]);
    }
    if let Some((_, te, tp)) = target_pair(host, mob) {
        { let _ep = eye(host, te); look(host, mob, _ep); }
        let _ = tp;
    } else if rnd(100) == 0 {
        let a = rndf() * std::f64::consts::TAU;
        let _ = entity.set_velocity(host, [a.cos() * 0.05, lift, a.sin() * 0.05]);
    }
}

fn tick_stalker(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let sid = entity.id();
    let (mode, timer, timer2, count, flags) = ai_save::with_state(sid, |st| (st.mode, st.timer, st.timer2, st.count, st.flags));
    // flags bit0: dash active; mode: -1 idle, 0.. combo tick, bit1: combo active tracked via mode>=0.
    ai_save::with_state(sid, |st| {
        st.attack_cd = (st.attack_cd - 1).max(0);
        st.timer2 = (st.timer2 - 1).max(0);
    });
    let health = mob.living().health(host).unwrap_or(1.0);
    if flags & 1 != 0 {
        let nt = timer - 1;
        ai_save::with_state(sid, |st| st.timer = nt);
        if nt <= 0 || mob.entity().on_ground(host) == Some(true) {
            ai_save::with_state(sid, |st| { st.flags &= !1; st.timer = 0; });
        }
        if let Some((_, te, _)) = target_pair(host, mob) { { let _ep = eye(host, te); look(host, mob, _ep); } }
        return;
    }
    if mode >= 0 {
        // Claw combo (first hit at tick 4, follow-up at tick 8).
        let nt = timer + 1;
        if let Some((_, te, tp)) = target_pair(host, mob) {
            let d = hdist_sqr(pos, tp).sqrt();
            if d > 1.9 { move_to(host, mob, tp, 1.2); } else { stop(host, mob); { let _ep = eye(host, te); look(host, mob, _ep); } }
            if nt == 4 || nt == 8 {
                let reach = 0.85 + 1.4; // clawReach + target half width
                if d <= reach && los(host, entity, te) {
                    let dmg = if nt == 8 && count == 1 { 6.0 } else { 4.0 };
                    hurt(host, Some(entity), te, dmg);
                    if nt == 4 { ai_save::with_state(sid, |st| st.count = 1); }
                    { let _ep = eye(host, te); play(host, level, _ep, "the_sift:entity.stalker.claw", 1.0, 1.0); }
                }
            }
        } else {
            ai_save::with_state(sid, |st| { st.mode = -1; st.timer = 0; });
            return;
        }
        if nt >= 8 {
            // End combo; if low health retreat away from target.
            let cd = ai_save::with_state(sid, |st| { st.mode = -1; st.timer = 0; st.count = 0; st.attack_cd = 45; st.attack_cd });
            let _ = cd;
            if health <= 12.0 {
                if let Some((_, _, tp)) = target_pair(host, mob) {
                    let away = norm([pos[0] - tp[0], 0.0, pos[2] - tp[2]]);
                    let _ = entity.set_velocity(host, [away[0] * 0.85, 0.32, away[2] * 0.85]);
                    ai_save::with_state(sid, |st| { st.flags |= 1; st.timer = 7; });
                }
            }
        } else {
            ai_save::with_state(sid, |st| st.timer = nt);
        }
        return;
    }
    let Some((_, te, tp)) = sculker_target_tick(host, level, mob, entity, pos, false) else {
        if rnd(90) == 0 { wander(host, mob, pos, 6.0, 0.7); }
        return;
    };
    let d = dist(pos, tp);
    let visible = los(host, entity, te);
    if visible && within_melee(host, entity, te) <= 2.3 {
        stop(host, mob);
        { let _ep = eye(host, te); look(host, mob, _ep); }
        let cd = ai_save::with_state(sid, |st| st.attack_cd);
        if cd == 0 {
            ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; st.attack_cd = 30; st.count = 0; });
        }
        return;
    }
    move_to(host, mob, tp, 1.2);
    { let _ep = eye(host, te); look(host, mob, _ep); }
    let cd = ai_save::with_state(sid, |st| st.timer2);
    if health > 12.0 && cd == 0 && d >= 3.0 && d <= 7.0 && visible {
        let dir = norm([tp[0] - pos[0], 0.0, tp[2] - pos[2]]);
        let _ = entity.set_velocity(host, [dir[0] * 0.85, 0.12, dir[2] * 0.85]);
        ai_save::with_state(sid, |st| { st.flags |= 1; st.timer = 7; st.timer2 = 60; });
    }
}

fn tick_dark_sniffer(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let sid = entity.id();
    // Being petted by a Warden: cancel sonic sniff, drop combat, sit calm
    // and look at the Warden.
    let (pt, pu) = ai_save::with_state(sid, |st| (st.petting_ticks, st.petter));
    if pt > 0 {
        ai_save::with_state(sid, |st| {
            st.petting_ticks = (st.petting_ticks - 1).max(0);
            st.mode = 0; st.timer = 0; st.pos = [0.0; 3]; st.pos2 = [0.0; 3]; st.value = 0.0; st.flags = 0; st.dirty = true;
        });
        set_target(host, mob, None);
        let _ = mob.set_aggressive(host, false);
        let _ = mob.living().set_attribute_base(host, "minecraft:movement_speed", 0.1);
        stop(host, mob);
        let petter = pu.and_then(|u| level.entity_by_uuid(host, EntityUuid(u)))
            .filter(|pe| alive_living(host, *pe).is_some() && pe.position(host).is_some_and(|p| dist_sqr(pos, p) <= 576.0));
        if let Some(pe) = petter {
            if let Some(pp) = pe.position(host) { look(host, mob, [pp[0], pp[1] + 1.0, pp[2]]); }
        } else {
            ai_save::with_state(sid, |st| { st.petter = None; st.petting_ticks = 0; });
        }
        return;
    }
    let (mode, timer, cd, no_contact, origin, dir, age) = ai_save::with_state(sid, |st| {
        (st.mode, st.timer, st.attack_cd, st.hits as i32, st.pos, st.pos2, st.value)
    });
    ai_save::with_state(sid, |st| { st.attack_cd = (st.attack_cd - 1).max(0); st.count = (st.count - 1).max(0); });
    // Sonic sniff windup (mode 1) / wave flight (mode 2).
    if mode == 1 {
        let nt = timer - 1;
        stop(host, mob);
        if let Some((_, te, _)) = target_pair(host, mob) { { let _ep = eye(host, te); look(host, mob, _ep); } }
        if nt <= 0 {
            if let Some((_, te, _)) = target_pair(host, mob) {
                if alive_living(host, te).is_some() && los(host, entity, te) {
                    let start = eye(host, entity);
                    let mut tgt = eye(host, te);
                    let tv = te.velocity(host).unwrap_or([0.0; 3]);
                    let direct = sub(tgt, start);
                    let dd = (direct[0] * direct[0] + direct[1] * direct[1] + direct[2] * direct[2]).sqrt();
                    let lead = (dd / 1.5).min(20.0);
                    tgt = [tgt[0] + tv[0] * lead, tgt[1], tgt[2] + tv[2] * lead];
                    let dirn = norm(sub(tgt, start));
                    let pd = dist(start, tgt);
                    let flight = ((pd + 7.5) / 1.5).ceil().max(1.0) as i32;
                    ai_save::with_state(sid, |st| {
                        st.mode = 2; st.timer = flight; st.pos = start; st.pos2 = dirn; st.value = 0.0; st.flags = 0; st.timer2 = 0; st.hits = 0;
                    });
                    play(host, level, start, "the_sift:entity.dark_sniffer.sniff", 2.5, 0.78);
                    ai_save::with_state(sid, |st| st.count = 100);
                } else {
                    ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; });
                }
            }
        } else {
            ai_save::with_state(sid, |st| st.timer = nt);
        }
        return;
    }
    if mode == 2 {
        let flight = timer;
        let a = age as i32;
        let prev = add(origin, mul(dir, 1.5 * a as f64));
        let na = a + 1;
        let nowp = add(origin, mul(dir, 1.5 * na as f64));
        stop(host, mob);
        // Pull entities along the wave once each (flags bit mask limited to 32 ids).
        let mut pulled_ids = ai_save::with_state(sid, |st| st.flags);
        for e in entity_in_box(host, level, prev, nowp, 0.8) {
            if e.id() == entity.id() || alive_living(host, e).is_none() { continue; }
            let bit = 1u32 << (e.id() % 32);
            if pulled_ids & bit != 0 { continue; }
            let ep = e.position(host).unwrap_or(nowp);
            if seg_point_dist2(prev, nowp, ep) <= 1.2 * 1.2 {
                let pull = mul(sub(pos, ep), 0.3);
                let _ = e.push(host, pull);
                pulled_ids |= bit;
            }
        }
        ai_save::with_state(sid, |st| { st.flags = pulled_ids; st.value = na as f64; });
        if na >= flight {
            ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; st.value = 0.0; st.flags = 0; });
        }
        return;
    }
    // Target refresh every 10 ticks: nearest non-creative player (32) or sniffer/sifter member.
    let refresh = ai_save::with_state(sid, |st| {
        st.target_scans = st.target_scans.wrapping_add(1);
        st.target_scans % 10 == 0
    });
    let mut target = if let Some((l, e, p)) = target_pair(host, mob) {
        let ok = alive_living(host, e).is_some() && dist_sqr(pos, p) <= 32.0 * 32.0
            && (if is_player(host, e) { player_ok(host, l, e) } else { short_kind(host, e) == "sniffer" || is_sifter_member(host, e) });
        if ok { Some((e, p)) } else { set_target(host, mob, None); None }
    } else { None };
    if refresh {
        let mut best: Option<(f64, LivingRef, EntityRef, [f64; 3])> = None;
        for e in find_entities(host, level, pos, 32.0, 32.0) {
            if e.id() == entity.id() { continue; }
            let Some(l) = alive_living(host, e) else { continue };
            let k = short_kind(host, e);
            let valid = if is_player(host, e) { player_ok(host, l, e) }
                else { (kind_id(host, e) == "minecraft:sniffer") || is_sifter_member(host, e) };
            if !valid { continue; }
            let Some(ep) = e.position(host) else { continue };
            let d = dist_sqr(pos, ep);
            if d <= 1024.0 && best.is_none_or(|(bd, _, _, _)| d < bd) { best = Some((d, l, e, ep)); }
        }
        target = best.map(|(_, l, e, p)| { set_target(host, mob, Some(l)); (e, p) });
    }
    let Some((te, tp)) = target else {
        let _ = nether_dummy();
        ai_save::with_state(sid, |st| { st.flags = 0; });
        let _ = mob.living().set_attribute_base(host, "minecraft:movement_speed", 0.1);
        let _ = mob.set_aggressive(host, false);
        stop(host, mob);
        if rnd(120) == 0 { wander(host, mob, pos, 8.0, 0.6); }
        return;
    };
    let _ = mob.living().set_attribute_base(host, "minecraft:movement_speed", 0.3);
    let _ = mob.set_aggressive(host, true);
    let d2 = dist_sqr(pos, tp);
    let nc = if d2 > 9.9225 { (no_contact.min(7) + 1) } else { 0 };
    let scd = ai_save::with_state(sid, |st| st.count);
    if scd <= 0 && nc >= 8 && d2 >= 25.0 && los(host, entity, te) {
        ai_save::with_state(sid, |st| { st.mode = 1; st.timer = 10; st.count = 100; st.attack_cd = 24; });
        stop(host, mob);
        return;
    }
    ai_save::with_state(sid, |st| st.attack_cd = st.attack_cd.max(0));
    let _ = (nc, cd);
    { let _ep = eye(host, te); look(host, mob, _ep); }
    let nav_cd = ai_save::with_state(sid, |st| {
        st.timer2 = (st.timer2 - 1).max(0);
        st.timer2
    });
    if nav_cd == 0 {
        move_to(host, mob, tp, 1.2);
        ai_save::with_state(sid, |st| st.timer2 = 6);
    }
    if mob.entity().on_ground(host) == Some(true) {
        let _ = mob.jump(host);
    }
    let acd = ai_save::with_state(sid, |st| st.attack_cd);
    let _ = acd;
    let acd_now = ai_save::with_state(sid, |st| st.attack_cd);
    if acd_now == 0 && d2 <= 9.9225 {
        hurt(host, Some(entity), te, 4.0);
        ai_save::with_state(sid, |st| { st.attack_cd = 24; st.hits = 0; });
    } else {
        ai_save::with_state(sid, |st| st.hits = nc.min(8) as u32);
    }
}
fn nether_dummy() {}

// ---------------------------------------------------------------------------
// Blub (tameable tower-building frog)
// ---------------------------------------------------------------------------

const BLUB_FOOD: &[&str] = &["the_sift:blubby_berries"];

fn tick_blub(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let sid = entity.id();
    let (tamed, sitting, owner, mode, timer, timer2, scan, eating) = ai_save::with_state(sid, |st| {
        (st.tamed, st.sitting, st.owner, st.mode, st.timer, st.timer2, st.count, st.value)
    });
    // Hurt -> keep tower together? Disperse from stack when hurt.
    if entity.hurt_time(host).unwrap_or(0) > 0 && (entity.on_ground(host) == Some(false)) {
        let _ = entity.stop_riding(host);
    }
    // Owner follow / defend.
    if tamed {
        if sitting {
            if let Some(l) = host.living(entity) { let _ = l.set_in_sitting_pose(host, true); }
            stop(host, mob);
            return;
        }
        if let Some(ou) = owner {
            if let Some(oe) = level.entity_by_uuid(host, EntityUuid(ou)) {
                if let Some(ol) = alive_living(host, oe) {
                    let op = oe.position(host).unwrap_or(pos);
                    // Attack whoever hurt/attacked the owner, or the owner's target.
                    let mut want: Option<(LivingRef, EntityRef, [f64; 3])> = None;
                    if let Some(att) = ol.last_attacker(host) {
                        if att.id() != entity.id() && att.id() != oe.id() {
                            if let (Some(al), Some(ap)) = (alive_living(host, att), att.position(host)) { want = Some((al, att, ap)); }
                        }
                    }
                    if want.is_none() {
                        if let Some(ot) = host.mob(oe).and_then(|om| om.target(host)) {
                            let te = ot.entity();
                            if let (Some(al), Some(ap)) = (alive_living(host, te), te.position(host)) { want = Some((al, te, ap)); }
                        }
                    }
                    if let Some((_, te, tp)) = want {
                        if dist_sqr(pos, tp) > 2.3 * 2.3 { move_to(host, mob, tp, 1.15); } else {
                            stop(host, mob);
                            if ai_save::with_state(sid, |st| st.attack_cd) == 0 {
                                hurt(host, Some(entity), te, 2.0);
                                ai_save::with_state(sid, |st| st.attack_cd = 20);
                            }
                        }
                        return;
                    }
                    let d2 = dist_sqr(pos, op);
                    if d2 > 64.0 {
                        if ai_save::with_state(sid, |st| { st.timer -= 1; st.timer <= 0 }) {
                            let _ = entity.teleport_to(host, [op[0] + 0.6, op[1], op[2]], None);
                        }
                    } else if d2 > 9.0 {
                        move_to(host, mob, op, 1.0);
                    }
                }
            }
        }
    } else {
        // Wild: recently attacked by a player -> anger target for 200 ticks.
        let anger = ai_save::with_state(sid, |st| st.anger_ticks.max(0));
        let att = mob.living().last_attacker(host);
        let mut ag = anger;
        if let Some(a) = att {
            if a.id() != entity.id() && is_player(host, a) && alive_living(host, a).is_some() {
                let prev_u = ai_save::with_state(sid, |st| st.ref_uuid);
                if prev_u != entity_uuid(host, a) {
                    ai_save::with_state(sid, |st| { st.anger_ticks = 200; st.ref_uuid = entity_uuid(host, a); st.timer2 = 0; });
                    ag = 200;
                }
            }
        }
        if ag > 0 {
            ai_save::with_state(sid, |st| st.anger_ticks = ag - 1);
            if let Some(au) = ai_save::with_state(sid, |st| st.ref_uuid) {
                if let Some(ae) = level.entity_by_uuid(host, EntityUuid(au)) {
                    if let (Some(l), Some(ap)) = (alive_living(host, ae), ae.position(host)) {
                        set_target(host, mob, Some(l));
                        if dist_sqr(pos, ap) > 2.2 * 2.2 { move_to(host, mob, ap, 1.15); } else {
                            if ai_save::with_state(sid, |st| st.attack_cd) == 0 {
                                hurt(host, Some(entity), ae, 2.0);
                                ai_save::with_state(sid, |st| st.attack_cd = 20);
                            }
                        }
                        return;
                    }
                }
            }
        }
    }
    // Tower stacking / eating / idle.
    let in_tower = entity.vehicle(host).is_some_and(|v| short_kind(host, v) == "blub");
    let is_carrier = entity.passengers(host).map(|v| !v.is_empty()).unwrap_or(false);
    let active_target = ai_save::with_state(sid, |st| st.ref_uuid).is_some() && !tamed;
    if tamed && mode == 0 { stop(host, mob); }
    // Eating berries: mode 10.
    if mode == 10 {
        let nt = timer + 1;
        stop(host, mob);
        if nt >= 40 {
            let bp = ai_save::with_state(sid, |st| st.pos);
            let bpos = floor(bp);
            if let Some(state) = host.block_state_id("the_sift:blubby_berries_bush[grown=false]") {
                let _ = level.set_block(host, bpos, state, BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS);
            }
            let _ = mob.living().heal(host, 4.0);
            play(host, level, pos, "minecraft:entity.generic.eat", 0.9, 1.0);
            ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; st.timer2 = 400 + rnd(801) as i32; });
        } else {
            ai_save::with_state(sid, |st| st.timer = nt);
            ai_save::with_state(sid, |st| { st.value = nt as f64; });
        }
        return;
    }
    // Berry bush search timer handled in timer2 (defaults to 0 so first scan happens soon).
    if !in_tower && !is_carrier && active_target_not_needed(active_target) {
        let ecd = ai_save::with_state(sid, |st| st.timer2);
        if ecd <= 0 && ai_save::with_state(sid, |st| { st.timer2 -= 1; st.timer2 <= 0 }) {
            ai_save::with_state(sid, |st| st.timer2 = 400 + rnd(801) as i32);
            if let Some(bp) = find_block_near(host, level, pos, "the_sift:blubby_berries_bush", 8, 2) {
                let bs = block_name(host, level, bp);
                if bs.contains("blubby") {
                    let grown = host.block_state_string(
                        level.block_state(host, bp).unwrap_or_else(|| host.block_state_id("minecraft:air").unwrap())
                    ).unwrap_or_default().contains("grown=true") || block_name(host, level, bp) == "the_sift:blubby_berries_bush";
                    if grown {
                        ai_save::with_state(sid, |st| { st.mode = 11; st.pos = [bp[0] as f64 + 0.5, bp[1] as f64, bp[2] as f64 + 0.5]; });
                    }
                }
            } else {
                ai_save::with_state(sid, |st| st.timer2 = 100);
            }
        }
    }
    if mode == 11 {
        let bp = ai_save::with_state(sid, |st| st.pos);
        let d2 = dist_sqr(pos, bp);
        let stem = [bp[0], bp[1] - 0.5, bp[2]];
        if d2 <= 1.5 * 1.5 && ((pos[1] + entity.eye_height(host).unwrap_or(0.6) as f64) - bp[1]).abs() <= 1.75 && los(host, entity, entity) {
            ai_save::with_state(sid, |st| { st.mode = 10; st.timer = 0; });
            stop(host, mob);
        } else if d2 <= 1.5 * 1.5 {
            stop(host, mob);
        } else {
            move_to(host, mob, stem, 1.0);
        }
        return;
    }
    // Stacking jumps (mode 20: leaping onto a tower).
    if mode == 20 {
        let nt = timer;
        let mut top_u = ai_save::with_state(sid, |st| st.ref_uuid);
        if let Some(tu) = top_u {
            if let Some(te) = level.entity_by_uuid(host, EntityUuid(tu)) {
                if alive_living(host, te).is_some() {
                    let tp = te.position(host).unwrap_or(pos);
                    let nt2 = nt + 1;
                    if nt2 == 1 {
                        let rise = (tp[1] - pos[1]).max(0.0);
                        let vy = (0.16 * (rise + 0.55)).sqrt() + 0.04;
                        let dx = (tp[0] - pos[0]) * 0.1; let dz = (tp[2] - pos[2]) * 0.1;
                        let _ = entity.set_velocity(host, [dx, vy, dz]);
                    } else {
                        let v = entity.velocity(host).unwrap_or([0.0; 3]);
                        let want = norm([tp[0] - pos[0], 0.0, tp[2] - pos[2]]);
                        let corr_x = clamp(want[0] * 0.2, -0.12, 0.12);
                        let corr_z = clamp(want[2] * 0.2, -0.12, 0.12);
                        let _ = entity.set_velocity(host, [v[0] + corr_x, v[1], v[2] + corr_z]);
                        let target_y = tp[1] + 0.546875;
                        if entity.velocity(host).unwrap_or([0.0; 3])[1] <= 0.0 && (pos[1] - target_y).abs() <= 0.7 && hdist_sqr(pos, tp) <= 1.6 * 1.6 {
                            if entity.start_riding(host, te, true) {
                                ai_save::with_state(sid, |st| { st.mode = 21; st.timer = 20 * (35 + rnd(35) as i32); st.timer2 = 0; });
                                return;
                            }
                        }
                    }
                    if nt2 > 60 { ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; st.timer2 = 20 * (8 + rnd(13) as i32); }); }
                    else { ai_save::with_state(sid, |st| st.timer = nt2); }
                    return;
                }
            }
            top_u = None;
            let _ = top_u;
            ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; });
        } else {
            ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; });
        }
    }
    // Tower stay (mode 21).
    if mode == 21 {
        let nt = timer - 1;
        stop(host, mob);
        if nt <= 0 {
            let _ = entity.stop_riding(host);
            // Dismount everyone stacked on us too.
            let _ = entity.eject_passengers(host);
            ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; st.timer2 = 20 * (8 + rnd(13) as i32); });
        } else {
            ai_save::with_state(sid, |st| st.timer = nt);
        }
        return;
    }
    if in_tower || is_carrier { stop(host, mob); return; }
    // Try to stack every 8-13s.
    let scd = ai_save::with_state(sid, |st| st.timer2);
    if scd <= 0 && mode == 0 {
        ai_save::with_state(sid, |st| st.timer2 = 20 * (8 + rnd(13) as i32));
        let mut blubs = Vec::new();
        for e in find_entities(host, level, pos, 3.5, 1.5) {
            if e.id() == entity.id() || short_kind(host, e) != "blub" { continue; }
            if alive_living(host, e).is_some() { blubs.push(e); }
        }
        if !blubs.is_empty() && rnd(4) == 0 {
            // Choose a base: a free blub, then jump onto its top passenger.
            let base = blubs[rnd(blubs.len() as u64) as usize];
            let mut top = base;
            for _ in 0..4 {
                if let Some(ps) = top.passengers(host) {
                    if let Some(p) = ps.into_iter().find(|p| short_kind(host, *p) == "blub") { top = p; } else { break; }
                } else { break; }
            }
            let tp = top.position(host).unwrap_or(pos);
            if !is_carrier && dist_sqr(pos, tp) <= 36.0 {
                ai_save::with_state(sid, |st| { st.mode = 20; st.timer = 0; st.ref_uuid = entity_uuid(host, top); });
                let _ = mob.jump(host);
                return;
            }
        }
    } else if ai_save::with_state(sid, |st| { st.timer2 -= 1; st.timer2 <= 0 }) && mode == 0 {
        if !is_carrier { wander(host, mob, pos, 5.0, 0.8); }
    }
}
fn active_target_not_needed(active: bool) -> bool { !active }

// ---------------------------------------------------------------------------
// Nuzzle / Slabber
// ---------------------------------------------------------------------------

const NUZZLE_FOOD: &[&str] = &["the_sift:overgrown_fronds", "the_sift:overgrown_chard", "the_sift:overgrown_stalks", "the_sift:siftslate_stalks", "the_sift:coral_bush", "the_sift:bright_coral_bush"];
const SLABBER_FOOD: &[&str] = &["the_sift:overgrown_fronds", "the_sift:overgrown_chard", "the_sift:overgrown_stalks", "the_sift:siftslate_stalks"];

fn player_holding_any(host: &dyn Host, level: LevelRef, pos: [f64; 3], range: f64, foods: &[&str]) -> Option<(EntityRef, [f64; 3])> {
    let mut best: Option<(f64, EntityRef, [f64; 3])> = None;
    for e in find_entities(host, level, pos, range, 6.0) {
        if !is_player(host, e) { continue; }
        let Some(l) = alive_living(host, e) else { continue };
        if !player_ok(host, l, e) { continue; }
        let holding = l.hand_item(host, Hand::Main).or_else(|| l.hand_item(host, Hand::Off))
            .is_some_and(|s| foods.contains(&s.item().id(host).as_str()));
        if !holding { continue; }
        let Some(ep) = e.position(host) else { continue };
        let d = dist_sqr(pos, ep);
        if d <= range * range && best.is_none_or(|(bd, _, _)| d < bd) { best = Some((d, e, ep)); }
    }
    best.map(|(_, e, p)| (e, p))
}

fn tick_nuzzle(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let sid = entity.id();
    if let Some((pe, pp)) = player_holding_any(host, level, pos, 10.0, NUZZLE_FOOD) {
        if dist_sqr(pos, pp) > 3.0 * 3.0 { move_to(host, mob, pp, 1.1); }
        { let _ep = eye(host, pe); look(host, mob, _ep); }
        return;
    }
    let mode = ai_save::with_state(sid, |st| st.mode);
    if mode == 1 {
        // Grazing pause (40 ticks).
        stop(host, mob);
        let nt = ai_save::with_state(sid, |st| { st.timer += 1; st.timer });
        if nt >= 40 { ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; st.timer2 = 60 + rnd(80) as i32; }); }
        return;
    }
    let cd = ai_save::with_state(sid, |st| { st.timer2 -= 1; st.timer2 });
    if cd <= 0 {
        // Graze: look for grazing blocks near feet then pause.
        let fp = floor(pos);
        let mut grazing = false;
        for dy in -1..=1 { for dx in -2..=2 { for dz in -2..=2 {
            let n = block_name(host, level, [fp[0] + dx, fp[1] + dy, fp[2] + dz]);
            if n.contains("grass") || n.contains("moss") || n.contains("fronds") { grazing = true; break; }
        }}}
        if grazing && rnd(3) == 0 {
            ai_save::with_state(sid, |st| { st.mode = 1; st.timer = 0; });
            stop(host, mob);
        } else {
            wander(host, mob, pos, 6.0, 0.9);
            ai_save::with_state(sid, |st| st.timer2 = 60 + rnd(80) as i32);
        }
    }
    // Panic when hurt.
    if mob.living().health(host).unwrap_or(1.0) < mob.living().max_health(host).unwrap_or(20.0) && entity.hurt_time(host).unwrap_or(0) > 0 {
        let a = rndf() * std::f64::consts::TAU;
        let dest = [pos[0] + a.cos() * 7.0, pos[1], pos[2] + a.sin() * 7.0];
        move_to(host, mob, dest, 1.45);
    }
}

fn tick_slabber(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let sid = entity.id();
    let (mode, timer, scan_cd, elapsed, contact, ref_uuid) = ai_save::with_state(sid, |st| {
        (st.mode, st.timer, st.timer2, st.count, st.flags as i32, st.ref_uuid)
    });
    // Lick goal (mode 1 approaching/licking, mode 2 done cooldown handled below).
    if mode == 1 {
        if let Some(tu) = ref_uuid {
            if let Some(te) = level.entity_by_uuid(host, EntityUuid(tu)) {
                if let Some(tl) = alive_living(host, te) {
                    let tp = te.position(host).unwrap_or(pos);
                    let reach = 1.35 + 0.5 + 0.5;
                    let elapsed_n = elapsed + 1;
                    let mut contact_n = contact;
                    if dist_sqr(pos, tp) <= reach * reach {
                        stop(host, mob);
                        { let _ep = eye(host, te); look(host, mob, _ep); }
                        contact_n += 1;
                        let _ = tl;
                    } else {
                        if elapsed_n % 10 == 0 || elapsed_n == 1 { move_to(host, mob, tp, 1.05); }
                    }
                    let bad = elapsed_n >= 160 || contact_n >= 56
                        || (is_player(host, te) && !player_ok(host, tl, te));
                    let _ = te;
                    if bad {
                        ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; st.timer2 = 240 + rnd(361) as i32; st.count = 0; st.flags = 0; st.ref_uuid = None; });
                    } else {
                        ai_save::with_state(sid, |st| { st.count = elapsed_n; st.flags = contact_n as u32; });
                    }
                    return;
                }
            }
        }
        ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; st.timer2 = 240 + rnd(361) as i32; st.ref_uuid = None; });
    } else if mode == 2 {
        stop(host, mob);
        let nt = timer - 1;
        if nt <= 0 { ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; }); } else { ai_save::with_state(sid, |st| st.timer = nt); }
        return;
    }
    // Temptation by slabber food.
    if let Some((pe, pp)) = player_holding_any(host, level, pos, 10.0, SLABBER_FOOD) {
        if dist_sqr(pos, pp) > 2.0 * 2.0 { move_to(host, mob, pp, 1.1); }
        { let _ep = eye(host, pe); look(host, mob, _ep); }
        return;
    }
    // Panic when hurt.
    if entity.hurt_time(host).unwrap_or(0) > 0 && mob.living().health(host).unwrap_or(1.0) < mob.living().max_health(host).unwrap_or(28.0) {
        let a = rndf() * std::f64::consts::TAU;
        move_to(host, mob, [pos[0] + a.cos() * 7.0, pos[1], pos[2] + a.sin() * 7.0], 1.5);
        return;
    }
    // Lick search.
    let cd = ai_save::with_state(sid, |st| { st.timer2 -= 1; st.timer2 });
    if cd <= 0 {
        ai_save::with_state(sid, |st| st.timer2 = 40 + rnd(61) as i32);
        let mut cands: Vec<EntityRef> = Vec::new();
        for e in find_entities(host, level, pos, 6.0, 1.25) {
            if e.id() == entity.id() || short_kind(host, e) == "slabber" { continue; }
            if alive_living(host, e).is_none() { continue; }
            if short_kind(host, e) == "singer" && false { continue; }
            cands.push(e);
        }
        if !cands.is_empty() {
            let pick = cands[rnd(cands.len() as u64) as usize];
            if los(host, entity, pick) {
                ai_save::with_state(sid, |st| {
                    st.mode = 1; st.count = 0; st.flags = 0; st.ref_uuid = entity_uuid(host, pick);
                });
                return;
            }
        }
        wander(host, mob, pos, 6.0, 0.9);
        let _ = scan_cd;
    }
}

// ---------------------------------------------------------------------------
// Singer (soul event / barter / reward table)
// ---------------------------------------------------------------------------

const SOUL_REWARD: &[(&str, i32, i32, i32)] = &[
    // (item, weight, min, max)
    ("minecraft:iron_block", 24, 1, 2),
    ("minecraft:netherite_upgrade_smithing_template", 14, 1, 1),
    ("minecraft:ancient_debris", 14, 1, 4),
    ("minecraft:gold_block", 14, 1, 2),
    ("minecraft:bookshelf", 12, 4, 12),
    ("minecraft:potato", 10, 4, 14),
    ("minecraft:carrot", 10, 4, 12),
    ("minecraft:water_bucket", 10, 1, 1),
    ("minecraft:wheat_seeds", 8, 2, 4),
    ("minecraft:beetroot_seeds", 8, 4, 8),
    ("minecraft:string", 8, 4, 16),
    ("minecraft:netherite_ingot", 8, 1, 1),
    ("minecraft:end_stone", 6, 2, 6),
    ("minecraft:redstone_block", 6, 3, 12),
    ("minecraft:chorus_flower", 5, 1, 1),
    ("minecraft:echo_shard", 5, 1, 3),
    ("minecraft:pumpkin_seeds", 6, 4, 8),
    ("minecraft:copper_block", 6, 3, 8),
    ("minecraft:lapis_block", 6, 1, 3),
    ("minecraft:music_disc_wellspring", 3, 1, 1),
];

fn singer_reward(host: &dyn Host, level: LevelRef) -> Option<ItemStack> {
    let _ = (host, level);
    let total: i32 = SOUL_REWARD.iter().map(|r| r.1).sum();
    let mut roll = rnd(total as u64) as i32;
    for (item, w, lo, hi) in SOUL_REWARD {
        roll -= w;
        if roll < 0 {
            let count = lo + rnd((hi - lo + 1) as u64) as i32;
            let i = mod_api::__private::item_key(item)?;
            // stack size clamp via count min; use ItemStack::new
            return ItemStack::new(i, count.max(1) as u32);
        }
    }
    let i = mod_api::__private::item_key("minecraft:lapis_block")?;
    ItemStack::new(i, 1 + rnd(3))
}

fn drop_reward(host: &mut dyn ServerHost, level: LevelRef, entity: EntityRef, pos: [f64; 3], dir: [f64; 3]) {
    let Some(stack) = singer_reward(host, level) else { return };
    let at = [pos[0] + dir[0] * 0.6, pos[1] + 1.2, pos[2] + dir[2] * 0.6];
    let _ = level.spawn_item_with_motion(host, at[0], at[1], at[2], stack,
        [dir[0] * 0.3, 0.2, dir[2] * 0.3], 0);
    play(host, level, at, "the_sift:entity.singer.barter", 0.9, 1.0);
    let _ = entity;
}

fn tick_singer(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let sid = entity.id();
    let (mut mode, mut timer, mut golem_u, mut target_u, mut flags) = ai_save::with_state(sid, |st| {
        (st.mode, st.timer, st.ref_uuid, st.pos2, st.flags)
    });
    let _ = &mut target_u;
    // mode: 1 APPROACH, 2 EXCHANGE, 3 ROAMING, 4 DISAPPEAR, 5 BARTER
    if mode == 0 { mode = 3; ai_save::with_state(sid, |st| st.mode = 3); }
    if mode == 4 {
        stop(host, mob);
        let nt = timer + 1;
        if nt >= 20 { let _ = entity.discard(host); return; }
        ai_save::with_state(sid, |st| st.timer = nt);
        return;
    }
    if mode == 5 {
        // Barter: 40 ticks, stop navigation, face player.
        let nt = timer + 1;
        stop(host, mob);
        let pl = ai_save::with_state(sid, |st| st.ref_uuid)
            .and_then(|u| level.entity_by_uuid(host, EntityUuid(u)));
        let Some(pe) = pl else { ai_save::with_state(sid, |st| { st.mode = 3; st.timer = 0; }); stop(host, mob); return; };
        let pp = pe.position(host).unwrap_or(pos);
        if alive_living(host, pe).is_none() || dist_sqr(pos, pp) > 16.0 * 16.0 {
            ai_save::with_state(sid, |st| { st.mode = 3; st.timer = 0; });
            return;
        }
        { let _ep = eye(host, pe); look(host, mob, _ep); }
        if nt >= 40 {
            let dir = norm([pp[0] - pos[0], 0.0, pp[2] - pos[2]]);
            drop_reward(host, level, entity, pos, dir);
            ai_save::with_state(sid, |st| { st.mode = 3; st.timer = 0; st.flags &= !2; });
        } else {
            ai_save::with_state(sid, |st| st.timer = nt);
        }
        return;
    }
    if mode == 2 {
        // EXCHANGE with bound golem.
        stop(host, mob);
        let ge = golem_u.and_then(|u| level.entity_by_uuid(host, EntityUuid(u)));
        let Some(ge) = ge else {
            ai_save::with_state(sid, |st| { st.mode = 3; st.timer = 0; st.ref_uuid = None; });
            return;
        };
        let gp = ge.position(host).unwrap_or(pos);
        let dir = norm([gp[0] - pos[0], 0.0, gp[2] - pos[2]]);
        let _ = entity.set_rotation(host, (dir[2].atan2(dir[0]).to_degrees() as f32) - 90.0, 0.0);
        let mut gt = ai_save::with_state(ge.id(), |g| (g.mode, g.flags));
        if timer < 22 && gt.1 & 4 == 0 {
            // Golem lost its soul: cancel exchange.
            ai_save::with_state(ge.id(), |g| { g.mode = 0; g.flags &= !4; });
            ai_save::with_state(sid, |st| { st.mode = 3; st.timer = 0; st.ref_uuid = None; });
            return;
        }
        if timer == 22 && gt.1 & 4 != 0 {
            ai_save::with_state(ge.id(), |g| { g.flags &= !4; g.mode = 0; });
            ai_save::with_state(sid, |st| { st.flags |= 2; });
            flags |= 2;
            gt.0 = 0;
        }
        if timer == 32 && flags & 2 != 0 {
            // Place the soul block down on the ground between them.
            let state = host.block_state_id("the_sift:soul_block");
            if let Some(stt) = state {
                let bp = [pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32];
                let _ = level.set_block(host, bp, stt, BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS);
            }
            ai_save::with_state(sid, |st| st.flags &= !2);
            flags &= !2;
        }
        if timer >= 48 {
            ai_save::with_state(ge.id(), |g| { if g.mode == 3 { g.mode = 0; } });
            ai_save::with_state(sid, |st| { st.mode = 3; st.timer = 0; st.ref_uuid = None; });
            return;
        }
        ai_save::with_state(sid, |st| st.timer = timer + 1);
        return;
    }
    if mode == 1 {
        // APPROACH bound golem.
        let ge = golem_u.and_then(|u| level.entity_by_uuid(host, EntityUuid(u)));
        let Some(ge) = ge else { ai_save::with_state(sid, |st| { st.mode = 3; st.ref_uuid = None; }); return; };
        if ai_save::with_state(ge.id(), |g| g.flags & 4 == 0) {
            // Golem no longer holds a soul.
            ai_save::with_state(sid, |st| { st.mode = 3; st.ref_uuid = None; });
            return;
        }
        let gp = ge.position(host).unwrap_or(pos);
        let d2 = dist_sqr(pos, gp);
        if d2 > 144.0 { ai_save::with_state(sid, |st| { st.mode = 3; st.ref_uuid = None; }); return; }
        if d2 <= 6.25 {
            stop(host, mob);
            let dir = norm([gp[0] - pos[0], 0.0, gp[2] - pos[2]]);
            let _ = entity.set_rotation(host, (dir[2].atan2(dir[0]).to_degrees() as f32) - 90.0, 0.0);
            ai_save::with_state(ge.id(), |g| { g.mode = 3; });
            ai_save::with_state(sid, |st| { st.mode = 2; st.timer = 0; });
            return;
        }
        let nt = timer + 1;
        ai_save::with_state(sid, |st| st.timer = nt);
        if nt % 15 == 0 { move_to(host, mob, gp, 0.92); }
        { let _ep = eye(host, ge); look(host, mob, _ep); }
        return;
    }
    // ROAMING: natural / event timer.
    if flags & 1 != 0 {
        // Event singer: despawn at 600 ticks.
        let nt = timer + 1;
        ai_save::with_state(sid, |st| st.timer = nt);
        if nt >= 600 { ai_save::with_state(sid, |st| { st.mode = 4; st.timer = 0; }); return; }
    }
    // Loose soul_block items nearby? Pick up and barter with nearest player.
    if ai_save::with_state(sid, |st| st.target_scans.wrapping_add(1) % 10 == 0) {
        let items = level.item_entities(host).unwrap_or_default();
        for (ie, stack) in &items {
            if stack.item().id(host) != "the_sift:soul_block" { continue; }
            let Some(ip) = ie.position(host) else { continue };
            if dist_sqr(pos, ip) > 64.0 || (pos[1] - ip[1]).abs() > 3.0 { continue; }
            // Consume one soul_block.
            if stack.count() > 1 {
                {
                    if let Some(news) = ItemStack::new(stack.item(), stack.count() - 1) {
                        if let Some(ieref) = host.item_entity(*ie) { let _ = ieref.set_stack(host, news); }
                    }
                }
            } else {
                let _ = (*ie).discard(host);
            }
            // Start barter with the nearest player.
            if let Some((pl, _, _)) = nearest_player_where(host, level, pos, 16.0, false) {
                ai_save::with_state(sid, |st| { st.mode = 5; st.timer = 0; st.ref_uuid = entity_uuid(host, pl.entity()); });
            }
            return;
        }
        // Scan for an echo golem carrying a soul within 48x28x48.
        if golem_u.is_none() {
            for e in find_entities(host, level, pos, 48.0, 28.0) {
                if short_kind(host, e) != "echo_golem" { continue; }
                if ai_save::with_state(e.id(), |g| g.flags & 4 != 0 && g.mode != 3) {
                    let gu = entity_uuid(host, e);
                    ai_save::with_state(sid, |st| { st.mode = 1; st.timer = 0; st.ref_uuid = gu; });
                    return;
                }
            }
        }
    }
    // Random stroll while roaming.
    let walk_cd = ai_save::with_state(sid, |st| { st.target_scans = st.target_scans.wrapping_add(1); st.target_scans });
    if walk_cd % 40 == 0 {
        let a = rndf() * std::f64::consts::TAU;
        let d = 3.0 + rndf() * 5.0;
        move_to(host, mob, [pos[0] + a.cos() * d, pos[1], pos[2] + a.sin() * d], 0.7);
    }
    let _ = (&mut timer, &mut golem_u, &mut mode);
}

// ---------------------------------------------------------------------------
// Echo Golem (soul search / pickup / deliver)
// ---------------------------------------------------------------------------

fn golem_request_singer(host: &mut dyn ServerHost, level: LevelRef, entity: EntityRef, pos: [f64; 3]) -> Option<u128> {
    // Nearest singer already in soul-event ROAMING that can reach us.
    for e in find_entities(host, level, pos, 52.0, 32.0) {
        if short_kind(host, e) != "singer" { continue; }
        let st = ai_save::with_state(e.id(), |s| (s.mode, s.ref_uuid));
        if st.0 == 3 && st.1.is_none() {
            let gu = entity_uuid(host, entity);
            ai_save::with_state(e.id(), |s| { s.mode = 1; s.timer = 0; s.ref_uuid = gu; });
            return entity_uuid(host, e);
        }
    }
    // Otherwise spawn a Singer nearby in clear space (golden-angle search, radius 6..12).
    let gu = entity_uuid(host, entity);
    for i in 0..24 {
        let ang = i as f64 * 2.399963;
        let r = 6.0 + (i as f64 % 4.0) * 1.5 + rndf();
        let cand = [pos[0] + ang.cos() * r, pos[1], pos[2] + ang.sin() * r];
        let mut y = cand[1].floor() as i32;
        let mut spot = None;
        for _ in 0..6 {
            let below = block_name(host, level, [cand[0].floor() as i32, y - 1, cand[2].floor() as i32]);
            let at = block_name(host, level, [cand[0].floor() as i32, y, cand[2].floor() as i32]);
            let up = block_name(host, level, [cand[0].floor() as i32, y + 1, cand[2].floor() as i32]);
            if !is_passable(&below) && is_passable(&at) && is_passable(&up) { spot = Some([cand[0], y as f64, cand[2]]); break; }
            y -= 1;
        }
        if let Some(sp) = spot {
            if let Some(se) = spawn_at(host, level, "the_sift:singer", sp, SpawnReason::Event) {
                if let Some(sm) = host.mob(se) {
                    let _ = sm.set_persistence_required(host);
                }
                ai_save::with_state(se.id(), |s| { s.mode = 1; s.timer = 0; s.ref_uuid = gu; s.flags = 1; });
                play(host, level, sp, "the_sift:entity.singer.appear", 1.0, 1.0);
                return entity_uuid(host, se);
            }
        }
    }
    None
}

fn tick_echo_golem(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let sid = entity.id();
    let (mode, flags, singer_u, timer, scan_cd, target_pos, wp_phase) = ai_save::with_state(sid, |st| {
        (st.mode, st.flags, st.ref_uuid, st.timer, st.target_scans, st.pos, st.value)
    });
    // mode: 0 SEARCH, 1 PICKUP, 2 CARRY, 3 BOW; flags bit2 (4) = has soul block.
    if flags & 4 != 0 && mode == 0 {
        ai_save::with_state(sid, |st| st.mode = 2);
    }
    let mode = ai_save::with_state(sid, |st| st.mode);
    if mode == 3 {
        stop(host, mob);
        if let Some(su) = ai_save::with_state(sid, |st| st.ref_uuid) {
            if let Some(se) = level.entity_by_uuid(host, EntityUuid(su)) {
                if alive_living(host, se).is_some() {
                    { let _ep = eye(host, se); look(host, mob, _ep); }
                } else {
                    ai_save::with_state(sid, |st| { st.ref_uuid = None; st.mode = if st.flags & 4 != 0 { 2 } else { 0 }; });
                }
            }
        }
        return;
    }
    if mode == 2 {
        // CARRY: deliver to Singer.
        let su = ai_save::with_state(sid, |st| st.ref_uuid);
        let singer = su.and_then(|u| level.entity_by_uuid(host, EntityUuid(u)));
        if let Some(se) = singer {
            if alive_living(host, se).is_some() {
                let sp = se.position(host).unwrap_or(pos);
                if dist_sqr(pos, sp) > 16.0 * 16.0 {
                    // Too far: keep walking toward it.
                    if timer % 15 == 0 { move_to(host, mob, sp, 1.0); }
                } else if timer % 15 == 0 {
                    move_to(host, mob, sp, 1.0);
                }
                ai_save::with_state(sid, |st| st.timer = timer + 1);
                return;
            }
        }
        // No singer: request one every 20 ticks.
        if timer % 20 == 0 {
            if let Some(u) = golem_request_singer(host, level, entity, pos) {
                ai_save::with_state(sid, |st| { st.ref_uuid = Some(u); st.timer = 0; });
            }
        }
        ai_save::with_state(sid, |st| st.timer = timer + 1);
        stop(host, mob);
        return;
    }
    // SEARCH mode: scan every 12 ticks for a soul_block in 36x26.
    if mode == 1 {
        // PICKUP: walk to block, collect when close.
        let tp = target_pos;
        let bp = floor(tp);
        if block_name(host, level, bp) != "the_sift:soul_block" {
            ai_save::with_state(sid, |st| { st.mode = 0; st.timer = 0; st.target_scans = 0; });
            return;
        }
        if dist_sqr(pos, [tp[0], tp[1], tp[2]]) <= 4.0 {
            let air = host.block_state_id("minecraft:air");
            if let Some(a) = air { let _ = level.set_block(host, bp, a, BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS); }
            ai_save::with_state(sid, |st| { st.mode = 2; st.timer = 0; st.flags |= 4; st.ref_uuid = None; });
            play(host, level, tp, "the_sift:entity.echo_golem.pickup", 0.9, 1.0);
            return;
        }
        if timer % 15 == 0 { move_to(host, mob, [tp[0], tp[1], tp[2]], 1.0); }
        ai_save::with_state(sid, |st| st.timer = timer + 1);
        return;
    }
    let sc = ai_save::with_state(sid, |st| {
        st.target_scans = st.target_scans.wrapping_add(1);
        st.target_scans
    });
    if sc % 12 != 0 { return; }
    if let Some(bp) = find_block_near(host, level, pos, "the_sift:soul_block", 36, 26) {
        ai_save::with_state(sid, |st| {
            st.mode = 1; st.timer = 0;
            st.pos = [bp[0] as f64 + 0.5, bp[1] as f64 + 0.5, bp[2] as f64 + 0.5];
        });
        let _ = wp_phase;
    } else if sc % 60 == 0 {
        wander(host, mob, pos, 10.0, 0.8);
    }
    let _ = scan_cd;
}

// ---------------------------------------------------------------------------
// Monarch boss + echo
// ---------------------------------------------------------------------------

fn monarch_boss_phase(host: &dyn Host, mob: MobRef) -> i32 {
    let hp = mob.living().health(host).unwrap_or(1.0);
    let max = mob.living().max_health(host).unwrap_or(300.0).max(1.0);
    let r = hp / max;
    if r <= 0.1 { 4 } else if r <= 0.25 { 3 } else if r <= 0.5 { 2 } else if r <= 0.75 { 1 } else { 0 }
}

fn monarch_valid_target(host: &dyn Host, e: EntityRef) -> Option<LivingRef> {
    let l = alive_living(host, e)?;
    if is_player(host, e) { if !player_ok(host, l, e) { return None; } }
    if is_sculker(host, e) && short_kind(host, e) != "monarch_echo" { return None; }
    Some(l)
}

fn monarch_impact(host: &mut dyn ServerHost, level: LevelRef, entity: EntityRef, pos: [f64; 3], echo: bool, strength: f64) {
    play(host, level, pos, "the_sift:entity.monarch.impact", 1.4, 0.85);
    for e in find_entities(host, level, pos, 6.0, 2.5) {
        if e.id() == entity.id() { continue; }
        if alive_living(host, e).is_none() { continue; }
        if is_sculker(host, e) { continue; }
        let ep = e.position(host).unwrap_or(pos);
        let dx = ep[0] - pos[0]; let dz = ep[2] - pos[2];
        let d = (dx * dx + 0.0 + dz * dz).sqrt();
        if d > 6.0 { continue; }
        let dmg = (if echo { 4.0 } else { 6.0 } + 4.0 * strength) as f32;
        hurt(host, Some(entity), e, dmg);
        let inv = if d > 0.01 { 1.0 / d } else { 0.0 };
        if let Some(v) = e.velocity(host) {
            let kb = 0.6 + 3.6 * strength;
            let vy = (0.3 + 0.65 * strength).max(v[1]);
            let _ = e.set_velocity(host, [dx * inv * kb, vy, dz * inv * kb]);
        }
    }
}

fn monarch_summon_projectile(host: &mut dyn ServerHost, level: LevelRef, entity: EntityRef, pos: [f64; 3], target_pos: [f64; 3]) {
    let ang = rndf() * std::f64::consts::TAU;
    let rad = 3.0 + rndf() * 4.0;
    let dest = [target_pos[0] + ang.cos() * rad, target_pos[1], target_pos[2] + ang.sin() * rad];
    let from = [pos[0], pos[1] + 4.5, pos[2]];
    let delta = sub(dest, from);
    let d = dist(from, dest).max(1.0);
    let vel = [delta[0] / d * 0.7, delta[1] / d * 0.7 + 0.15, delta[2] / d * 0.7];
    launch_projectile(host, ProjKind::MonarchSummon, level, entity, None, from, vel, dest, 300);
}

fn monarch_fire_blast(host: &mut dyn ServerHost, level: LevelRef, entity: EntityRef, pos: [f64; 3], target_eye: [f64; 3]) {
    let from = [pos[0], pos[1] + 4.5, pos[2]];
    let dir = norm(sub(target_eye, from));
    launch_projectile(host, ProjKind::MonarchBlast, level, entity, None, from, mul(dir, 0.9), target_eye, 80);
    play(host, level, from, "the_sift:entity.monarch.shoot", 1.2, 1.0);
}

fn spawn_monarch_echo(host: &mut dyn ServerHost, level: LevelRef, entity: EntityRef, pos: [f64; 3], target: Option<LivingRef>) -> Option<u128> {
    let mut spot = None;
    for i in 0..12 {
        let ang = i as f64 * 0.7 + rndf();
        let r = 3.2;
        let p = [pos[0] + ang.cos() * r, pos[1], pos[2] + ang.sin() * r];
        let fp = floor(p);
        if is_passable(&block_name(host, level, [fp[0], fp[1], fp[2]])) {
            spot = Some(p); break;
        }
    }
    let sp = spot.unwrap_or(pos);
    let ee = spawn_at(host, level, "the_sift:monarch_echo", sp, SpawnReason::MobSummoned)?;
    if let Some(em) = host.mob(ee) {
        let _ = em.set_persistence_required(host);
        if let Some(t) = target { let _ = em.set_target(host, Some(t)); }
    }
    ai_save::with_state(ee.id(), |s| {
        s.mode = 0; s.timer = 0; s.ref_uuid = entity_uuid(host, entity);
        s.pos = pos; s.pos2 = sp;
    });
    Some(entity_uuid(host, ee)?.max(1))
}

fn tick_monarch(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let sid = entity.id();
    let (mut action, mut ticks, mut cd, mut phase_seen, mut flags, mut dive_pos, mut dash_dir, mut echo_u, mut summon_left) =
        ai_save::with_state(sid, |st| (st.mode, st.timer, st.count, st.timer2, st.flags, st.pos, st.pos2, st.ref_uuid, 0));
    // flags bit0 splitOnce, bit1 echoDefeated, bit2 summonCount>0
    // Refresh target every 20 ticks.
    let scan = ai_save::with_state(sid, |st| { st.npc_scans = st.npc_scans.wrapping_add(1); st.npc_scans });
    if scan % 20 == 0 {
        let mut target = target_pair(host, mob).and_then(|(_, e, _)| monarch_valid_target(host, e).map(|l| (l, e)));
        if target.is_none() {
            // HurtByTarget
            if let Some(a) = mob.living().last_attacker(host) {
                if a.id() != entity.id() {
                    if let Some(l) = monarch_valid_target(host, a) { target = Some((l, a)); }
                }
            }
        }
        if let Some((l, _)) = target { set_target(host, mob, Some(l)); }
        else {
            let mut best: Option<(f64, LivingRef, EntityRef, [f64; 3])> = None;
            for e in find_entities(host, level, pos, 64.0, 32.0) {
                if e.id() == entity.id() { continue; }
                let Some(l) = monarch_valid_target(host, e) else { continue };
                if !is_player(host, e) { continue; }
                let Some(ep) = e.position(host) else { continue };
                let d = dist_sqr(pos, ep);
                if best.is_none_or(|(bd, _, _, _)| d < bd) { best = Some((d, l, e, ep)); }
            }
            if let Some((_, l, _, _)) = best { set_target(host, mob, Some(l)); }
            else { set_target(host, mob, None); }
        }
    }
    let Some((tl, te, tp)) = target_pair(host, mob).filter(|(l, e, _)| monarch_valid_target(host, *e).is_some() && alive_living(host, *e).is_some()) else {
        // Idle drift near home/high altitude
        let _ = entity.set_velocity(host, [0.0, 0.02, 0.0]);
        return;
    };
    let _ = te;
    let t_eye = eye(host, te);
    let phase = monarch_boss_phase(host, mob);
    if phase > phase_seen {
        phase_seen = phase;
        ai_save::with_state(sid, |st| st.timer2 = phase);
        match phase {
            1 => if flags & 1 == 0 { action = 5; ticks = 0; },
            2 => { action = 8; ticks = 0; }
            3 => { action = 10; ticks = 0; }
            _ => {
                if entity.on_ground(host).unwrap_or(false) { action = 4; } else { action = 2; }
                ticks = 0;
            }
        }
    }
    // Claw sequence (action 20): first hit tick 5, follow-up tick 9, ends 15.
    if action == 20 {
        ticks += 1;
        let d = dist(pos, tp);
        if d > 2.9 { move_to(host, mob, tp, 1.2); } else { stop(host, mob); look(host, mob, t_eye); }
        if ticks == 5 || ticks == 9 {
            if d <= 3.4 + 0.6 {
                hurt(host, Some(entity), te, if phase == 4 { 9.0 } else { 7.0 });
                play(host, level, t_eye, "the_sift:entity.monarch.claw", 1.2, 1.0);
            }
        }
        if ticks >= 15 {
            ai_save::with_state(sid, |st| { st.mode = 4; st.timer = 0; });
        } else {
            ai_save::with_state(sid, |st| st.timer = ticks);
        }
        return;
    }
    let mut next_action = action;
    let mut next_ticks = ticks + 1;
    let grounded = entity.on_ground(host).unwrap_or(false);
    let strength = ((4 - phase).max(0) as f64) / 4.0;
    match action {
        0 | 5 | 8 => {
            // Rise toward target.y + 8..10.
            let want_y = tp[1] + if action == 5 { 10.0 } else { 8.0 };
            let v = entity.velocity(host).unwrap_or([0.0; 3]);
            let vy = clamp((want_y - pos[1]) * 0.24, 0.0, 0.6);
            let dir = norm([tp[0] - pos[0], 0.0, tp[2] - pos[2]]);
            let _ = entity.set_velocity(host, [v[0] * 0.6 + dir[0] * 0.12, vy, v[2] * 0.6 + dir[2] * 0.12]);
            if (want_y - pos[1]).abs() <= 1.2 || next_ticks >= 70 {
                next_ticks = 0;
                next_action = match action { 5 => 12, 8 => 9, _ => 1 };
            }
        }
        1 => {
            // Hover above target, fire summon volleys (up to 3), then dive.
            let hover = [tp[0], tp[1] + 6.0, tp[2]];
            let delta = sub(hover, pos);
            let _ = entity.set_velocity(host, [delta[0] * 0.05, delta[1] * 0.05, delta[2] * 0.05]);
            let shots = ai_save::with_state(sid, |st| st.hits);
            if next_ticks % 18 == 0 && shots < 3 {
                monarch_summon_projectile(host, level, entity, pos, tp);
                ai_save::with_state(sid, |st| { st.hits += 1; st.flags |= 4; });
            }
            if next_ticks >= 15 + (shots as i32) * 18 {
                next_action = 2; next_ticks = 0;
                ai_save::with_state(sid, |st| st.hits = 0);
            }
        }
        2 => {
            // Charge 6 ticks then commit dive.
            stop(host, mob);
            look(host, mob, t_eye);
            if next_ticks >= 6 {
                let target_point = [tp[0], tp[1] + 1.5, tp[2]];
                let dir = norm(sub(target_point, pos));
                ai_save::with_state(sid, |st| { st.pos = target_point; st.pos2 = mul(dir, 1.9); });
                dive_pos = target_point; dash_dir = mul(dir, 1.9);
                next_action = 3; next_ticks = 0;
            }
        }
        3 => {
            let _ = entity.set_velocity(host, dash_dir);
            let hit = dist_sqr(pos, dive_pos) < 2.4 || next_ticks >= 35 || solid_at(host, level, floor(add(pos, mul(dash_dir, 0.6))));
            if hit {
                monarch_impact(host, level, entity, pos, false, strength);
                next_action = 4; next_ticks = 0;
            }
        }
        4 => {
            // Ground melee with dash and claw.
            let mut acd = ai_save::with_state(sid, |st| st.attack_cd);
            if acd > 0 { acd -= 1; ai_save::with_state(sid, |st| st.attack_cd = acd); }
            let d = dist(pos, tp);
            if d > 2.6 { move_to(host, mob, tp, 1.15); } else { stop(host, mob); look(host, mob, t_eye); }
            let dash_cd = ai_save::with_state(sid, |st| st.timer2);
            let dash_left = ai_save::with_state(sid, |st| st.value);
            if dash_left > 0.0 {
                let nd = dash_left - 1.0;
                let _ = entity.set_velocity(host, [dash_dir[0] * 0.9, 0.0, dash_dir[2] * 0.9]);
                ai_save::with_state(sid, |st| st.value = nd);
            } else if acd == 0 && d <= 3.0 && los(host, entity, te) {
                next_action = 20; next_ticks = 0;
                ai_save::with_state(sid, |st| st.attack_cd = if phase == 4 { 24 } else { 28 });
            } else if phase == 2 && next_ticks >= 170 {
                next_action = 8; next_ticks = 0;
            }
            let _ = dash_cd;
        }
        6 => {
            // Echo phase: wait for the echo to defeat, summon adds every 25 ticks.
            let alive = echo_u.and_then(|u| level.entity_by_uuid(host, EntityUuid(u)))
                .is_some_and(|e| alive_living(host, e).is_some());
            if !alive {
                flags |= 2;
                ai_save::with_state(sid, |st| st.flags |= 2);
                next_action = 7; next_ticks = 0;
            } else if next_ticks % 25 == 0 && summon_left < 2 {
                monarch_summon_projectile(host, level, entity, pos, tp);
                summon_left += 1;
                let _ = &mut summon_left;
            }
            let hover = [tp[0], tp[1] + 7.0, tp[2]];
            let delta = sub(hover, pos);
            let _ = entity.set_velocity(host, [delta[0] * 0.04, delta[1] * 0.04, delta[2] * 0.04]);
        }
        7 => {
            let hover = [tp[0], tp[1] + 6.0, tp[2]];
            let delta = sub(hover, pos);
            let _ = entity.set_velocity(host, [delta[0] * 0.05, delta[1] * 0.05, delta[2] * 0.05]);
            if next_ticks >= 60 { next_action = 2; next_ticks = 0; }
        }
        9 => {
            // Hover, 5-shot volley (third is summon), then dive.
            let hover = [tp[0], tp[1] + 6.5, tp[2]];
            let delta = sub(hover, pos);
            let _ = entity.set_velocity(host, [delta[0] * 0.05, delta[1] * 0.05, delta[2] * 0.05]);
            let mut vcd = ai_save::with_state(sid, |st| st.value);
            let mut volley = ai_save::with_state(sid, |st| st.hits);
            if vcd <= 0.0 && volley < 5 {
                if volley == 2 {
                    monarch_summon_projectile(host, level, entity, pos, tp);
                } else {
                    monarch_fire_blast(host, level, entity, pos, t_eye);
                }
                volley += 1;
                vcd = 24.0;
                ai_save::with_state(sid, |st| { st.hits = volley; st.value = vcd; });
            } else {
                ai_save::with_state(sid, |st| st.value = (vcd - 1.0).max(0.0));
                vcd -= 1.0;
            }
            if volley >= 5 && vcd <= 8.0 {
                next_action = 2; next_ticks = 0;
                ai_save::with_state(sid, |st| { st.hits = 0; st.value = 0.0; });
            }
        }
        10 => {
            // Ranged flight stage: circle and fire blasts; retreat after a while.
            let ang = (next_ticks as f64) * 0.08;
            let r = 9.0;
            let orb = [tp[0] + ang.cos() * r, tp[1] + 6.0, tp[2] + ang.sin() * r];
            let delta = sub(orb, pos);
            let _ = entity.set_velocity(host, [delta[0] * 0.08, delta[1] * 0.08, delta[2] * 0.08]);
            if next_ticks % 40 == 0 {
                monarch_fire_blast(host, level, entity, pos, t_eye);
            }
            if next_ticks >= 140 {
                next_action = 11; next_ticks = 0;
                let away = norm([pos[0] - tp[0], 0.4, pos[2] - tp[2]]);
                ai_save::with_state(sid, |st| st.pos2 = mul(away, 0.5));
                dash_dir = mul(away, 0.5);
            }
        }
        11 => {
            let _ = entity.set_velocity(host, dash_dir);
            if next_ticks >= 60 || dist_sqr(pos, tp) > 20.0 * 20.0 {
                next_action = 10; next_ticks = 0;
            }
        }
        12 => {
            // Split: spawn echo after 14 ticks, separate 28, then echo phase.
            stop(host, mob);
            if next_ticks == 14 && flags & 1 == 0 {
                flags |= 1;
                let e = spawn_monarch_echo(host, level, entity, pos, Some(tl));
                echo_u = e;
                ai_save::with_state(sid, |st| { st.flags |= 1; st.ref_uuid = e; });
                spell_separate(host, entity, pos, tp, 28.0);
            }
            if next_ticks >= 42 {
                next_action = 6; next_ticks = 0;
            }
        }
        13 => {
            if next_ticks >= 28 { next_action = 2; next_ticks = 0; }
        }
        14 => {
            // Terrain escape: rise then move outward.
            if next_ticks < 30 {
                let _ = entity.set_velocity(host, [0.0, 0.6, 0.0]);
            } else {
                let _ = entity.set_velocity(host, [dash_dir[0], 0.25, dash_dir[2]]);
            }
            if next_ticks >= 120 { next_action = 4; next_ticks = 0; }
        }
        _ => { next_action = 4; next_ticks = 0; }
    }
    // Watchdog: stuck on the ground in phase 2 while not sheltered.
    let _ = (summon_left, grounded);
    ai_save::with_state(sid, |st| {
        st.mode = next_action;
        st.timer = next_ticks;
        st.timer2 = phase_seen;
        st.flags = flags;
        st.ref_uuid = echo_u;
    });
}

fn spell_separate(host: &mut dyn ServerHost, entity: EntityRef, pos: [f64; 3], tp: [f64; 3], max: f64) {
    let away = norm([pos[0] - tp[0], 0.6, pos[2] - tp[2]]);
    let _ = entity.set_velocity(host, mul(away, 0.5));
    let _ = max;
}

fn tick_monarch_echo(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let sid = entity.id();
    let (mode, timer, mut cd, base_ticks) = ai_save::with_state(sid, |st| (st.mode, st.timer, st.attack_cd, st.count));
    let owner = ai_save::with_state(sid, |st| st.ref_uuid);
    // Share the owner's target when present.
    if let Some(oe) = owner.and_then(|u| level.entity_by_uuid(host, EntityUuid(u))) {
        if let Some(ot) = host.mob(oe).and_then(|m| m.target(host)) {
            if alive_living(host, ot.entity()).is_some() { let _ = mob.set_target(host, Some(ot)); }
        }
    }
    let Some((_, te, tp)) = target_pair(host, mob) else {
        let _ = entity.set_velocity(host, [0.0, 0.03, 0.0]);
        return;
    };
    let t_eye = eye(host, te);
    let strength = 0.0;
    let mut action = mode;
    let mut ticks = timer + 1;
    if cd > 0 { cd -= 1; ai_save::with_state(sid, |st| st.attack_cd = cd); }
    if action == 20 {
        let d = dist(pos, tp);
        if d > 2.6 { move_to(host, mob, tp, 1.15); } else { stop(host, mob); }
        look(host, mob, t_eye);
        if ticks == 5 || ticks == 9 {
            if d <= 3.6 { hurt(host, Some(entity), te, 6.0); }
        }
        if ticks >= 15 { action = 4; ticks = 0; }
    } else {
        match action {
            0 | 1 => {
                let hover = [tp[0], tp[1] + 4.5, tp[2]];
                let delta = sub(hover, pos);
                let _ = entity.set_velocity(host, [delta[0] * 0.08, delta[1] * 0.08, delta[2] * 0.08]);
                if ticks >= 40 { action = 2; ticks = 0; }
            }
            2 => {
                stop(host, mob);
                if ticks >= 6 {
                    let dir = norm(sub(t_eye, pos));
                    ai_save::with_state(sid, |st| st.pos2 = mul(dir, 1.5));
                    action = 3; ticks = 0;
                }
            }
            3 => {
                let dir = ai_save::with_state(sid, |st| st.pos2);
                let _ = entity.set_velocity(host, dir);
                if dist_sqr(pos, tp) <= 2.6 || ticks >= 30 || solid_at(host, level, floor(add(pos, mul(dir, 0.5)))) {
                    monarch_impact(host, level, entity, pos, true, strength);
                    action = 4; ticks = 0;
                }
            }
            _ => {
                let d = dist(pos, tp);
                if d > 2.6 { move_to(host, mob, tp, 1.15); } else { stop(host, mob); look(host, mob, t_eye); }
                if cd == 0 && d <= 3.0 && los(host, entity, te) {
                    action = 20; ticks = 0;
                    ai_save::with_state(sid, |st| st.attack_cd = 30);
                } else if ticks > 80 {
                    action = 0; ticks = 0;
                }
            }
        }
    }
    let _ = base_ticks;
    ai_save::with_state(sid, |st| { st.mode = action; st.timer = ticks; });
}

// ---------------------------------------------------------------------------
// Siftite Recovery: death capture, MiniRift, SiftiteReturn
// (port of SiftiteRecoveryManager + SiftiteDeathMixin + MiniRiftEntity +
//  SiftiteReturnEntity)
// ---------------------------------------------------------------------------

/// Every item in `data/the_sift/tags/item/siftite_items.json`.
const SIFTITE_ITEMS: &[&str] = &[
    "the_sift:siftslate_siftite_ore",
    "the_sift:siftite_nugget",
    "the_sift:siftite_ingot",
    "the_sift:siftite_upgrade_smithing_template",
    "the_sift:siftite_sword",
    "the_sift:siftite_shovel",
    "the_sift:siftite_pickaxe",
    "the_sift:siftite_axe",
    "the_sift:siftite_hoe",
    "the_sift:siftite_spear",
    "the_sift:siftite_helmet",
    "the_sift:siftite_chestplate",
    "the_sift:siftite_leggings",
    "the_sift:siftite_boots",
    "the_sift:soulshale_siftite_ore",
    "the_sift:siftite_block",
];

fn can_recover_item(host: &dyn Host, stack: &ItemStack) -> bool {
    let id = stack.item().id(host);
    SIFTITE_ITEMS.contains(&id.as_str())
        && !EnchantmentEffect::new("minecraft:prevent_equipment_drop")
            .is_some_and(|e| ItemResource::of(stack).has_enchantment_effect(host, e))
}

struct RecoveryData {
    pending: HashMap<u128, Vec<ItemStack>>,
    due_at: HashMap<u128, i64>,
}

static RECOVERY: OnceLock<Mutex<RecoveryData>> = OnceLock::new();
fn recovery() -> &'static Mutex<RecoveryData> {
    RECOVERY.get_or_init(|| Mutex::new(RecoveryData { pending: HashMap::new(), due_at: HashMap::new() }))
}

struct RiftState {
    owner: Option<u128>,
    pending: Vec<ItemStack>,
    batch_order: i64,
    next_idx: i64,
    closing: i32,
    age: i32,
}

static RIFTS: OnceLock<Mutex<HashMap<u32, RiftState>>> = OnceLock::new();
fn rifts() -> MutexGuard<'static, HashMap<u32, RiftState>> {
    RIFTS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone)]
struct ReturnState {
    owner: Option<u128>,
    order: i64,
    stack: ItemStack,
    age: i32,
}

static RETURNS: OnceLock<Mutex<HashMap<u32, ReturnState>>> = OnceLock::new();
fn returns() -> MutexGuard<'static, HashMap<u32, ReturnState>> {
    RETURNS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

const RECOVERY_FILE: &str = "siftite_recovery.nbt";
static RECOVERY_LOADED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// --- minimal NBT binary writer/reader for ItemStack.to_nbt round-trips ---
fn nbt_w_str(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    out.extend((b.len().min(u16::MAX as usize) as u16).to_be_bytes());
    out.extend(&b[..b.len().min(u16::MAX as usize)]);
}
fn nbt_w_tag(out: &mut Vec<u8>, tag: &Tag) {
    out.push(tag.id());
    nbt_w_payload(out, tag);
}
fn nbt_w_payload(out: &mut Vec<u8>, tag: &Tag) {
    match tag {
        Tag::End => {}
        Tag::Byte(v) => out.push(*v as u8),
        Tag::Short(v) => out.extend(v.to_be_bytes()),
        Tag::Int(v) => out.extend(v.to_be_bytes()),
        Tag::Long(v) => out.extend(v.to_be_bytes()),
        Tag::Float(v) => out.extend(v.to_be_bytes()),
        Tag::Double(v) => out.extend(v.to_be_bytes()),
        Tag::ByteArray(v) => { out.extend((v.len() as i32).to_be_bytes()); out.extend(v); }
        Tag::String(s) => nbt_w_str(out, &s.to_string_lossy()),
        Tag::List(items) => {
            let et = items.first().map(|t| t.id()).unwrap_or(0);
            out.push(et);
            out.extend((items.len() as i32).to_be_bytes());
            for t in items { nbt_w_payload(out, t); }
        }
        Tag::Compound(map) => nbt_w_compound(out, map),
        Tag::IntArray(v) => { out.extend((v.len() as i32).to_be_bytes()); for x in v { out.extend(x.to_be_bytes()); } }
        Tag::LongArray(v) => { out.extend((v.len() as i32).to_be_bytes()); for x in v { out.extend(x.to_be_bytes()); } }
    }
}
fn nbt_w_compound(out: &mut Vec<u8>, map: &Compound) {
    for (k, v) in map {
        out.push(v.id());
        nbt_w_str(out, &k.to_string_lossy());
        nbt_w_payload(out, v);
    }
    out.push(0);
}
struct NbtRd<'a> { b: &'a [u8], p: usize }
impl<'a> NbtRd<'a> {
    fn u8(&mut self) -> Option<u8> { let v = *self.b.get(self.p)?; self.p += 1; Some(v) }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> { let e = self.p.checked_add(n)?; let s = self.b.get(self.p..e)?; self.p = e; Some(s) }
    fn u16(&mut self) -> Option<u16> { Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?)) }
    fn u32(&mut self) -> Option<u32> { Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?)) }
    fn u128(&mut self) -> Option<u128> { Some(u128::from_be_bytes(self.take(16)?.try_into().ok()?)) }
    fn i32(&mut self) -> Option<i32> { Some(i32::from_be_bytes(self.take(4)?.try_into().ok()?)) }
    fn i64(&mut self) -> Option<i64> { Some(i64::from_be_bytes(self.take(8)?.try_into().ok()?)) }
    fn string(&mut self) -> Option<String> {
        let n = self.u16()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
    fn payload(&mut self, ty: u8) -> Option<Tag> {
        Some(match ty {
            0 => Tag::End,
            1 => Tag::Byte(self.u8()? as i8),
            2 => Tag::Short(self.u16()? as i16),
            3 => Tag::Int(self.i32()?),
            4 => Tag::Long(self.i64()?),
            5 => Tag::Float(u32::from_be_bytes(self.take(4)?.try_into().ok()?)),
            6 => Tag::Double(u64::from_be_bytes(self.take(8)?.try_into().ok()?)),
            7 => { let n = self.i32()?.max(0) as usize; Tag::ByteArray(self.take(n)?.to_vec()) }
            8 => Tag::String(self.string()?.as_str().into()),
            9 => {
                let et = self.u8()?;
                let n = self.i32()?.max(0) as usize;
                let mut items = Vec::with_capacity(n.min(4096));
                for _ in 0..n { items.push(self.payload(et)?); }
                Tag::List(items)
            }
            10 => Tag::Compound(self.compound()?),
            11 => { let n = self.i32()?.max(0) as usize; let mut v = Vec::with_capacity(n.min(4096)); for _ in 0..n { v.push(self.i32()?); } Tag::IntArray(v) }
            12 => { let n = self.i32()?.max(0) as usize; let mut v = Vec::with_capacity(n.min(4096)); for _ in 0..n { v.push(self.i64()?); } Tag::LongArray(v) }
            _ => return None,
        })
    }
    fn compound(&mut self) -> Option<Compound> {
        let mut entries: Vec<(String, Tag)> = Vec::new();
        loop {
            let ty = self.u8()?;
            if ty == 0 { break; }
            let name = self.string()?;
            let val = self.payload(ty)?;
            entries.push((name, val));
            if entries.len() > 100_000 { return None; }
        }
        let pairs: Vec<(&str, Tag)> = entries.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        match Tag::compound(pairs) { Tag::Compound(m) => Some(m), _ => None }
    }
}

fn recovery_file() -> Option<ConfigPath> { ConfigPath::new(RECOVERY_FILE).ok() }

/// Load persisted pending lists once per server world. Mirrors the original
/// command-storage `loadPending` (only recoverable stacks are accepted).
fn ensure_recovery_loaded(host: &mut dyn ServerHost) {
    if RECOVERY_LOADED.load(Ordering::Relaxed) { return; }
    let Some(path) = recovery_file() else { RECOVERY_LOADED.store(true, Ordering::Relaxed); return; };
    let files = host.world_data_files();
    let bytes = match files.read(&path) {
        Ok(b) => b,
        Err(ConfigFileError::NoWorld) | Err(ConfigFileError::NoCallingMod) => return,
        Err(_) => { RECOVERY_LOADED.store(true, Ordering::Relaxed); return; }
    };
    let mut loaded: Vec<(u128, Vec<ItemStack>)> = Vec::new();
    if bytes.starts_with(b"SREC1") {
        let mut rd = NbtRd { b: &bytes[5..], p: 0 };
        if let Some(players) = rd.u32() {
            for _ in 0..players.min(100_000) {
                let Some(uuid) = rd.u128() else { break; };
                let Some(n) = rd.u32() else { break; };
                let mut stacks = Vec::new();
                let mut bad = false;
                for _ in 0..n.min(100_000) {
                    let Some(len) = rd.u32() else { bad = true; break; };
                    let Some(chunk) = rd.take(len as usize) else { bad = true; break; };
                    let mut ir = NbtRd { b: chunk, p: 0 };
                    let ok = (|| -> Option<Compound> {
                        if ir.u8()? != 10 { return None; }
                        let _ = ir.string()?;
                        ir.compound()
                    })();
                    if let Some(c) = ok {
                        if let Some(st) = ItemStack::from_nbt(host, &c) {
                            if can_recover_item(host, &st) { stacks.push(st); }
                        }
                    }
                }
                if !stacks.is_empty() { loaded.push((uuid, stacks)); }
                if bad { break; }
            }
        }
    }
    if !loaded.is_empty() {
        let mut rec = recovery().lock().unwrap_or_else(|e| e.into_inner());
        for (uuid, stacks) in loaded {
            rec.pending.entry(uuid).or_default().extend(stacks);
        }
    }
    RECOVERY_LOADED.store(true, Ordering::Relaxed);
}

/// Save pending stacks into the world's `horizon-mod-data/the_sift/` folder,
/// so they survive a server restart like the original command storage.
fn save_recovery(host: &mut dyn ServerHost) {
    ensure_recovery_loaded(host);
    let Some(path) = recovery_file() else { return; };
    let snapshot: Vec<(u128, Vec<ItemStack>)> = {
        let rec = recovery().lock().unwrap_or_else(|e| e.into_inner());
        rec.pending.iter().filter(|(_, v)| !v.is_empty()).map(|(u, v)| (*u, v.clone())).collect()
    };
    let mut out: Vec<u8> = b"SREC1".to_vec();
    let mut body: Vec<u8> = Vec::new();
    body.extend((snapshot.len() as u32).to_be_bytes());
    for (uuid, stacks) in &snapshot {
        body.extend(uuid.to_be_bytes());
        let mut encoded: Vec<Vec<u8>> = Vec::new();
        for st in stacks {
            if let Some(nbt) = st.to_nbt(host) {
                let mut chunk: Vec<u8> = Vec::new();
                chunk.push(10);
                nbt_w_str(&mut chunk, "");
                nbt_w_compound(&mut chunk, &nbt);
                encoded.push(chunk);
            }
        }
        body.extend((encoded.len() as u32).to_be_bytes());
        for chunk in encoded {
            body.extend((chunk.len() as u32).to_be_bytes());
            body.extend(chunk);
        }
    }
    out.extend(body);
    let _ = host.world_data_files().write(&path, &out);
}

/// `SiftiteDeathMixin` -> `SiftiteRecoveryManager.captureOnDeath`. The
/// original removes the protected stacks right before the death loot is
/// dropped; filtering the drop list is equivalent and also protects armour
/// and off-hand slots.
pub fn on_living_drops(host: &mut dyn ServerHost, event: &mut LivingDropsEvent<'_>) -> Flow {
    if event.kind != "minecraft:player" { return Flow::Continue; }
    let Some(uuid) = event.player else { return Flow::Continue; };
    let mut captured: Vec<ItemStack> = Vec::new();
    event.drops.retain(|d| {
        if can_recover_item(host, &d.stack) {
            captured.push(d.stack.clone());
            false
        } else {
            true
        }
    });
    if !captured.is_empty() {
        ensure_recovery_loaded(host);
        {
            let mut rec = recovery().lock().unwrap_or_else(|e| e.into_inner());
            rec.pending.entry(uuid).or_default().extend(captured);
            rec.due_at.remove(&uuid);
        }
        save_recovery(host);
    }
    Flow::Continue
}

fn player_level_time(host: &dyn Host, uuid: u128) -> i64 {
    host.player(uuid)
        .and_then(|p| p.entity().level(host))
        .and_then(|l| l.game_time(host))
        .or_else(|| host.level("minecraft:overworld").and_then(|l| l.game_time(host)))
        .unwrap_or(0)
}

pub fn on_player_respawned(host: &mut dyn ServerHost, uuid: u128) {
    ensure_recovery_loaded(host);
    let has = recovery().lock().unwrap_or_else(|e| e.into_inner()).pending.get(&uuid).is_some_and(|v| !v.is_empty());
    if !has { return; }
    let due = player_level_time(host, uuid) + 40;
    recovery().lock().unwrap_or_else(|e| e.into_inner()).due_at.insert(uuid, due);
}

pub fn on_player_logged_in(host: &mut dyn ServerHost, uuid: u128) {
    ensure_recovery_loaded(host);
    let has = recovery().lock().unwrap_or_else(|e| e.into_inner()).pending.get(&uuid).is_some_and(|v| !v.is_empty());
    if !has { return; }
    let due = player_level_time(host, uuid) + 40;
    recovery().lock().unwrap_or_else(|e| e.into_inner()).due_at.entry(uuid).or_insert(due);
}

fn player_alive(host: &dyn Host, pl: PlayerRef) -> bool {
    let e = pl.entity();
    host.living(e).map(|l| l.health(host).unwrap_or(0.0) > 0.0)
        .unwrap_or_else(|| e.is_alive(host) == Some(true))
}

fn spawn_mini_rift(host: &mut dyn ServerHost, pl: PlayerRef, uuid: u128, stacks: Vec<ItemStack>, batch_order: i64) -> bool {
    let e = pl.entity();
    let Some(level) = e.level(host) else { return false; };
    let Some(origin) = e.position(host) else { return false; };
    let mut pos = [origin[0] + 1.55, origin[1] + 0.75, origin[2]];
    for i in 0..8 {
        let angle = i as f64 * std::f64::consts::PI / 4.0;
        let cand = [origin[0] + angle.cos() * 1.55, origin[1] + 0.75, origin[2] + angle.sin() * 1.55];
        let bp = floor(cand);
        if block_name(host, level, bp) == "minecraft:air"
            && block_name(host, level, [bp[0], bp[1] + 1, bp[2]]) == "minecraft:air"
        {
            pos = cand;
            break;
        }
    }
    let Some(rift) = level.spawn_mob(host, "the_sift:mini_rift", pos, SpawnReason::MobSummoned) else { return false; };
    rifts().insert(rift.id(), RiftState {
        owner: Some(uuid),
        pending: stacks,
        batch_order,
        next_idx: 0,
        closing: 0,
        age: 0,
    });
    true
}

/// Runs every server tick from `on_server_tick`.
pub fn tick_recovery(host: &mut dyn ServerHost) {
    ensure_recovery_loaded(host);
    let mut ready: Vec<(u128, i64)> = Vec::new();
    {
        let rec = recovery().lock().unwrap_or_else(|e| e.into_inner());
        if rec.due_at.is_empty() { return; }
        for (&uuid, &due) in rec.due_at.iter() {
            let Some(pl) = host.player(uuid) else { continue; };
            if !player_alive(host, pl) { continue; }
            let now = player_level_time(host, uuid);
            if now >= due { ready.push((uuid, now)); }
        }
    }
    let mut changed = false;
    for (uuid, now) in ready {
        let stacks = {
            let rec = recovery().lock().unwrap_or_else(|e| e.into_inner());
            rec.pending.get(&uuid).cloned().unwrap_or_default()
        };
        if stacks.is_empty() {
            recovery().lock().unwrap_or_else(|e| e.into_inner()).due_at.remove(&uuid);
            continue;
        }
        let Some(pl) = host.player(uuid) else { continue; };
        if spawn_mini_rift(host, pl, uuid, stacks, now) {
            let mut rec = recovery().lock().unwrap_or_else(|e| e.into_inner());
            rec.pending.remove(&uuid);
            rec.due_at.remove(&uuid);
            changed = true;
        }
    }
    if changed { save_recovery(host); }
}

fn same_dim(host: &dyn Host, a: LevelRef, b: LevelRef) -> bool {
    match (a.dimension().id(host), b.dimension().id(host)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

fn tick_mini_rift(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let _ = mob.set_no_ai(host, true);
    let _ = mob.set_persistence_required(host);
    let _ = entity.set_no_gravity(host, true);
    let _ = entity.set_invulnerable(host, true);
    let _ = entity.set_velocity(host, [0.0; 3]);
    let id = entity.id();
    // age / closing
    let (owner, age, batch_order, next_idx, first_stack, pending_empty) = {
        let mut map = rifts();
        let Some(st) = map.get_mut(&id) else { return; };
        st.age += 1;
        if st.closing > 0 {
            st.closing += 1;
            if st.closing > 12 {
                map.remove(&id);
                drop(map);
                let _ = entity.discard(host);
            }
            return;
        }
        (st.owner, st.age, st.batch_order, st.next_idx, st.pending.first().cloned(), st.pending.is_empty())
    };
    // Follow the owner across dimensions.
    if let Some(owner_u) = owner {
        if let Some(pl) = host.player(owner_u) {
            let pe = pl.entity();
            if player_alive(host, pl) {
                if let Some(olevel) = pe.level(host) {
                    if !same_dim(host, olevel, level) {
                        if let Some(op) = pe.position(host) {
                            let npos = [op[0] + 1.55, op[1] + 0.75, op[2]];
                            if let Some(nr) = olevel.spawn_mob(host, "the_sift:mini_rift", npos, SpawnReason::MobSummoned) {
                                let mut map = rifts();
                                if let Some(mut st) = map.remove(&id) {
                                    st.closing = 0;
                                    map.insert(nr.id(), st);
                                }
                                drop(map);
                                let _ = entity.discard(host);
                                return;
                            }
                        }
                    }
                }
            }
        }
    }
    // Emit one SiftiteReturn every 5 ticks after the 12-tick opening.
    if age >= 12 && age % 5 == 0 {
        if let Some(stack) = first_stack {
            let order = (batch_order << 16) + next_idx;
            if let Some(ret) = level.spawn_mob(host, "the_sift:siftite_return", pos, SpawnReason::MobSummoned) {
                let _ = ret.set_no_gravity(host, true);
                let _ = ret.set_invulnerable(host, true);
                returns().insert(ret.id(), ReturnState { owner, order, stack, age: 0 });
                let mut map = rifts();
                if let Some(st) = map.get_mut(&id) {
                    if !st.pending.is_empty() {
                        st.pending.remove(0);
                        st.next_idx += 1;
                    }
                }
            }
        }
    }
    // Close when everything was emitted.
    if age >= 12 && pending_empty {
        if let Some(st) = rifts().get_mut(&id) {
            if st.closing == 0 { st.closing = 1; }
        }
    }
}

fn max_stack_for(host: &dyn Host, stack: &ItemStack) -> u32 {
    host.max_stack_size(stack.item()).unwrap_or(64).max(1)
}

/// `SiftiteReturnEntity.canFitAny`: an empty main slot or a matching stack
/// with room. Uses live slot numbers 0..35.
fn can_fit_any(host: &dyn Host, pl: PlayerRef, incoming: &ItemStack) -> bool {
    let Some(slots) = pl.inventory_slots(host) else { return false; };
    let max = max_stack_for(host, incoming);
    let mut used = 0u64;
    for (s, st) in slots.iter() {
        if *s >= 36 { continue; }
        used |= 1u64 << *s;
        if st.is_stackable_with(incoming) && st.count() < max { return true; }
    }
    (0..36u32).any(|s| used & (1u64 << s) == 0)
}

/// `Inventory.add(remaining)`: fill matching stacks, then empty slots, return
/// the leftover (None when everything went in).
fn add_to_inventory(host: &mut dyn ServerHost, pl: PlayerRef, stack: &ItemStack) -> Option<ItemStack> {
    let Some(slots) = pl.inventory_slots(host) else { return Some(stack.clone()); };
    let max = max_stack_for(host, stack);
    let mut rem = stack.count();
    let mut used: HashMap<u32, ItemStack> = slots.into_iter().filter(|(s, _)| *s < 36).collect();
    let mut keys: Vec<u32> = used.keys().copied().collect();
    keys.sort();
    for s in keys {
        if rem == 0 { break; }
        let Some(ex) = used.get(&s).cloned() else { continue; };
        if ex.is_stackable_with(stack) && ex.count() < max {
            let add = (max - ex.count()).min(rem);
            let mut ns = ex.clone();
            if ns.set_count(ex.count() + add).is_ok() && pl.set_inventory_slot(host, s, Some(ns)).is_ok() {
                rem -= add;
            }
        }
    }
    if rem > 0 {
        for s in 0..36u32 {
            if rem == 0 { break; }
            if used.contains_key(&s) { continue; }
            let add = max.min(rem);
            let mut ns = stack.clone();
            if ns.set_count(add).is_err() { continue; }
            if pl.set_inventory_slot(host, s, Some(ns)).is_ok() {
                rem -= add;
                used.insert(s, stack.clone());
            }
        }
    }
    if rem == 0 {
        None
    } else if rem == stack.count() {
        Some(stack.clone())
    } else {
        let mut ns = stack.clone();
        let _ = ns.set_count(rem);
        Some(ns)
    }
}

/// `hasEarlierDelivery`: among live SiftiteReturn entities of the same owner
/// in this dimension, is there one with a smaller deliveryOrder?
fn has_earlier_delivery(host: &mut dyn ServerHost, level: LevelRef, center: [f64; 3], owner_u: u128, my_order: i64, my_id: u32) -> bool {
    let ents = find_entities(host, level, center, 96.0, 96.0);
    let map = returns();
    for e in ents {
        if e.id() == my_id { continue; }
        let Some(st) = map.get(&e.id()) else { continue; };
        if st.owner != Some(owner_u) { continue; }
        if st.order < my_order { return true; }
        if st.order == my_order && e.id() < my_id { return true; }
    }
    false
}

fn tick_siftite_return(host: &mut dyn ServerHost, level: LevelRef, _mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let _ = entity.set_no_gravity(host, true);
    let _ = entity.set_invulnerable(host, true);
    let id = entity.id();
    let Some((owner, order, stack)) = returns().get(&id).map(|s| (s.owner, s.order, s.stack.clone())) else {
        return;
    };
    {
        let mut map = returns();
        if let Some(st) = map.get_mut(&id) { st.age += 1; }
    }
    let Some(owner_u) = owner else { let _ = entity.discard(host); return; };
    let Some(pl) = host.player(owner_u) else {
        let _ = entity.set_velocity(host, [0.0; 3]);
        return;
    };
    let pe = pl.entity();
    if !player_alive(host, pl) {
        let _ = entity.set_velocity(host, [0.0; 3]);
        return;
    }
    let Some(olevel) = pe.level(host) else { return; };
    if !same_dim(host, olevel, level) {
        // Re-create in the owner's dimension, carrying the same item.
        let Some(op) = pe.position(host) else { return; };
        let npos = [op[0], op[1] + 0.75, op[2]];
        if let Some(ne) = olevel.spawn_mob(host, "the_sift:siftite_return", npos, SpawnReason::MobSummoned) {
            let _ = ne.set_no_gravity(host, true);
            let _ = ne.set_invulnerable(host, true);
            returns().insert(ne.id(), ReturnState { owner, order, stack, age: 0 });
            returns().remove(&id);
            let _ = entity.discard(host);
        }
        return;
    }
    let Some(op) = pe.position(host) else { return; };
    let bb_h = pe.dimensions(host).map(|d| d[1]).unwrap_or(1.8);
    let center = [op[0], op[1] + bb_h * 0.62, op[2]];
    let waiting = has_earlier_delivery(host, level, pos, owner_u, order, id);
    let mut current = stack.clone();
    if !waiting && dist_sqr(pos, center) <= 0.4225 {
        // Deliver as much as fits.
        let leftover = add_to_inventory(host, pl, &current);
        match leftover {
            None => {
                returns().remove(&id);
                let _ = entity.discard(host);
                return;
            }
            Some(rem) => {
                if rem.count() != current.count() {
                    current = rem;
                    if let Some(st) = returns().get_mut(&id) { st.stack = current.clone(); }
                }
                // else: nothing fit, keep circulating
            }
        }
    }
    let inventory_full = waiting || !can_fit_any(host, pl, &current);
    let age = returns().get(&id).map(|s| s.age).unwrap_or(0);
    let dest = if inventory_full {
        let angle = age as f64 * 0.17 + ((id & 0xF) as f64) * 0.39;
        [center[0] + angle.cos() * 1.65, center[1] + 0.35 + (angle * 1.7).sin() * 0.35, center[2] + angle.sin() * 1.65]
    } else {
        center
    };
    let delta = sub(dest, pos);
    let k = if inventory_full { 0.3 } else { 0.38 };
    let desired = mul(delta, k);
    let old = entity.velocity(host).unwrap_or([0.0; 3]);
    let mut v = add(mul(old, 0.65), mul(desired, 0.35));
    let max_speed = if inventory_full { 0.45 } else { 1.25 };
    let l2 = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if l2 > max_speed * max_speed { v = mul(v, max_speed / l2.sqrt()); }
    let _ = entity.set_velocity(host, v);
    if age % 2 == 0 {
        crate::client::emit_vanilla_particle(host, level, "end_rod", pos, [0.03, 0.03, 0.03], 0.005);
    }
}

// ---------------------------------------------------------------------------
// Warden <-> DarkSniffer petting (port of WardenDarkSnifferMixin)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct WardenState {
    target: Option<u128>,
    petting_ticks: i32,
    approach_ticks: i32,
    cooldown: i32,
}

static WARDENS: OnceLock<Mutex<HashMap<u32, WardenState>>> = OnceLock::new();

fn warden_state(id: u32) -> WardenState {
    WARDENS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
        .get(&id).copied().unwrap_or(WardenState { target: None, petting_ticks: 0, approach_ticks: 0, cooldown: -1 })
}
fn warden_with<R>(id: u32, f: impl FnOnce(&mut WardenState) -> R) -> R {
    let mut map = WARDENS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let st = map.entry(id).or_insert(WardenState { target: None, petting_ticks: 0, approach_ticks: 0, cooldown: -1 });
    f(st)
}

fn warden_calm(host: &dyn Host, mob: MobRef, entity: EntityRef) -> bool {
    if entity.is_alive(host) == Some(false) { return false; }
    if mob.target(host).is_some() { return false; }
    if mob.is_aggressive(host) == Some(true) { return false; }
    if let Some(p) = entity.pose(host) {
        if p != "standing" { return false; }
    }
    true
}

fn sniffer_available(host: &dyn Host, e: EntityRef) -> bool {
    if kind_id(host, e) != "the_sift:dark_sniffer" { return false; }
    if alive_living(host, e).is_none() { return false; }
    let Some(m) = host.mob(e) else { return false; };
    if m.is_aggressive(host) == Some(true) || m.target(host).is_some() { return false; }
    ai_save::with_state(e.id(), |st| st.petting_ticks <= 0 && st.petter.is_none())
}

fn sniffer_begin_petting(host: &mut dyn ServerHost, sniffer: EntityRef, petter: Option<u128>, duration: i32) {
    ai_save::with_state(sniffer.id(), |st| {
        st.petter = petter;
        if duration > st.petting_ticks { st.petting_ticks = duration; }
        st.dirty = true;
    });
    if let Some(m) = host.mob(sniffer) {
        let _ = m.set_target(host, None);
        let _ = m.set_aggressive(host, false);
        let _ = m.stop(host);
    }
    ai_save::with_state(sniffer.id(), |st| { st.mode = 0; st.timer = 0; st.pos = [0.0; 3]; st.pos2 = [0.0; 3]; st.value = 0.0; st.flags = 0; });
}

fn sniffer_end_petting(host: &mut dyn ServerHost, sniffer: EntityRef) {
    ai_save::with_state(sniffer.id(), |st| { st.petter = None; st.petting_ticks = 0; st.dirty = true; });
    let _ = host;
}

fn warden_stop_petting(host: &mut dyn ServerHost, level: LevelRef, warden_id: u32, target_uuid: Option<u128>, completed: bool) {
    if let Some(tu) = target_uuid {
        if let Some(e) = level.entity_by_uuid(host, EntityUuid(tu)) {
            sniffer_end_petting(host, e);
        }
    }
    let cd = if completed { 2400 + rnd(2401) as i32 } else { 600 + rnd(601) as i32 };
    warden_with(warden_id, |st| {
        st.target = None;
        st.petting_ticks = 0;
        st.approach_ticks = 0;
        st.cooldown = cd;
    });
}

fn tick_warden(host: &mut dyn ServerHost, level: LevelRef, mob: MobRef, entity: EntityRef, pos: [f64; 3]) {
    let id = entity.id();
    // Warden must never keep a Sculker-family target (canTargetEntity mixin).
    if let Some(t) = mob.target(host) {
        let te = t.entity();
        if te.id() != entity.id() && is_sculker(host, te) {
            let _ = mob.set_target(host, None);
        }
    }
    let mut st = warden_state(id);
    let calm = warden_calm(host, mob, entity);
    if let Some(tu) = st.target {
        // Active petting / approach phase.
        let target = level.entity_by_uuid(host, EntityUuid(tu)).filter(|e| kind_id(host, *e) == "the_sift:dark_sniffer");
        let valid = target.is_some_and(|te| {
            alive_living(host, te).is_some()
                && same_dim(host, te.level(host).unwrap_or(level), level)
                && te.position(host).is_some_and(|tp| dist_sqr(pos, tp) <= 324.0)
        }) && calm;
        if !valid {
            warden_stop_petting(host, level, id, Some(tu), false);
            return;
        }
        let te = target.unwrap();
        let Some(tp) = te.position(host) else { return; };
        look(host, mob, [tp[0], tp[1] + 1.0, tp[2]]);
        let wu = entity_uuid(host, entity);
        sniffer_begin_petting(host, te, wu, 12);
        if dist_sqr(pos, tp) > 12.25 {
            st.approach_ticks += 1;
            if st.approach_ticks > 240 {
                warden_stop_petting(host, level, id, Some(tu), false);
                return;
            }
            warden_with(id, |s| { s.approach_ticks = st.approach_ticks; });
            move_to(host, mob, tp, 0.55);
            return;
        }
        stop(host, mob);
        if st.petting_ticks % 20 == 8 {
            let bh = te.dimensions(host).map(|d| d[1]).unwrap_or(1.8);
            crate::client::emit_vanilla_particle(host, level, "heart",
                [tp[0], tp[1] + bh + 0.35, tp[2]], [0.18, 0.08, 0.18], 0.0);
        }
        st.petting_ticks += 1;
        warden_with(id, |s| { s.petting_ticks = st.petting_ticks; });
        if st.petting_ticks >= 100 {
            warden_stop_petting(host, level, id, Some(tu), true);
        }
        return;
    }
    // Idle: cooldown then search, only while completely calm.
    if st.cooldown < 0 {
        st.cooldown = 800 + rnd(801) as i32;
        warden_with(id, |s| s.cooldown = st.cooldown);
    }
    if st.cooldown > 0 {
        st.cooldown -= 1;
        warden_with(id, |s| s.cooldown = st.cooldown);
        return;
    }
    if !calm { return; }
    let mut best: Option<(f64, EntityRef)> = None;
    for e in find_entities(host, level, pos, 18.0, 18.0) {
        if e.id() == id { continue; }
        if !sniffer_available(host, e) { continue; }
        let Some(ep) = e.position(host) else { continue; };
        let d = dist_sqr(pos, ep);
        if d <= 18.0 * 18.0 && best.is_none_or(|(bd, _)| d < bd) { best = Some((d, e)); }
    }
    let Some((_, cand)) = best else {
        let cd = 300 + rnd(301) as i32;
        warden_with(id, |s| s.cooldown = cd);
        return;
    };
    let Some(cu) = entity_uuid(host, cand) else { return; };
    let wu = entity_uuid(host, entity);
    sniffer_begin_petting(host, cand, wu, 260);
    warden_with(id, |s| {
        s.target = Some(cu);
        s.approach_ticks = 0;
        s.petting_ticks = 0;
    });
}

/// `living_change_target`: Warden must never choose a Sculker-family mob.
pub fn on_living_change_target(host: &dyn Host, event: &mut LivingChangeTargetEvent<'_>) -> Flow {
    if kind_id(host, event.mob.entity()) != "minecraft:warden" { return Flow::Continue; }
    let bad = event.new_target.as_ref().is_some_and(|l| is_sculker(host, l.entity()));
    if bad { *event.new_target = None; }
    Flow::Continue
}

// ---------------------------------------------------------------------------
// interactions (Blub tame/feed/sit, Nuzzle dye, Singer barter)// ---------------------------------------------------------------------------
// interactions (Blub tame/feed/sit, Nuzzle dye, Singer barter)
// ---------------------------------------------------------------------------

pub fn on_entity_interact(host: HostSide, event: &mut EntityInteractEvent<'_>) -> Option<InteractionResult> {
    let HostSide::Server(host) = host else { return None };
    let kind = event.kind.strip_prefix("the_sift:").unwrap_or(event.kind);
    if !matches!(kind, "blub" | "nuzzle" | "singer") { return None; }
    let entity = host.entity(u32::try_from(event.entity).ok()?)?;
    let pos = entity.position(host)?;
    let level = host.level(event.dimension).or_else(|| entity.level(host))?;
    let (player_l, player_e, _pp) = nearest_player_where(host, level, pos, 8.0, true)
        .or_else(|| nearest_player_where(host, level, pos, 8.0, false))?;
    let stack = event.stack.cloned();
    let item_id = stack.as_ref().map(|s| s.item().id(host)).unwrap_or_default();
    match kind {
        "blub" => {
            let sid = entity.id();
            let (tamed, sitting, owner_u) = ai_save::with_state(sid, |st| (st.tamed, st.sitting, st.owner));
            let p_uuid = entity_uuid(host, player_e);
            if tamed {
                if owner_u == p_uuid && item_id.is_empty() {
                    // Owner right-click toggles sitting.
                    let ns = !sitting;
                    ai_save::with_state(sid, |st| { st.sitting = ns; st.dirty = true; });
                    if let Some(l) = host.living(entity) { let _ = l.set_in_sitting_pose(host, ns); }
                    if let Some(m) = host.mob(entity) { let _ = m.set_target(host, None); }
                    return Some(InteractionResult::SuccessServer);
                }
                if !item_id.is_empty() && BLUB_FOOD.contains(&item_id.as_str()) {
                    let hp = player_l.health(host).unwrap_or(0.0);
                    let max = player_l.max_health(host).unwrap_or(20.0);
                    let blub_l = host.living(entity)?;
                    let bhp = blub_l.health(host).unwrap_or(0.0);
                    let bmax = blub_l.max_health(host).unwrap_or(12.0);
                    if bhp < bmax {
                        let _ = blub_l.heal(host, 4.0);
                        consume_hand(host, player_l, event.hand, &stack);
                        let _ = hp; let _ = max;
                        return Some(InteractionResult::SuccessServer);
                    }
                }
                None
            } else if item_id == "the_sift:blubby_berries" {
                let anger = ai_save::with_state(sid, |st| st.anger_ticks);
                let has_target = host.mob(entity).and_then(|m| m.target(host)).is_some();
                if has_target || anger > 0 { return None; }
                consume_hand(host, player_l, event.hand, &stack);
                if rnd(3) == 0 {
                    ai_save::with_state(sid, |st| {
                        st.tamed = true; st.owner = p_uuid; st.sitting = false; st.anger_ticks = 0; st.dirty = true;
                    });
                    let _ = host.living(entity)?.set_attribute_base(host, "minecraft:max_health", 20.0);
                    play(host, level, pos, "minecraft:entity.player.levelup", 0.6, 1.3);
                } else {
                    play(host, level, pos, "minecraft:entity.generic.eat", 0.6, 1.0);
                }
                return Some(InteractionResult::SuccessServer);
            } else { None }
        }
        "nuzzle" => {
            // Dye interaction: if holding a dye item (minecraft:*_dye), consume and store colour.
            if item_id.ends_with("_dye") {
                let sid = entity.id();
                let old = ai_save::with_state(sid, |st| st.color);
                let newc = dye_id(&item_id);
                if old == newc { return None; }
                consume_hand(host, player_l, event.hand, &stack);
                ai_save::with_state(sid, |st| { st.color = newc; st.dirty = true; });
                play(host, level, pos, "minecraft:item.dye.use", 1.0, 1.0);
                return Some(InteractionResult::SuccessServer);
            }
            None
        }
        "singer" => {
            if item_id == "the_sift:soul_block" {
                let sid = entity.id();
                let mode = ai_save::with_state(sid, |st| st.mode);
                let can = mode == 3;
                if can {
                    consume_hand(host, player_l, event.hand, &stack);
                    ai_save::with_state(sid, |st| { st.mode = 5; st.timer = 0; st.ref_uuid = entity_uuid(host, player_e); st.dirty = true; });
                    let _ = host.mob(entity).map(|m| m.stop(host));
                    play(host, level, pos, "the_sift:entity.singer.barter", 0.9, 1.0);
                }
                return Some(InteractionResult::SuccessServer);
            }
            None
        }
        _ => None,
    }
}

fn consume_hand(host: &mut dyn ServerHost, player: LivingRef, hand: Hand, stack: &Option<ItemStack>) {
    let Some(stack) = stack.as_ref() else { return };
    let c = stack.count();
    let new = if c > 1 { ItemStack::new(stack.item(), c - 1) } else { None };
    let _ = player.set_hand_item(host, hand, new);
}

fn dye_id(item: &str) -> i32 {
    match item {
        "minecraft:white_dye" => 0, "minecraft:orange_dye" => 1, "minecraft:magenta_dye" => 2,
        "minecraft:light_blue_dye" => 3, "minecraft:yellow_dye" => 4, "minecraft:lime_dye" => 5,
        "minecraft:pink_dye" => 6, "minecraft:gray_dye" => 7, "minecraft:light_gray_dye" => 8,
        "minecraft:cyan_dye" => 9, "minecraft:purple_dye" => 10, "minecraft:blue_dye" => 11,
        "minecraft:brown_dye" => 12, "minecraft:green_dye" => 13, "minecraft:red_dye" => 14,
        "minecraft:black_dye" => 15, _ => -1,
    }
}
