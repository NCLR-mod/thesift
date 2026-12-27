//! Mob AI for The Sift, written as Horizon WASM goals with persistent state.

use mod_api::*;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::ai_save::{self, WanderData};

pub const DETECT_RANGE: f64 = 18.0;
pub const LEASH_RANGE: f64 = 28.0;

pub const STYLE_MELEE: u8 = 0;
pub const STYLE_KITER: u8 = 1;
pub const STYLE_FLYER: u8 = 2;
pub const STYLE_LEAPER: u8 = 3;
pub const STYLE_BOSS: u8 = 4;

const HOSTILE: &[(&str, u8)] = &[
    ("scavenger", STYLE_KITER),
    ("stalker", STYLE_LEAPER),
    ("monarch", STYLE_BOSS),
    ("monarch_echo", STYLE_FLYER),
    ("singer", STYLE_KITER),
    ("seedling", STYLE_LEAPER),
    ("nester", STYLE_LEAPER),
];
const RETALIATE: &[(&str, u8)] = &[
    ("echo_golem", STYLE_MELEE),
    ("pollinator", STYLE_KITER),
];
const PASSIVE: &[&str] = &["blub", "dark_sniffer", "nuzzle", "slabber", "siftite_return"];
const PANICKY: &[&str] = &["blub", "nuzzle", "slabber", "pollinator"];
const ALL: &[&str] = &[
    "blub", "dark_sniffer", "echo_golem", "monarch", "monarch_echo", "nester",
    "nuzzle", "pollinator", "scavenger", "seedling", "singer", "slabber", "stalker",
    "siftite_return",
];

pub fn register(r: &mut dyn Registrar) {
    for &id in ALL {
        let full = format!("the_sift:{id}");
        r.entity_tick_each(&full);
    }
    for &(id, style) in HOSTILE {
        let full = format!("the_sift:{id}");
        r.wasm_goal::<TargetPlayerGoal>(&full, 0, true);
        register_combat(r, &full, style);
        r.wasm_goal::<WanderGoal<false>>(&full, 8, false);
    }
    for &(id, style) in RETALIATE {
        let full = format!("the_sift:{id}");
        r.wasm_goal::<TargetAttackerGoal>(&full, 0, true);
        register_combat(r, &full, style);
        r.wasm_goal::<WanderGoal<false>>(&full, 8, false);
    }
    for &id in PASSIVE {
        let full = format!("the_sift:{id}");
        if PANICKY.contains(&id) {
            r.wasm_goal::<WanderGoal<true>>(&full, 0, false);
        }
        r.wasm_goal::<WanderGoal<false>>(&full, 6, false);
    }
}

fn register_combat(r: &mut dyn Registrar, entity: &str, style: u8) {
    match style {
        STYLE_KITER => { r.wasm_goal::<CombatGoal<STYLE_KITER>>(entity, 0, false); }
        STYLE_FLYER => { r.wasm_goal::<CombatGoal<STYLE_FLYER>>(entity, 0, false); }
        STYLE_LEAPER => { r.wasm_goal::<CombatGoal<STYLE_LEAPER>>(entity, 0, false); }
        STYLE_BOSS => { r.wasm_goal::<CombatGoal<STYLE_BOSS>>(entity, 0, false); }
        _ => { r.wasm_goal::<CombatGoal<STYLE_MELEE>>(entity, 0, false); }
    }
}

// ---------------------------------------------------------------------------
// hooks
// ---------------------------------------------------------------------------

pub fn on_wasm_goal(host: &dyn Host, event: &mut WasmMobGoalEvent<'_>) -> Option<WasmGoalAnswer> {
    mod_api::dispatch_registered_wasm_goal(host, event.kind, event.instance, event.op, event.mob)
}

pub fn on_entity_pre(host: &mut dyn ServerHost, entity: EntityRef, kind: &str) {
    ai_save::ensure_loaded(host, entity, kind);
}

