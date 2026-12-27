//! Block and item behaviour for The Sift's gameplay content.

use mod_api::*;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::world;

static SEED: AtomicU64 = AtomicU64::new(1);
fn next_seed() -> u64 {
    SEED.fetch_add(1, Ordering::Relaxed)
}

fn id_of(state: &str) -> &str {
    state.split(['[', '{']).next().unwrap_or(state)
}

fn state_name(level: LevelRef, host: &dyn Host, pos: [i32; 3]) -> Option<String> {
    let state = level.block_state(host, pos)?;
    Some(id_of(&host.block_state_string(state)?).to_owned())
}

fn state_prop(host: &dyn Host, state: BlockState, key: &str) -> Option<String> {
    host.block_state_string(state)
        .and_then(|s| {
            let inside = s.split_once('[')?.1;;
            let inside = inside.trim_end_matches(']');
            inside.split(',').find_map(|kv| {
                let (k, v) = kv.split_once('=')?;
                (k == key).then(|| v.trim().to_owned())
            })
        })
}

fn consume_held(host: &mut dyn ServerHost, player: u128, hand: Hand) -> bool {
    let place = ItemPlace::PlayerHand { player, hand };
    let Some(stack) = place.stack(host) else { return false };
    let resource = ItemResource::of(&stack);
    let done = host.transaction(|host, tx| Ok::<u32, ()>(place.extract(host, tx, &resource, 1))).unwrap_or(0);
    done > 0
}

fn replace_held(host: &mut dyn ServerHost, player: u128, hand: Hand, with_id: &str) -> bool {
    let Some(key) = host.item_key(&Identifier::parse(with_id).unwrap_or_else(|_| Identifier::parse("minecraft:air").unwrap())) else { return false };
    let new_stack = ItemStack::new(key, 1);
    let Some(new_stack) = new_stack else { return false };
    let place = ItemPlace::PlayerHand { player, hand };
    let resource = ItemResource::of(&new_stack);
    let done = host.transaction(|host, tx| Ok::<u32, ()>(place.exchange(host, tx, &resource, 1))).unwrap_or(0);
    done > 0
}

fn player_level<'a>(host: &'a dyn ServerHost, player: u128) -> Option<(LevelRef, [f64; 3])> {
    let p = host.player(player)?;
    let level = p.level(host)?;
    let pos = p.entity().position(host)?;
    Some((level, pos))
}

// ---------------------------------------------------------------------------
// Ichor cauldron
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct IchorCauldronPart;

