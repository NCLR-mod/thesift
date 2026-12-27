//! Worldgen support for The Sift: built-in chunk decoration that stands in for
//! the pack's custom `the_sift:*` features, plus the `sculkers_lair` structure
//! type, generated from code.

use mod_api::*;
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

use crate::id_part;
use crate::world::SIFT;

// ---------------------------------------------------------------------------
// deterministic RNG
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1) ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }
    fn range(&mut self, lo: i32, hi: i32) -> i32 {
        if hi <= lo {
            return lo;
        }
        lo + (self.next_u32() % (hi - lo + 1) as u32) as i32
    }
    fn chance(&mut self, n: u32) -> bool {
        self.next_u32() % n == 0
    }
}

fn hash3(x: i32, y: i32, z: i32, seed: i64) -> u64 {
    let mut h = seed as u64;
    h = h.wrapping_mul(0x9E37_79B9_85EB_CA87);
    h ^= (x as i64 as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h = h.rotate_left(23);
    h ^= (y as i64 as u64).wrapping_mul(0x1656_67B1_9E37_79F9);
    h = h.rotate_left(17);
    h ^= (z as i64 as u64).wrapping_mul(0x27D4_EB2F_1656_67C5);
    h ^= h >> 29;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^ (h >> 32)
}

// ---------------------------------------------------------------------------
// pending chunk decoration
// ---------------------------------------------------------------------------

static PENDING: OnceLock<Mutex<VecDeque<[i32; 2]>>> = OnceLock::new();

fn pending() -> &'static Mutex<VecDeque<[i32; 2]>> {
    PENDING.get_or_init(Default::default)
}

pub fn on_chunk_load(event: &ChunkLoadEvent<'_>) {
    if event.dimension != SIFT || !event.new {
        return;
    }
    let mut q = pending().lock().unwrap_or_else(|e| e.into_inner());
    if q.len() < 512 && !q.contains(&event.chunk) {
        q.push_back(event.chunk);
    }
}

pub fn clear() {
    pending().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

pub fn tick_pending(host: &mut dyn ServerHost) {
    let Some(level) = host.level(SIFT) else { return };
    for _ in 0..2 {
        let next = {
            let mut q = pending().lock().unwrap_or_else(|e| e.into_inner());
            let Some(&chunk) = q.front() else { return };
            if !level.is_loaded(host, [chunk[0] * 16 + 8, 96, chunk[1] * 16 + 8]) {
                return;
            }
            q.pop_front();
            chunk
        };
        decorate_chunk(host, level, next[0], next[1]);
    }
}

fn is_air_name(name: &str) -> bool {
    matches!(id_part(name), "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air")
}

fn is_replaceable_plant(name: &str) -> bool {
    let id = id_part(name);
    id == "minecraft:short_grass"
        || id == "minecraft:tall_grass"
        || id == "minecraft:fern"
        || id == "minecraft:dead_bush"
        || id == "minecraft:snow"
        || id.starts_with("the_sift:sculkflower")
        || id.contains("bloom")
        || id.contains("plant")
        || id.contains("fronds")
        || id.contains("stalks")
}

fn is_soil(name: &str) -> bool {
    let id = id_part(name);
    !matches!(id, "minecraft:water" | "minecraft:lava")
        && !id.contains("leaves")
        && !id.contains("foliage")
        && !id.contains("log")
        && !id.contains("wood")
        && !is_air_name(id)
        && !is_replaceable_plant(id)
}

fn top_solid(host: &dyn ServerHost, level: LevelRef, x: i32, z: i32) -> Option<(i32, String)> {
    let (bottom, height) = level.height(host)?;
    let top = (bottom + height - 1).min(240);
    let mut y = top;
    let mut air_seen = 0;
    while y > bottom + 2 {
        let state = level.block_state(host, [x, y, z])?;
        let name = host.block_state_string(state)?;
        if is_air_name(&name) {
            air_seen += 1;
            if air_seen > 48 {
                return None;
            }
            y -= 1;
            continue;
        }
        if id_part(&name) == "minecraft:water" {
            return None;
        }
        if is_replaceable_plant(&name) {
            y -= 1;
            continue;
        }
        if is_soil(&name) {
            return Some((y, name));
        }
        return None;
    }
    None
}

fn set_named(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], name: &str) -> bool {
    let Some(state) = host.block_state_id(name) else { return false };
    let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
    level.set_block(host, pos, state, flags).is_ok()
}

fn clear_if_air(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], name: &str) -> bool {
    let Some(state) = level.block_state(host, pos) else { return false };
    let Some(cur) = host.block_state_string(state) else { return false };
    if !is_air_name(&cur) {
        return false;
    }
    set_named(host, level, pos, name)
}

