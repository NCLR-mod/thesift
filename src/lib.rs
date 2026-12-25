//! Mielon's The Sift for Horizon.
//!
//! The carried assets/data supply the blocks, items, mobs, recipes, loot,
//! worldgen and the Sift dimension; this crate adds the behaviour side:
//! the Sift Rift item places a Sift portal, and a player standing in a
//! `the_sift:sift_portal` block travels between the Overworld and
//! `the_sift:the_sift` after the portal delay.

mod ai;
mod ai_save;
mod models;
mod render;

use mod_api::{self, *};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const OVERWORLD: &str = "minecraft:overworld";
const SIFT: &str = "the_sift:the_sift";
const PORTAL: &str = "the_sift:sift_portal";
const PORTAL_DELAY: u32 = 60;
const PORTAL_COOLDOWN: i64 = 40;

type Corner = [i32; 3];
type Contact = (u128, String, Corner);

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);
static PLAYER_TASKS: OnceLock<Mutex<HashMap<u64, Contact>>> = OnceLock::new();
static COOLDOWNS: OnceLock<Mutex<HashMap<u128, i64>>> = OnceLock::new();

fn player_tasks() -> &'static Mutex<HashMap<u64, Contact>> {
    PLAYER_TASKS.get_or_init(Default::default)
}
fn cooldowns() -> &'static Mutex<HashMap<u128, i64>> {
    COOLDOWNS.get_or_init(Default::default)
}

fn id_part(state: &str) -> &str {
    state.split(['[', '{']).next().unwrap_or(state)
}

fn name_at(level: LevelRef, host: &dyn ServerHost, at: Corner) -> Option<String> {
    let state = level.block_state(host, at)?;
    let name = host.block_state_string(state)?;
    Some(id_part(&name).to_owned())
}

fn clear_id(id: &str) -> bool {
    matches!(id, "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air")
        || id == PORTAL
}

fn is_portal_here(level: LevelRef, host: &dyn ServerHost, feet: [f64; 3]) -> bool {
    let [x, y, z] = feet.map(|v| v.floor() as i32);
    for at in [[x, y, z], [x, y - 1, z]] {
        if feet[1] > at[1] as f64 + 1.05 {
            continue;
        }
        if name_at(level, host, at).as_deref() == Some(PORTAL) {
            return true;
        }
    }
    false
}

fn destination(from: &str) -> Option<&'static str> {
    match from {
        OVERWORLD => Some(SIFT),
        SIFT => Some(OVERWORLD),
        _ => None,
    }
}

/// A safe landing position in `to`: same column, scanned from the top for a
/// solid floor with two clear cells above it.
fn landing(level: LevelRef, host: &mut dyn ServerHost, x: i32, z: i32) -> [f64; 3] {
    let fallback_y = 80.0;
    let Some((bottom, height)) = level.height(host) else {
        return [x as f64 + 0.5, fallback_y, z as f64 + 0.5];
    };
    let top = bottom + height - 1;
    let mut y = top - 2;
    while y > bottom + 1 {
        let Ok(below) = name_at(level, host, [x, y - 1, z]).ok_or(()) else { break };
        let Ok(here) = name_at(level, host, [x, y, z]).ok_or(()) else { break };
        let Ok(above) = name_at(level, host, [x, y + 1, z]).ok_or(()) else { break };
        if below != "minecraft:air" && clear_id(&here) && clear_id(&above) {
            return [x as f64 + 0.5, y as f64, z as f64 + 0.5];
        }
        y -= 1;
    }
    [x as f64 + 0.5, (bottom + height / 2) as f64, z as f64 + 0.5]
}

fn tick_portal(host: &mut dyn ServerHost, player: PlayerRef) {
    let uuid = player.uuid();
    let entity = player.entity();
    let Some(level) = entity.level(host) else { return };
    let Some(pos) = entity.position(host) else { return };
    let Some(dim) = level.dimension().id(host) else { return };
    if destination(&dim).is_none() {
        return;
    }
    let anchor = pos.map(|v| v.floor() as i32);
    let inside = is_portal_here(level, host, pos);
    let mut tasks = player_tasks().lock().unwrap_or_else(|e| e.into_inner());
    tasks.retain(|_, (p, world, at)| {
        *p != uuid || (inside && *world == dim && *at == anchor)
    });
    if tasks.values().any(|t| t.0 == uuid) || !inside {
        return;
    }
    drop(tasks);
    let Some(now) = level.game_time(host) else { return };
    if cooldowns()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&uuid)
        .is_some_and(|until| now < *until)
    {
        return;
    }
    let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    player_tasks()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(token, (uuid, dim, anchor));
    if host.schedule_task(PORTAL_DELAY, token).is_err() {
        player_tasks()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&token);
    }
}