impl IchorCauldronPart {
    fn level_of(&self, host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> u32 {
        let Some(state) = level.block_state(host, pos) else { return 0 };
        state_prop(host, state, "level").and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    fn set_level(&self, host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], amount: u32) {
        let state = if amount == 0 {
            host.block_state_id("minecraft:cauldron")
        } else {
            host.block_state_id(&format!("the_sift:ichor_cauldron[level={}]", amount.min(3)))
        };
        if let Some(state) = state {
            let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
            let _ = level.set_block(host, pos, state, flags);
        }
    }
}

#[mod_api::horizon_part]
impl BlockPart for IchorCauldronPart {
    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let stack = click.stack?;
        let item = stack.item().id(host);
        let player = click.player;
        let (level, _) = player_level(host, player)?;
        let pos = click.pos;
        let cur = self.level_of(host, level, pos);
        let sound = |host: &mut dyn ServerHost, id: &str| {
            let _ = level.play_sound(host, id, [pos[0] as f64 + 0.5, pos[1] as f64 + 0.5, pos[2] as f64 + 0.5], SoundSource::Blocks, 1.0, 1.0);
        };
        match item.as_str() {
            "the_sift:ichor_bucket" => {
                if cur >= 3 {
                    return Some(InteractionResult::Pass);
                }
                self.set_level(host, level, pos, 3);
                replace_held(host, player, click.hand, "minecraft:bucket");
                sound(host, "the_sift:item.ichor_bucket.empty");
                Some(InteractionResult::Success)
            }
            "minecraft:bucket" => {
                if cur < 3 {
                    return Some(InteractionResult::Pass);
                }
                self.set_level(host, level, pos, 0);
                replace_held(host, player, click.hand, "the_sift:ichor_bucket");
                sound(host, "the_sift:item.ichor_bucket.fill");
                Some(InteractionResult::Success)
            }
            "minecraft:glass_bottle" => {
                if cur == 0 {
                    return Some(InteractionResult::Pass);
                }
                self.set_level(host, level, pos, cur - 1);
                replace_held(host, player, click.hand, "the_sift:ichor_bottle");
                sound(host, "the_sift:item.ichor_bottle.fill");
                Some(InteractionResult::Success)
            }
            "the_sift:ichor_bottle" => {
                if cur >= 3 {
                    return Some(InteractionResult::Pass);
                }
                self.set_level(host, level, pos, cur + 1);
                replace_held(host, player, click.hand, "minecraft:glass_bottle");
                sound(host, "the_sift:item.ichor_bottle.empty");
                Some(InteractionResult::Success)
            }
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Sonorous deepslate
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct SonorousPart;

#[mod_api::horizon_part]
impl BlockPart for SonorousPart {
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let player = host.player(click.player)?;
        let level = player.level(host)?;
        let pos = click.pos;
        if player.entity().is_crouching(host).unwrap_or(false) {
            let mode = state_prop(host, event.state, "mode").unwrap_or_else(|| "note".to_owned());
            let next = if mode == "horn" { "note" } else { "horn" };
            let _ = host.set_block_property(pos, "mode", next);
            return Some(InteractionResult::Success);
        }
        let sound_index = (next_seed() % 8) as u32 + 1;
        let sound = format!("the_sift:block.sonorous_deepslate.sound_{sound_index}");
        let _ = level.play_sound(host, &sound, [pos[0] as f64 + 0.5, pos[1] as f64 + 1.0, pos[2] as f64 + 0.5], SoundSource::Blocks, 1.0, 1.0 + (sound_index as f32 - 4.0) * 0.06);
        Some(InteractionResult::Success)
    }
}

// ---------------------------------------------------------------------------
// Growth blocks, crops, berry bushes and saplings
// ---------------------------------------------------------------------------

pub struct GrowthPart {
    pub base: &'static str,
}

#[mod_api::horizon_part]
impl BlockPart for GrowthPart {
    fn random_tick(&self, level: &mut dyn LevelWriteHost, event: &mut RandomTickEvent) -> Flow {
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let above = [pos[0], pos[1] + 1, pos[2]];
        let Some(above_state) = level.block_state(above) else { return Flow::Continue };
        let Some(above_name) = level.state_string(above_state) else { return Flow::Continue };
        let above_id = id_of(&above_name);
        let fluid = level.fluid_state(above);
        let submerged = fluid.is_some_and(|f| !f.is_empty());
        let solid_cover = matches!(above_id, "minecraft:stone" | "minecraft:deepslate" | "minecraft:dirt" | "minecraft:grass_block" | "minecraft:netherrack" | "the_sift:siftslate" | "the_sift:soulshale");
        if above_id == "the_sift:ichor_snow" || above_id == "the_sift:ichor_snow_block" {
            return Flow::Continue;
        }
        if submerged || solid_cover {
            if let Some(base) = level.block_state_id(self.base) {
                let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
                let _ = level.set_block(pos, base, flags);
            }
        }
        Flow::Continue
    }
}

#[derive(Default)]
pub struct BerryBushPart;

fn set_grown(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], grown: bool) {
    if let Some(state) = host.block_state_id(&format!(
        "the_sift:blubby_berries_bush[grown={}]",
        if grown { "true" } else { "false" }
    )) {
        let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
        let _ = level.set_block(host, pos, state, flags);
    }
}

#[mod_api::horizon_part]
impl BlockPart for BerryBushPart {
    fn random_tick(&self, level: &mut dyn LevelWriteHost, event: &mut RandomTickEvent) -> Flow {
        let Some(grown) = level.state_property(event.state, "grown") else { return Flow::Continue };
        if grown == "false" && next_seed() % 4 == 0 {
            if let Some(state) = level.block_state_id("the_sift:blubby_berries_bush[grown=true]") {
                let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
                let _ = level.set_block([event.pos.x, event.pos.y, event.pos.z], state, flags);
            }
        }
        Flow::Continue
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let player = host.player(click.player)?;
        let level = player.level(host)?;
        if state_prop(host, event.state, "grown").as_deref() != Some("true") {
            return None;
        }
        set_grown(host, level, click.pos, false);
        let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
        let _ = flags;
        if let Some(item) = host.item_key(&Identifier::parse("the_sift:blubby_berries").ok()?) {
            if let Some(stack) = ItemStack::new(item, 1 + (next_seed() % 3) as u32) {
                let _ = level.spawn_item(host, click.pos[0] as f64 + 0.5, click.pos[1] as f64 + 0.4, click.pos[2] as f64 + 0.5, stack, 0);
            }
        }
        Some(InteractionResult::Success)
    }

    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let stack = click.stack?;
        if stack.item().id(host) != "minecraft:bone_meal" {
            return None;
        }
        let player = host.player(click.player)?;
        let level = player.level(host)?;
        if state_prop(host, event.state, "grown").as_deref() == Some("true") {
            return None;
        }
        set_grown(host, level, click.pos, true);
        consume_held(host, click.player, click.hand);
        Some(InteractionResult::Success)
    }
}