fn place_if_air(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3], name: &str) {
    if clear_if_air(host, level, pos, name) {}
}

fn decorate_chunk(host: &mut dyn ServerHost, level: LevelRef, cx: i32, cz: i32) {
    let base_seed = hash3(cx, cz, 0x51F7, 0x5EED_0F_51F7);
    let mut rng = Rng::new(base_seed);
    let x0 = cx * 16;
    let z0 = cz * 16;

    // 1. Willow trees (ash or overgrown) — stand-in for ash_willow_tree /
    //    overgrown_willow_tree / cave_willow.
    if rng.chance(6) {
        let x = x0 + rng.range(4, 11);
        let z = z0 + rng.range(4, 11);
        if let Some((y, soil)) = top_solid(host, level, x, z) {
            let overgrown = rng.chance(2);
            let (log, foliage) = if overgrown {
                ("the_sift:overgrown_willow_log", "the_sift:overgrown_willow_foliage")
            } else {
                ("the_sift:ash_willow_log", "the_sift:ash_willow_foliage")
            };
            build_willow(host, level, [x, y + 1, z], log, foliage, &mut rng);
            let _ = soil;
        }
    }

    // 2. Monuments: bare/lush monoliths, soulshale_tower, soulshale_shelter.
    if rng.chance(9) {
        let x = x0 + rng.range(4, 11);
        let z = z0 + rng.range(4, 11);
        if let Some((y, _)) = top_solid(host, level, x, z) {
            let kind = rng.range(0, 3);
            match kind {
                0 => build_monolith(host, level, [x, y + 1, z], false, &mut rng),
                1 => build_monolith(host, level, [x, y + 1, z], true, &mut rng),
                2 => build_tower(host, level, [x, y + 1, z], &mut rng),
                _ => build_shelter(host, level, [x, y + 1, z]),
            }
        }
    }

    // 3. Surface sculk regions and dry sculk spikes.
    if rng.chance(7) {
        let x = x0 + rng.range(4, 11);
        let z = z0 + rng.range(4, 11);
        if let Some((y, _)) = top_solid(host, level, x, z) {
            build_sculk_patch(host, level, [x, y, z], &mut rng);
        }
    }

    // 4. Ichor lake / terraces / spring (small surface pool).
    if rng.chance(9) {
        let x = x0 + rng.range(5, 10);
        let z = z0 + rng.range(5, 10);
        if let Some((y, _)) = top_solid(host, level, x, z) {
            build_ichor_pool(host, level, [x, y, z], &mut rng);
        }
    }

    // 5. Organic rib fossil arch.
    if rng.chance(14) {
        let x = x0 + rng.range(4, 11);
        let z = z0 + rng.range(4, 11);
        if let Some((y, _)) = top_solid(host, level, x, z) {
            build_ribs(host, level, [x, y + 1, z]);
        }
    }

    // 6. Flower / saucer blossom / coral / siftslate plant patches.
    let patches = 1 + rng.range(0, 2);
    for _ in 0..patches {
        let cx = x0 + rng.range(1, 14);
        let cz = z0 + rng.range(1, 14);
        scatter_plants(host, level, cx, cz, &mut rng);
    }

    // 7. Occasional opening into a cave: a narrow sinkhole shaft.
    if rng.chance(18) {
        let x = x0 + rng.range(4, 11);
        let z = z0 + rng.range(4, 11);
        if let Some((y, _)) = top_solid(host, level, x, z) {
            let depth = rng.range(6, 12);
            for dy in 1..=depth {
                set_named(host, level, [x, y - dy, z], "minecraft:air");
                set_named(host, level, [x + 1, y - dy, z], "minecraft:cave_air");
                if dy > 3 && dy % 3 == 0 {
                    set_named(host, level, [x, y - dy, z], "minecraft:cave_air");
                }
            }
        }
    }
}

fn build_willow(
    host: &mut dyn ServerHost,
    level: LevelRef,
    base: [i32; 3],
    log: &str,
    foliage: &str,
    rng: &mut Rng,
) {
    let trunk = rng.range(4, 6);
    for dy in 0..trunk {
        set_named(host, level, [base[0], base[1] + dy, base[2]], log);
    }
    let crown_y = base[1] + trunk;
    for dy in -1..=2 {
        let radius = match dy {
            -1 => 3,
            0 | 1 => 3,
            _ => 2,
        };
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                if dx * dx + dz * dz > radius * radius + 1 {
                    continue;
                }
                if dx == 0 && dz == 0 && dy <= 0 {
                    continue;
                }
                if hash3(base[0] + dx, crown_y + dy, base[2] + dz, 0x77) % 7 == 0 {
                    continue;
                }
                place_if_air(host, level, [base[0] + dx, crown_y + dy, base[2] + dz], foliage);
            }
        }
    }
    // Drooping vines.
    for _ in 0..3 {
        let dx = rng.range(-2, 2);
        let dz = rng.range(-2, 2);
        let drop = rng.range(1, 3);
        for dy in 0..drop {
            place_if_air(host, level, [base[0] + dx, crown_y - 2 - dy, base[2] + dz], foliage);
        }
    }
}