pub fn on_entity_tick(host: &mut dyn ServerHost, entity: EntityRef, kind: &str) {
    let _ = next_seed();
    if !kind.starts_with("the_sift:") {
        return;
    }
    if matches!(kind, "the_sift:singer" | "the_sift:echo_golem" | "the_sift:monarch") {
        let ticks = entity.level(host).and_then(|level| level.game_time(host)).unwrap_or(0);
        if (ticks + i64::from(entity.id())).rem_euclid(6) == 0 {
            crate::client::emit_ambient_particles(host, entity, kind);
        }
    }
    let mob = host.mob(entity);
    if let Some(mob) = mob {
        run_requests(host, mob);
    }
    ai_save::maybe_save(host, entity, mob);
}

fn run_requests(host: &mut dyn ServerHost, mob: MobRef) {
    let id = mob.entity().id();
    let req = {
        let mut states = ai_save::lock();
        let Some(st) = states.get_mut(&id) else { return };
        let r = (st.melee_req, st.shoot_req, st.shoot_power, st.shoot_at);
        st.melee_req = false;
        st.shoot_req = false;
        r
    };
    if req.0 {
        if let Some(target) = mob.target(host) {
            let _ = mob.attack(host, target);
        }
    }
    if req.1 {
        let Ok(arrow) = Identifier::parse("minecraft:arrow") else { return };
        let Some(item) = mod_api::__private::item_key("minecraft:arrow") else { return };
        let stack = ItemStack::of(item);
        let _ = mob.look_at(host, [req.3[0], req.3[1] + 1.2, req.3[2]]);
        let _ = host.spawn_projectile_from_rotation(
            mob.living(),
            &arrow,
            &stack,
            0.3,
            req.2,
            3.0,
        );
        let kind = mob.entity().kind(host).map(|k| k.id(host)).unwrap_or_default();
        if kind == "the_sift:monarch" || kind == "the_sift:monarch_echo" {
            // A three-arrow fan for the Monarch and its echo.
            for dx in [-0.9f64, 0.9] {
                let _ = mob.look_at(host, [req.3[0] + dx, req.3[1] + 1.2, req.3[2]]);
                let _ = host.spawn_projectile_from_rotation(
                    mob.living(),
                    &arrow,
                    &stack,
                    0.3,
                    req.2 * 0.9,
                    4.5,
                );
            }
        }
    }
}