#[derive(Default)]
pub struct CropPart;

#[mod_api::horizon_part]
impl BlockPart for CropPart {
    fn random_tick(&self, level: &mut dyn LevelWriteHost, event: &mut RandomTickEvent) -> Flow {
        let age = level.state_property(event.state, "age").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
        if age < 7 && next_seed() % 5 == 0 {
            if let Some(state) = level.block_state_id(&format!("the_sift:sculkflower_crop[age={}]", age + 1)) {
                let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
                let _ = level.set_block([event.pos.x, event.pos.y, event.pos.z], state, flags);
            }
        }
        Flow::Continue
    }

    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let age = state_prop(host, event.state, "age").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
        if age < 7 {
            return None;
        }
        let player = host.player(click.player)?;
        let level = player.level(host)?;
        if let Some(state) = host.block_state_id("the_sift:sculkflower_crop[age=0]") {
            let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
            let _ = level.set_block(host, click.pos, state, flags);
        }
        let at = [click.pos[0] as f64 + 0.5, click.pos[1] as f64 + 0.3, click.pos[2] as f64 + 0.5];
        for (id, count) in [("the_sift:sculkflower", 1u32), ("the_sift:sculkflower_seeds", 1 + (next_seed() % 3) as u32)] {
            if let Some(key) = host.item_key(&Identifier::parse(id).ok()?) {
                if let Some(stack) = ItemStack::new(key, count) {
                    let _ = level.spawn_item(host, at[0], at[1], at[2], stack, 0);
                }
            }
        }
        Some(InteractionResult::Success)
    }

    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let stack = click.stack?;
        if stack.item().id(host) != "minecraft:bone_meal" {
            return None;
        }
        let player = host.player(click.player)?;
        let level = player.level(host)?;
        let age = state_prop(host, event.state, "age").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
        if age >= 7 {
            return None;
        }
        let next_age = (age + 2 + (next_seed() % 4) as u32).min(7);
        if let Some(state) = host.block_state_id(&format!("the_sift:sculkflower_crop[age={next_age}]")) {
            let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
            let _ = level.set_block(host, click.pos, state, flags);
        }
        consume_held(host, click.player, click.hand);
        Some(InteractionResult::Success)
    }
}