fn build_monolith(host: &mut dyn ServerHost, level: LevelRef, base: [i32; 3], lush: bool, rng: &mut Rng) {
    let height = rng.range(6, 10);
    for dy in 0..height {
        for dx in 0..=1 {
            for dz in 0..=1 {
                let name = if lush && dy < 2 { "the_sift:reinforced_siftslate" } else { "the_sift:siftslate" };
                set_named(host, level, [base[0] + dx, base[1] + dy, base[2] + dz], name);
            }
        }
    }
    set_named(host, level, [base[0], base[1] + height, base[2]], "the_sift:sonorous_deepslate");
    set_named(host, level, [base[0] + 1, base[1] + height, base[2] + 1], "the_sift:sonorous_deepslate");
    if lush {
        for dy in 1..height.saturating_sub(1) {
            place_if_air(host, level, [base[0] - 1, base[1] + dy, base[2]], "the_sift:overgrown_fronds");
            place_if_air(host, level, [base[0] + 2, base[1] + dy, base[2] + 1], "the_sift:overgrown_stalks");
        }
    }
}

fn build_tower(host: &mut dyn ServerHost, level: LevelRef, base: [i32; 3], rng: &mut Rng) {
    let height = rng.range(8, 12);
    for dy in 0..height {
        for dx in -2i32..=2 {
            for dz in -2i32..=2 {
                let edge = dx.abs() == 2 || dz.abs() == 2;
                let corner = dx.abs() == 2 && dz.abs() == 2;
                if !edge || (corner && dy % 3 == 2) {
                    continue;
                }
                let name = if dy % 3 == 0 { "the_sift:soulshale_bricks" } else { "the_sift:soulshale" };
                set_named(host, level, [base[0] + dx, base[1] + dy, base[2] + dz], name);
            }
        }
    }
    // Flooring and battlements.
    for dx in -2i32..=2 {
        for dz in -2i32..=2 {
            if dx.abs() == 2 || dz.abs() == 2 {
                set_named(host, level, [base[0] + dx, base[1], base[2] + dz], "the_sift:soulshale_bricks");
            }
            if (dx + dz).rem_euclid(2) == 0 {
                set_named(host, level, [base[0] + dx, base[1] + height, base[2] + dz], "the_sift:soulshale");
            }
        }
    }
    set_named(host, level, [base[0], base[1] + 1, base[2]], "the_sift:soulshale_totem");
    set_named(host, level, [base[0], base[1] + 4, base[2]], "the_sift:royal_sculk");
}

fn build_shelter(host: &mut dyn ServerHost, level: LevelRef, base: [i32; 3]) {
    // 5x5x4 soulshale ruin with a doorway.
    for dx in -2i32..=2 {
        for dz in -2i32..=2 {
            set_named(host, level, [base[0] + dx, base[1], base[2] + dz], "the_sift:siftslate");
            let edge = dx.abs() == 2 || dz.abs() == 2;
            if edge {
                for dy in 1..=4 {
                    let door = dx == 0 && dz == 2 && dy <= 2;
                    if !door {
                        let name = if dy == 4 || (dx + dz) % 2 == 0 {
                            "the_sift:soulshale_bricks"
                        } else {
                            "the_sift:soulshale"
                        };
                        set_named(host, level, [base[0] + dx, base[1] + dy, base[2] + dz], name);
                    }
                }
            }
        }
    }
    // Roof.
    for dx in -2i32..=2 {
        for dz in -2i32..=2 {
            set_named(host, level, [base[0] + dx, base[1] + 5, base[2] + dz], "the_sift:soulshale_slab");
        }
    }
    set_named(host, level, [base[0], base[1] + 1, base[2]], "the_sift:ichor_cauldron");
}