#[derive(Clone)]
struct SiftRiftItem;

#[mod_api::horizon_part]
impl ItemPart for SiftRiftItem {
    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return None;
        };
        let [px, py, pz] = event.pos;
        let [fx, fy, fz] = event.face;
        let at = [px + fx, py + fy, pz + fz];
        let cmd = format!(
            "setblock {} {} {} {PORTAL}[axis=x]",
            at[0], at[1], at[2]
        );
        let _ = host.commands().run_command(&cmd);
        Some(InteractionResult::SuccessServer)
    }
}

#[derive(Default)]
pub struct Mod;

#[mod_api::horizon_mod]
impl Hooks for Mod {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        let key = r.item_key("the_sift:sift_rift");
        r.item_part(key, SiftRiftItem);
        ai::register(r);
    }

    fn wasm_mob_goal(
        &self,
        host: &dyn Host,
        event: &mut WasmMobGoalEvent<'_>,
    ) -> Option<WasmGoalAnswer> {
        ai::on_wasm_goal(host, event)
    }

    fn entity_tick_listened(&self, _host: &mut dyn ServerHost, event: &mut EntityTickListenedEvent) {
        event.listened = true;
    }

    fn entity_tick_pre(
        &self,
        host: &mut dyn ServerHost,
        event: &mut EntityTickPreEvent<'_>,
    ) -> Flow {
        if let Some(entity) = host.entity(event.entity) {
            ai::on_entity_pre(host, entity, event.kind);
        }
        Flow::Continue
    }

    fn entity_tick_post(&self, host: &mut dyn ServerHost, event: &mut EntityTickPostEvent<'_>) {
        if let Some(entity) = host.entity(event.entity) {
            ai::on_entity_tick(host, entity, event.kind);
        }
    }

    fn register_entity_renderers(
        &self,
        _cx: &RegistrationContext,
        event: &mut RegisterEntityRenderersEvent<'_>,
    ) {
        render::register_renderers(event);
    }

    fn add_pack_finders(&self, _host: HostSide<'_>, event: &mut AddPackFindersEvent<'_>) {
        for kind in [PackType::ClientResources, PackType::ServerData] {
            let mut pack = PackRegistration::new(
                Identifier::parse("the_sift:data/the_sift/vanilla_pack").unwrap(),
                kind,
                Text::literal("The Sift Vanilla Overrides"),
            );
            pack.always_active = true;
            pack.hidden = true;
            pack.position = PackPosition::Top;
            let _ = event.packs.add_pack_finders(pack);
        }
    }

    fn server_stopped(&self, _host: &mut dyn ServerHost, _event: &mut ServerStoppedEvent) {
        ai::on_server_stopped();
    }

    fn player_tick_post(&self, host: HostSide<'_>, event: &mut PlayerTickPostEvent) {
        if let HostSide::Server(host) = host {
            tick_portal(host, event.player);
        }
    }

    fn scheduled_task(&self, host: &mut dyn ServerHost, event: &mut ScheduledTaskEvent<'_>) {
        let Some((uuid, start_dim, start_anchor)) = player_tasks()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&event.token)
        else {
            return;
        };
        let Some(player) = host.player(uuid) else { return };
        let entity = player.entity();
        let Some(level) = entity.level(host) else { return };
        let Some(pos) = entity.position(host) else { return };
        let Some(dim) = level.dimension().id(host) else { return };
        if dim != start_dim || !is_portal_here(level, host, pos) {
            return;
        }
        let Some(now) = level.game_time(host) else { return };
        if cooldowns()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&uuid)
            .is_some_and(|until| now < *until)
        {
            return;
        }
        let Some(to) = destination(&dim) else { return };
        let at = landing(level, host, start_anchor[0], start_anchor[2]);
        let _ = level.play_sound(host, "minecraft:block.portal.travel", pos, SoundSource::Blocks, 1.0, 1.0);
        cooldowns()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(uuid, now + PORTAL_COOLDOWN);
        if !entity.teleport_to_level(host, to, at, None) {
            cooldowns().lock().unwrap_or_else(|e| e.into_inner()).remove(&uuid);
        }
    }
}