fn grow_tree(level: &mut dyn LevelWriteHost, pos: [i32; 3], log_id: &str, leaves_id: &str) {
    let Some(log) = level.block_state_id(log_id) else { return };
    let Some(leaves) = level.block_state_id(leaves_id) else { return };
    let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
    let h = 5 + (next_seed() % 3) as i32;
    for y in 0..h {
        let p = [pos[0], pos[1] + y, pos[2]];
        let _ = level.set_block(p, log, flags);
    }
    for dy in -2..=2 {
        let r = if dy >= 1 { 2 } else if dy == 0 { 3 } else { 2 };
        for dx in -r..=r {
            for dz in -r..=r {
                if dx * dx + dz * dz > r * r + 1 { continue; }
                let p = [pos[0] + dx, pos[1] + h - 1 + dy, pos[2] + dz];
                let Some(cur) = level.block_state(p) else { continue };
                let Some(s) = level.state_string(cur) else { continue };
                if matches!(id_of(&s), "minecraft:air" | "minecraft:cave_air" | "the_sift:overgrown_willow_sapling" | "the_sift:ash_willow_sapling") {
                    let _ = level.set_block(p, leaves, flags);
                }
            }
        }
    }
}

pub struct SaplingPart {
    pub log: &'static str,
    pub leaves: &'static str,
}

#[mod_api::horizon_part]
impl BlockPart for SaplingPart {
    fn random_tick(&self, level: &mut dyn LevelWriteHost, event: &mut RandomTickEvent) -> Flow {
        if next_seed() % 7 == 0 {
            grow_tree(level, [event.pos.x, event.pos.y, event.pos.z], self.log, self.leaves);
        }
        Flow::Continue
    }

    fn use_item_on(&self, host: &mut dyn ServerHost, event: &mut UseItemOnEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let stack = click.stack?;
        if stack.item().id(host) != "minecraft:bone_meal" {
            return None;
        }
        let player = host.player(click.player)?;
        let level = player.level(host)?;
        grow_tree_level(host, level, click.pos, self.log, self.leaves);
        consume_held(host, click.player, click.hand);
        Some(InteractionResult::Success)
    }
}