fn build_sculk_patch(host: &mut dyn ServerHost, level: LevelRef, center: [i32; 3], rng: &mut Rng) {
    let radius = rng.range(2, 4);
    let variant = rng.range(0, 2);
    let floor = match variant {
        0 => "minecraft:sculk",
        1 => "the_sift:healthy_sculk",
        _ => "the_sift:dry_healthy_sculk",
    };
    for dx in -radius..=radius {
        for dz in -radius..=radius {
            if dx * dx + dz * dz > radius * radius + 1 {
                continue;
            }
            let x = center[0] + dx;
            let z = center[2] + dz;
            let Some((y, _)) = top_solid(host, level, x, z) else { continue };
            set_named(host, level, [x, y, z], floor);
            let roll = rng.range(0, 9);
            let top = [x, y + 1, z];
            match roll {
                0 => {
                    set_named(host, level, top, "the_sift:royal_sculk");
                }
                1 | 2 => {
                    place_if_air(host, level, top, "the_sift:healthy_sculk_sprouts");
                }
                3 => {
                    place_if_air(host, level, top, "the_sift:healthy_sculk_pores");
                }
                4 => {
                    place_if_air(host, level, top, "the_sift:dry_healthy_sculk_sprouts");
                }
                5 => {
                    place_if_air(host, level, top, "minecraft:sculk_vein");
                }
                6 => {
                    // Dry sculk spike: a short pillar.
                    let spike = rng.range(1, 3);
                    for dy in 0..spike {
                        set_named(host, level, [x, y + 1 + dy, z], "the_sift:dry_healthy_sculk_growth");
                    }
                }
                _ => {}
            }
        }
    }
}

fn build_ichor_pool(host: &mut dyn ServerHost, level: LevelRef, center: [i32; 3], rng: &mut Rng) {
    let radius = rng.range(1, 3);
    for dx in -radius..=radius {
        for dz in -radius..=radius {
            if dx * dx + dz * dz > radius * radius + 1 {
                continue;
            }
            let x = center[0] + dx;
            let z = center[2] + dz;
            let Some((y, _)) = top_solid(host, level, x, z) else { continue };
            // Rim of siftslate, floor lowered one block, fluid in the middle.
            if dx * dx + dz * dz >= radius * radius {
                set_named(host, level, [x, y, z], "the_sift:siftslate");
            } else {
                set_named(host, level, [x, y, z], "the_sift:siftslate");
                if !set_named(host, level, [x, y, z], "the_sift:ichor") {
                    set_named(host, level, [x, y, z], "minecraft:water");
                }
            }
        }
    }
    let _ = rng;
}

fn build_ribs(host: &mut dyn ServerHost, level: LevelRef, base: [i32; 3]) {
    // A sequence of bone ribs curving over a central spine.
    for i in 0..5 {
        let z = base[2] + i - 2;
        let Some((y, _)) = top_solid(host, level, base[0], z) else { continue };
        let height = 4 - (i - 2).abs();
        for side in [-1i32, 1] {
            for dy in 0..=height {
                let x = base[0] + side * (dy / 2 + 1);
                set_named(host, level, [x, y + 1 + dy, z], "minecraft:bone_block");
            }
        }
        set_named(host, level, [base[0], y + 1 + height, z], "minecraft:bone_block");
    }
    set_named(host, level, [base[0], base[1], base[2]], "minecraft:bone_block");
}

fn scatter_plants(host: &mut dyn ServerHost, level: LevelRef, cx: i32, cz: i32, rng: &mut Rng) {
    let pool: &[&str] = match rng.range(0, 3) {
        0 => &[
            "the_sift:whisperbloom",
            "the_sift:sunburst_plant",
            "the_sift:grim_bush",
            "the_sift:sculkflower",
            "the_sift:siftslate_stalks",
            "the_sift:siftslate_growth",
        ],
        1 => &[
            "the_sift:blue_saucer_bloom",
            "the_sift:green_saucer_bloom",
            "the_sift:bright_coral_bush",
            "the_sift:coral_bush",
            "the_sift:coral_growth",
            "the_sift:bright_coral_growth",
        ],
        _ => &[
            "the_sift:overgrown_fronds",
            "the_sift:overgrown_stalks",
            "the_sift:overgrown_chard",
            "the_sift:blubby_berries_bush",
            "the_sift:healthy_sculk_sprouts",
            "the_sift:soulshale_growth",
        ],
    };
    let count = rng.range(4, 10);
    for _ in 0..count {
        let x = cx + rng.range(-3, 3);
        let z = cz + rng.range(-3, 3);
        let Some((y, soil)) = top_solid(host, level, x, z) else { continue };
        if !is_soil(&soil) {
            continue;
        }
        let name = pool[rng.range(0, pool.len() as i32 - 1) as usize];
        place_if_air(host, level, [x, y + 1, z], name);
    }
}

// The sculkers_lair structure type now lives in `lair.rs` (embedded NBT templates).
pub fn register(r: &mut dyn Registrar) {
    crate::lair::register(r);
}