pub fn on_server_stopped() {
    ai_save::reset();
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn is_alive_living(host: &dyn Host, entity: EntityRef) -> Option<LivingRef> {
    let living = host.living(entity)?;
    (living.health(host)? > 0.0).then_some(living)
}

fn is_player(host: &dyn Host, entity: EntityRef) -> bool {
    entity.kind(host).is_some_and(|key| key.id(host) == "minecraft:player")
}

fn los(host: &dyn Host, living: LivingRef, target: LivingRef) -> bool {
    living.has_line_of_sight(host, target.entity()) != Some(false)
}

fn dist_sqr(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    dist_sqr(a, b).sqrt()
}

fn nearest_player(host: &dyn Host, mob: MobRef, range: f64) -> Option<(LivingRef, [f64; 3])> {
    let pos = mob.entity().position(host)?;
    let level = mob.entity().level(host)?;
    let min = [pos[0] - range, pos[1] - range, pos[2] - range];
    let max = [pos[0] + range, pos[1] + range, pos[2] + range];
    let candidates = level.entities_in(host, min, max)?;
    let mut best: Option<(f64, LivingRef, [f64; 3])> = None;
    for other in candidates {
        if other.id() == mob.entity().id() || !is_player(host, other) {
            continue;
        }
        let Some(living) = is_alive_living(host, other) else { continue };
        let Some(op) = other.position(host) else { continue };
        let d2 = dist_sqr(pos, op);
        if d2 <= range * range && best.is_none_or(|(bd, _, _)| d2 < bd) {
            best = Some((d2, living, op));
        }
    }
    best.map(|(_, living, op)| (living, op))
}

fn valid_target(host: &dyn Host, mob: MobRef, max_range: f64) -> Option<(LivingRef, [f64; 3])> {
    let target = mob.target(host)?;
    let alive = is_alive_living(host, target.entity())?;
    let mpos = mob.entity().position(host)?;
    let tpos = target.entity().position(host)?;
    (dist_sqr(mpos, tpos) <= max_range * max_range).then_some((alive, tpos))
}

fn fallback_attacker(host: &dyn Host, mob: MobRef) -> Option<(EntityRef, [f64; 3])> {
    let attacker = mob.living().last_attacker(host)?;
    is_alive_living(host, attacker)?;
    let pos = attacker.position(host)?;
    Some((attacker, pos))
}

fn pseudo_rand(seed: u64) -> f64 {
    let x = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    ((x >> 11) as f64) / ((1u64 << 53) as f64)
}

static SEED: AtomicU64 = AtomicU64::new(1);

fn next_seed() -> u64 {
    SEED.fetch_add(1, Ordering::Relaxed)
}

// ---------------------------------------------------------------------------
// target goals
// ---------------------------------------------------------------------------

#[derive(Default)]
struct TargetPlayerGoal;

impl WasmGoal for TargetPlayerGoal {
    fn flags(&self) -> GoalFlags { GoalFlags::TARGET }
    fn is_interruptable(&self) -> bool { false }
    fn name(&self) -> &'static str { "TheSiftTargetPlayer" }

    fn can_use(&mut self, cx: &mut WasmGoalCx<'_>) -> bool {
        let mob = cx.mob();
        if valid_target(cx.host(), mob, DETECT_RANGE).is_some() {
            return true;
        }
        if let Some((attacker, _)) = fallback_attacker(cx.host(), mob) {
            if attacker.id() != mob.entity().id() {
                if let Some(living) = is_alive_living(cx.host(), attacker) {
                    cx.set_target(Some(living));
                    return true;
                }
            }
        }
        let scans = ai_save::with_state(mob.entity().id(), |st| {
            st.target_scans = st.target_scans.wrapping_add(1);
            st.target_scans
        });
        if scans % 4 != 0 {
            return false;
        }
        if let Some((living, _)) = nearest_player(cx.host(), mob, DETECT_RANGE) {
            cx.set_target(Some(living));
            return true;
        }
        false
    }

    fn can_continue(&mut self, cx: &mut WasmGoalCx<'_>) -> bool {
        let mob = cx.mob();
        match valid_target(cx.host(), mob, LEASH_RANGE) {
            Some(_) => true,
            None => {
                if let Some((attacker, _)) = fallback_attacker(cx.host(), mob) {
                    if attacker.id() != mob.entity().id() {
                        if let Some(living) = is_alive_living(cx.host(), attacker) {
                            cx.set_target(Some(living));
                            return true;
                        }
                    }
                }
                cx.set_target(None);
                false
            }
        }
    }
}

#[derive(Default)]
struct TargetAttackerGoal;

impl WasmGoal for TargetAttackerGoal {
    fn flags(&self) -> GoalFlags { GoalFlags::TARGET }
    fn is_interruptable(&self) -> bool { false }
    fn name(&self) -> &'static str { "TheSiftTargetAttacker" }

    fn can_use(&mut self, cx: &mut WasmGoalCx<'_>) -> bool {
        let mob = cx.mob();
        let Some((attacker, _)) = fallback_attacker(cx.host(), mob) else {
            return valid_target(cx.host(), mob, DETECT_RANGE).is_some();
        };
        if attacker.id() == mob.entity().id() {
            return false;
        }
        if let Some(living) = is_alive_living(cx.host(), attacker) {
            cx.set_target(Some(living));
            return true;
        }
        false
    }

    fn can_continue(&mut self, cx: &mut WasmGoalCx<'_>) -> bool {
        let mob = cx.mob();
        match valid_target(cx.host(), mob, LEASH_RANGE + 8.0) {
            Some(_) => true,
            None => {
                cx.set_target(None);
                false
            }
        }
    }
}

// ---------------------------------------------------------------------------
// combat
// ---------------------------------------------------------------------------

struct CombatGoal<const STYLE: u8>;

impl<const STYLE: u8> Default for CombatGoal<STYLE> {
    fn default() -> Self { Self }
}

fn speed_for(style: u8) -> f64 {
    match style {
        STYLE_KITER => 1.0,
        STYLE_FLYER => 1.25,
        STYLE_LEAPER => 1.25,
        STYLE_BOSS => 1.15,
        _ => 1.05,
    }
}

fn attack_damage(style: u8) -> f32 {
    match style {
        STYLE_BOSS => 8.0,
        STYLE_LEAPER => 5.0,
        STYLE_MELEE => 6.0,
        STYLE_KITER => 2.0,
        _ => 4.0,
    }
}

impl<const STYLE: u8> WasmGoal for CombatGoal<STYLE> {
    fn flags(&self) -> GoalFlags {
        GoalFlags::MOVE.union(GoalFlags::LOOK).union(GoalFlags::JUMP)
    }

    fn requires_update_every_tick(&self) -> bool { true }
    fn is_interruptable(&self) -> bool { false }
    fn name(&self) -> &'static str { "TheSiftCombat" }

    fn can_use(&mut self, cx: &mut WasmGoalCx<'_>) -> bool {
        valid_target(cx.host(), cx.mob(), LEASH_RANGE).is_some()
    }

    fn can_continue(&mut self, cx: &mut WasmGoalCx<'_>) -> bool {
        valid_target(cx.host(), cx.mob(), LEASH_RANGE + 6.0).is_some()
    }

    fn stop(&mut self, cx: &mut WasmGoalCx<'_>) {
        let id = cx.mob().entity().id();
        ai_save::with_state(id, |st| {
            st.combat_ticks = 0;
            st.combat_nav = 0;
            st.leap_cd = 0;
            st.last_target = 0;
            st.dirty = true;
        });
    }

    fn start(&mut self, cx: &mut WasmGoalCx<'_>) {
        let mob = cx.mob();
        let last_target = mob.target(cx.host()).map(|t| t.id()).unwrap_or(0);
        ai_save::with_state(mob.entity().id(), |st| {
            st.combat_ticks = 0;
            st.combat_nav = 0;
            st.leap_cd = 0;
            st.last_target = last_target;
            st.dirty = true;
        });
    }

    fn tick(&mut self, cx: &mut WasmGoalCx<'_>) {
        let mob = cx.mob();
        let Some((target, tpos)) = valid_target(cx.host(), mob, LEASH_RANGE + 6.0) else { return };
        let id = mob.entity().id();
        let Some(mpos) = mob.entity().position(cx.host()) else { return };
        let mut states = ai_save::lock();
        let st = states.entry(id).or_default();
        if target.id() != st.last_target {
            st.last_target = target.id();
            st.combat_ticks = 0;
        }
        st.combat_ticks = st.combat_ticks.wrapping_add(1);
        st.combat_nav = st.combat_nav.saturating_sub(1);
        st.leap_cd = st.leap_cd.saturating_sub(1);
        let combat_ticks = st.combat_ticks;
        let nav_due = st.combat_nav == 0;
        let can_leap = st.leap_cd == 0 && matches!(STYLE, STYLE_LEAPER | STYLE_MELEE);
        let strafe = st.strafe_dir;
        if combat_ticks % 80 == 0 {
            st.strafe_dir = -st.strafe_dir;
        }
        drop(states);

        let eye = target.entity().eye_position(cx.host()).unwrap_or([tpos[0], tpos[1] + 1.4, tpos[2]]);
        cx.look_at(eye);
        let d = dist(mpos, tpos);
        let speed = speed_for(STYLE);

        match STYLE {
            STYLE_KITER => {
                // Keep a firing distance: back off when too close, close in when far,
                // otherwise circle the target while shooting.
                let dx = tpos[0] - mpos[0];
                let dz = tpos[2] - mpos[2];
                let len = (dx * dx + dz * dz).sqrt().max(0.001);
                let ux = dx / len;
                let uz = dz / len;
                if d < 5.0 {
                    let dest = [mpos[0] - ux * 5.0, mpos[1], mpos[2] - uz * 5.0];
                    cx.move_to(dest, speed * 1.15);
                } else if d > 12.0 {
                    if nav_due {
                        cx.move_to(tpos, speed);
                    }
                } else {
                    // Strafe sideways around the target.
                    let dest = [mpos[0] - uz * 3.0 * strafe, mpos[1], mpos[2] + ux * 3.0 * strafe];
                    cx.move_to(dest, speed);
                }
                if d < 16.0
                    && combat_ticks % 28 == 0
                    && los(cx.host(), mob.living(), target)
                {
                    if let Some(st) = ai_save::lock().get_mut(&id) { st.shoot_req = true; st.shoot_power = 1.5; st.shoot_at = tpos; st.dirty = true; }
                }
            }
            STYLE_FLYER | STYLE_BOSS => {
                // Hover above the target and dive to melee; the boss also fires volleys.
                let dest = [
                    tpos[0],
                    tpos[1] + if STYLE == STYLE_BOSS { 4.5 } else { 3.0 },
                    tpos[2],
                ];
                if d > 3.0 {
                    if nav_due {
                        cx.move_to(dest, speed);
                    }
                }
                if STYLE == STYLE_BOSS
                    && combat_ticks % 36 == 0
                    && d < 24.0
                    && los(cx.host(), mob.living(), target)
                {
                    if let Some(st) = ai_save::lock().get_mut(&id) {
                        st.shoot_req = true;
                        st.shoot_power = 1.6;
                        st.shoot_at = tpos;
                        st.dirty = true;
                    }
                }
                if d <= 4.0 && combat_ticks % 20 == 0 {
                    let _ = attack_damage(STYLE); if let Some(st) = ai_save::lock().get_mut(&id) { st.melee_req = true; st.dirty = true; }
                }
            }
            STYLE_LEAPER => {
                if d > 2.4 {
                    if can_leap && d < 9.0 {
                        if let Some(st) = ai_save::lock().get_mut(&id) {
                            st.leap_cd = 40;
                            st.combat_nav = 20;
                            st.dirty = true;
                        }
                        let dx = (tpos[0] - mpos[0]) / d;
                        let dz = (tpos[2] - mpos[2]) / d;
                        cx.set_delta_movement([dx * 0.55, 0.42, dz * 0.55]);
                        cx.jump();
                    } else if nav_due {
                        cx.move_to(tpos, speed);
                        if let Some(st) = ai_save::lock().get_mut(&id) {
                            st.combat_nav = 6;
                        }
                    }
                }
                if d <= 2.6 && combat_ticks % 18 == 0 {
                    let _ = attack_damage(STYLE); if let Some(st) = ai_save::lock().get_mut(&id) { st.melee_req = true; st.dirty = true; }
                }
            }
            _ => {
                if d > 1.9 {
                    if nav_due {
                        cx.move_to(tpos, speed);
                        if let Some(st) = ai_save::lock().get_mut(&id) {
                            st.combat_nav = 6;
                        }
                    }
                }
                if d <= 2.4 && combat_ticks % 20 == 0 {
                    let _ = attack_damage(STYLE); if let Some(st) = ai_save::lock().get_mut(&id) { st.melee_req = true; st.dirty = true; }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// wandering
// ---------------------------------------------------------------------------

struct WanderGoal<const PANIC: bool>;

impl<const PANIC: bool> Default for WanderGoal<PANIC> {
    fn default() -> Self { Self }
}

impl<const PANIC: bool> WasmGoal for WanderGoal<PANIC> {
    fn flags(&self) -> GoalFlags {
        if PANIC {
            GoalFlags::MOVE.union(GoalFlags::JUMP)
        } else {
            GoalFlags::MOVE
        }
    }

    fn is_interruptable(&self) -> bool { true }
    fn name(&self) -> &'static str {
        if PANIC { "TheSiftPanic" } else { "TheSiftWander" }
    }

    fn can_use(&mut self, cx: &mut WasmGoalCx<'_>) -> bool {
        let mob = cx.mob();
        if PANIC {
            let hurt = mob.living().last_attacker(cx.host()).is_some()
                || mob.living().health(cx.host()).unwrap_or(1.0) < mob.living().max_health(cx.host()).unwrap_or(1.0);
            if !hurt {
                return false;
            }
        }
        let id = mob.entity().id();
        let mut states = ai_save::lock();
        let Some(st) = states.get_mut(&id) else { return false };
        let slot = if PANIC { 1 } else { 0 };
        let w = &mut st.wander[slot];
        if w.dest.is_some() {
            return true;
        }
        let Some(pos) = mob.entity().position(cx.host()) else { return false };
        let now = next_seed();
        let r1 = pseudo_rand(now ^ (id as u64) ^ 0x9E37);
        let r2 = pseudo_rand(now.wrapping_mul(31) ^ (id as u64) ^ 0xA17);
        let r3 = pseudo_rand(now.wrapping_mul(17) ^ (id as u64) ^ 0xC0FFEE);
        let radius = if PANIC { 7.0 } else { 6.0 };
        let angle = r1 * std::f64::consts::TAU;
        let d = 2.0 + r2 * radius;
        w.dest = Some([pos[0] + angle.cos() * d, pos[1], pos[2] + angle.sin() * d]);
        w.remaining = 60 + (r3 * 80.0) as u32;
        w.nav = 0;
        w.attempts = 0;
        true
    }

    fn can_continue(&mut self, cx: &mut WasmGoalCx<'_>) -> bool {
        let id = cx.mob().entity().id();
        let states = ai_save::lock();
        let Some(st) = states.get(&id) else { return false };
        let slot = if PANIC { 1 } else { 0 };
        st.wander[slot].remaining > 0 && st.wander[slot].dest.is_some()
    }

    fn start(&mut self, cx: &mut WasmGoalCx<'_>) {
        let id = cx.mob().entity().id();
        if let Some(st) = ai_save::lock().get_mut(&id) {
            let slot = if PANIC { 1 } else { 0 };
            st.wander[slot].nav = 0;
            st.dirty = true;
        }
    }

    fn stop(&mut self, cx: &mut WasmGoalCx<'_>) {
        let id = cx.mob().entity().id();
        if let Some(st) = ai_save::lock().get_mut(&id) {
            let slot = if PANIC { 1 } else { 0 };
            st.wander[slot] = WanderData::default();
            st.dirty = true;
        }
    }

    fn tick(&mut self, cx: &mut WasmGoalCx<'_>) {
        let mob = cx.mob();
        let id = mob.entity().id();
        let (dest, remaining, nav) = {
            let states = ai_save::lock();
            let Some(st) = states.get(&id) else { return };
            let slot = if PANIC { 1 } else { 0 };
            let w = st.wander[slot];
            (w.dest, w.remaining, w.nav)
        };
        let Some(dest) = dest else { return };
        if remaining == 0 {
            self.stop(cx);
            return;
        }
        if nav == 0 {
            let speed = if PANIC { 1.45 } else { 0.65 };
            cx.move_to(dest, speed);
            if let Some(st) = ai_save::lock().get_mut(&id) {
                let slot = if PANIC { 1 } else { 0 };
                st.wander[slot].nav = 20;
                st.wander[slot].remaining = remaining.saturating_sub(1);
                st.dirty = true;
            }
        } else if let Some(st) = ai_save::lock().get_mut(&id) {
            let slot = if PANIC { 1 } else { 0 };
            st.wander[slot].nav = nav.saturating_sub(1);
            st.wander[slot].remaining = remaining.saturating_sub(1);
        }
        if let Some(pos) = mob.entity().position(cx.host()) {
            if dist(pos, dest) < 1.2 {
                self.stop(cx);
            }
        }
    }
}