fn grow_tree_level(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], log_id: &str, leaves_id: &str) {
    let Some(log) = host.block_state_id(log_id) else { return };
    let Some(leaves) = host.block_state_id(leaves_id) else { return };
    let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
    let h = 5 + (next_seed() % 3) as i32;
    for y in 0..h {
        let _ = level.set_block(host, [pos[0], pos[1] + y, pos[2]], log, flags);
    }
    for dy in -2..=2 {
        let r = if dy == 0 { 3 } else { 2 };
        for dx in -r..=r {
            for dz in -r..=r {
                if dx * dx + dz * dz > r * r + 1 { continue; }
                let p = [pos[0] + dx, pos[1] + h - 1 + dy, pos[2] + dz];
                if state_name(level, host, p).as_deref() == Some("minecraft:air") {
                    let _ = level.set_block(host, p, leaves, flags);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Monarch ritual: sculkflower on the royal pedestal
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct SculkflowerPart;

#[mod_api::horizon_part]
impl BlockPart for SculkflowerPart {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        let pos = event.pos;
        let level = event.level;
        let below = [pos[0], pos[1] - 1, pos[2]];
        let below2 = [pos[0], pos[1] - 2, pos[2]];
        let base = [pos[0], pos[1] - 3, pos[2]];
        if state_name(level, host, below).as_deref() != Some("the_sift:royal_sculk")
            || state_name(level, host, below2).as_deref() != Some("the_sift:soulshale_totem")
            || state_name(level, host, base).as_deref() != Some("the_sift:soul_block")
        {
            return;
        }
        // The ring of source ichor is optional in the port (fluid lookup is engine-side).
        let Some(monarch) = level.spawn_mob(host, "the_sift:monarch", [base[0] as f64 + 0.5, base[1] as f64 + 0.05, base[2] as f64 + 0.5], SpawnReason::MobSummoned) else {
            return;
        };
        let _ = monarch;
        let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
        if let Some(air) = host.block_state_id("minecraft:air") {
            for y in 0..=3 {
                let _ = level.set_block(host, [base[0], base[1] + y, base[2]], air, flags);
            }
        }
        let _ = level.play_sound(host, "the_sift:block.royal_sculk.activate", [base[0] as f64 + 0.5, base[1] as f64 + 0.5, base[2] as f64 + 0.5], SoundSource::Blocks, 1.0, 0.8);
    }
}

#[derive(Default)]
pub struct RoyalSculkPart;

#[mod_api::horizon_part]
impl BlockPart for RoyalSculkPart {
    fn use_without_item(&self, host: &mut dyn ServerHost, event: &mut UseWithoutItemEvent<'_>) -> Option<InteractionResult> {
        let click = event.click;
        let player = host.player(click.player)?;
        let level = player.level(host)?;
        let active = state_prop(host, event.state, "active").unwrap_or_else(|| "false".to_owned());
        let next = if active == "true" { "false" } else { "true" };
        let _ = host.set_block_property(click.pos, "active", next);
        let sound = if next == "true" { "the_sift:block.royal_sculk.activate" } else { "the_sift:block.royal_sculk.deactivate" };
        let at = [click.pos[0] as f64 + 0.5, click.pos[1] as f64 + 0.7, click.pos[2] as f64 + 0.5];
        let _ = level.play_sound(host, sound, at, SoundSource::Blocks, 0.9, 1.0);
        Some(InteractionResult::Success)
    }
}

// ---------------------------------------------------------------------------
// Portal frame blocks and the Sift Rift item
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct FramePart;

#[mod_api::horizon_part]
impl BlockPart for FramePart {
    fn set_placed_by(&self, host: &mut dyn ServerHost, event: &mut SetPlacedByEvent<'_>) {
        let _ = world::try_ignite_at(host, event.level, event.pos);
    }

    fn on_destroyed_by_player(&self, host: &mut dyn ServerHost, event: &mut OnDestroyedByPlayerEvent<'_>) -> Option<bool> {
        let Some(player) = host.player(event.player) else { return None };
        let level = player.level(host)?;
        let _ = world::try_close_at(host, level, event.pos);
        None
    }
}

#[derive(Clone)]
pub struct SiftRiftPart;

#[mod_api::horizon_part]
impl ItemPart for SiftRiftPart {
    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = host.player(event.player)?;
        let level = player.level(host)?;
        if world::try_ignite_at(host, level, event.pos) {
            return Some(InteractionResult::SuccessServer);
        }
        // Fallback used by the previous port: place a single frame-free portal block
        // beside the clicked face when the player is not building a reinforced-deepslate frame.
        let [px, py, pz] = event.pos;
        let [fx, fy, fz] = event.face;
        let at = [px + fx, py + fy, pz + fz];
        if state_name(level, host, at).as_deref() == Some("minecraft:air") {
            if let Some(state) = host.block_state_id("the_sift:sift_portal[axis=x,active=true]") {
                let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
                let _ = level.set_block(host, at, state, flags);
                return Some(InteractionResult::SuccessServer);
            }
        }
        None
    }
}

// ---------------------------------------------------------------------------
// Special items
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct IchorBottlePart;

#[mod_api::horizon_part]
impl ItemPart for IchorBottlePart {
    fn use_item(&self, host: HostSide<'_>, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = host.player(event.player)?;
        let entity = player.entity();
        let living = host.living(entity)?;
        // Ichor bottle restores health and grants regeneration + absorption.
        if let Some(key) = host.effect_key("minecraft:regeneration") {
            let _ = living.add_effect(host, &ActiveEffect::new(key, 100, 0, true, false, true));
        }
        if let Some(key) = host.effect_key("minecraft:absorption") {
            let _ = living.add_effect(host, &ActiveEffect::new(key, 1200, 0, true, false, true));
        }
        if let Some(key) = host.effect_key("minecraft:instant_health") {
            let _ = living.add_effect(host, &ActiveEffect::new(key, 1, 1, true, false, true));
        }
        replace_held_or_consume(host, event.player, event.hand);
        Some(InteractionResult::Success)
    }
}

fn replace_held_or_consume(host: &mut dyn ServerHost, player: u128, hand: Hand) {
    let place = ItemPlace::PlayerHand { player, hand };
    let Some(stack) = place.stack(host) else { return };
    if stack.count() <= 1 {
        if let Some(key) = host.item_key(&Identifier::parse("minecraft:glass_bottle").unwrap_or_else(|_| Identifier::parse("minecraft:air").unwrap())) {
            if let Some(glass) = ItemStack::new(key, 1) {
                let resource = ItemResource::of(&glass);
                let _ = host.transaction(|host, tx| Ok::<u32, ()>(place.exchange(host, tx, &resource, 1)));
            }
        }
    } else {
        consume_held(host, player, hand);
    }
}

#[derive(Default)]
pub struct IchorSnowballPart;

#[mod_api::horizon_part]
impl ItemPart for IchorSnowballPart {
    fn use_item(&self, host: HostSide<'_>, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = host.player(event.player)?;
        let entity = player.entity();
        let level = player.level(host)?;
        let Some(living) = host.living(entity) else { return None };
        let Ok(kind) = Identifier::parse("minecraft:snowball") else { return None };
        let stack = event.stack.clone();
        let _ = level;
        let _ = host.spawn_projectile_from_rotation(living, &kind, &stack, 0.2, 1.5, 1.0);
        consume_held(host, event.player, event.hand);
        Some(InteractionResult::Success)
    }
}

#[derive(Default)]
pub struct PollinatorDroolPart;

#[mod_api::horizon_part]
impl ItemPart for PollinatorDroolPart {
    fn use_item(&self, host: HostSide<'_>, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = host.player(event.player)?;
        let entity = player.entity();
        let level = player.level(host)?;
        let Some(living) = host.living(entity) else { return None };
        let Ok(kind) = Identifier::parse("minecraft:arrow") else { return None };
        let stack = event.stack.clone();
        let _ = host.spawn_projectile_from_rotation(living, &kind, &stack, 0.3, 0.9, 2.0);
        let pos = entity.position(host).unwrap_or([0.0, 0.0, 0.0]);
        let _ = level.play_sound(host, "the_sift:entity.pollinator.shoot", pos, SoundSource::Players, 0.7, 1.0);
        consume_held(host, event.player, event.hand);
        Some(InteractionResult::Success)
    }
}

/// Seeds, berries and saplings: place the mod's own block instead of the vanilla
/// template block their item template points at.
pub struct PlaceBlockPart {
    pub block: &'static str,
    pub state: &'static str,
}

#[mod_api::horizon_part]
impl ItemPart for PlaceBlockPart {
    fn use_on(&self, host: HostSide<'_>, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let player = host.player(event.player)?;
        let level = player.level(host)?;
        let [x, y, z] = event.pos;
        let [fx, fy, fz] = event.face;
        let at = [x + fx, y + fy, z + fz];
        let Some(cur) = level.block_state(host, at) else { return None };
        let cur_s = host.block_state_string(cur)?;
        if !matches!(id_of(&cur_s), "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air" | "minecraft:short_grass" | "minecraft:fern") {
            return None;
        }
        let Some(state) = host.block_state_id(self.state) else { return None };
        let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
        if level.set_block(host, at, state, flags).is_err() {
            return None;
        }
        consume_held(host, event.player, event.hand);
        Some(InteractionResult::SuccessServer)
    }
}

// ---------------------------------------------------------------------------
// Song / music helpers
// ---------------------------------------------------------------------------

pub fn register_client_or_common() {}

pub fn boss_volley_offsets() -> [[f32; 2]; 5] {
    [[0.0, 0.0], [-8.0, 0.0], [8.0, 0.0], [-4.0, 4.0], [4.0, -4.0]]
}
