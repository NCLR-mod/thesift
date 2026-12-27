//! Sift world systems: the Sift dimension, its three tides, weather/time,
//! sleep rules and the reinforced-deepslate portal system.

use mod_api::*;
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

pub const SIFT: &str = "the_sift:the_sift";
pub const OVERWORLD: &str = "minecraft:overworld";
pub const TIDE_TICKS: i64 = 8400;
pub const PERIOD_TICKS: i64 = 25200;
pub const TRANSITION_TICKS: i64 = 60;

type Range = (f32, f32);
const BIOMES: &[(&str, Range, Range, Range, Range, Range, Range)] = &[
    ("the_sift:sift_wastes", (-1.0, 0.1), (-1.0, -0.2), (-1.0, 0.64), (-1.0, 1.0), (-1.0, 0.0), (-1.0, 1.0)),
    ("the_sift:overgrown_clearing", (-1.0, 1.0), (0.2, 1.0), (-1.0, 0.64), (-1.0, 1.0), (-1.0, 0.0), (-1.0, 0.18)),
    ("the_sift:overgrown_forest", (-1.0, 1.0), (0.2, 1.0), (-1.0, 0.64), (-1.0, 1.0), (-1.0, 0.0), (0.18, 1.0)),
    ("the_sift:ichor_snowy_peaks", (-1.0, 1.0), (-1.0, 1.0), (0.64, 1.0), (-1.0, 1.0), (-1.0, 0.0), (-1.0, 1.0)),
    ("the_sift:corrupted_sift", (-1.0, 1.0), (-1.0, 1.0), (0.6, 1.0), (-1.0, 1.0), (0.0, 1.0), (-1.0, 1.0)),
    ("the_sift:siftslate_caves", (-1.0, -0.18), (-1.0, 1.0), (-1.0, 0.6), (-1.0, 1.0), (0.0, 1.0), (-1.0, 1.0)),
    ("the_sift:soulshale_caves", (-0.18, 0.22), (-1.0, 1.0), (-1.0, 0.6), (-1.0, 1.0), (0.0, 1.0), (-1.0, 1.0)),
    ("the_sift:overgrown_caves", (0.22, 1.0), (-1.0, 1.0), (-1.0, 0.6), (-1.0, 1.0), (0.0, 1.0), (-1.0, 1.0)),
    ("the_sift:coral_meadow", (-1.0, 1.0), (-0.2, 0.2), (-1.0, 0.64), (-1.0, 1.0), (-1.0, 0.0), (-1.0, 0.18)),
    ("the_sift:coral_forest", (-1.0, 1.0), (-0.2, 0.2), (-1.0, 0.64), (-1.0, 1.0), (-1.0, 0.0), (0.18, 1.0)),
    ("the_sift:organic_desert", (0.1, 1.0), (-1.0, -0.2), (-1.0, 0.64), (-1.0, 1.0), (-1.0, 0.0), (-1.0, 1.0)),
];

pub fn dimension_settings() -> DimensionSettings {
    let mut biome_points = Vec::with_capacity(BIOMES.len());
    for &(biome, temperature, humidity, continentalness, erosion, depth, weirdness) in BIOMES {
        biome_points.push(BiomePoint {
            biome: biome.to_owned(),
            temperature,
            humidity,
            continentalness,
            erosion,
            depth,
            weirdness,
            offset: 0.0,
        });
    }
    let mut s = DimensionSettings {
        min_y: 0,
        height: 256,
        logical_height: 256,
        has_skylight: true,
        has_ceiling: false,
        generator: "minecraft:noise".to_owned(),
        noise_settings: "the_sift:the_sift".to_owned(),
        biome: "the_sift:sift_wastes".to_owned(),
        biome_source: BiomeSourceKind::Points,
        biome_points,
        coordinate_scale: 1.0,
        ambient_light: 0.0,
        sky_color: Some("#ffffff".to_owned()),
        fog_color: Some("#ffffff".to_owned()),
        sky_light_color: Some("#ffffff".to_owned()),
        ambient_light_color: Some("#0a0a0a".to_owned()),
        cloud_color: Some("#ffffffff".to_owned()),
        cloud_height: Some(270.0),
        sky_light_factor: Some(1.0),
        bed_can_sleep: "when_dark".to_owned(),
        bed_can_set_spawn: "always".to_owned(),
        ..DimensionSettings::default()
    };
    s.nether_portal_spawns_piglin = false;
    s
}

pub fn register(r: &mut dyn Registrar) {
    r.register_dimension(SIFT, dimension_settings());
}

// ---------------------------------------------------------------------------
// tides
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tide {
    Thrive,
    Flow,
    Endure,
}

impl Tide {
    pub fn name(self) -> &'static str {
        match self {
            Tide::Thrive => "thrive",
            Tide::Flow => "flow",
            Tide::Endure => "endure",
        }
    }
}

pub fn tide(ticks: i64) -> Tide {
    match ticks.rem_euclid(PERIOD_TICKS) / TIDE_TICKS {
        0 => Tide::Thrive,
        1 => Tide::Flow,
        _ => Tide::Endure,
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn blend(ticks: i64, phase: i64) -> f32 {
    let tick = ticks.rem_euclid(PERIOD_TICKS);
    let current = tick / TIDE_TICKS;
    let local = tick % TIDE_TICKS;
    let t = smooth((local - (TIDE_TICKS - TRANSITION_TICKS)) as f32 / TRANSITION_TICKS as f32);
    let a = if current == phase { 1.0 - t } else { 0.0 };
    let b = if (current + 1) % 3 == phase { t } else { 0.0 };
    a + b
}

pub fn thrive_blend(ticks: i64) -> f32 { blend(ticks, 0) }
pub fn flow_blend(ticks: i64) -> f32 { blend(ticks, 1) }
pub fn night_blend(ticks: i64) -> f32 { blend(ticks, 2) }

/// The time of day the Sift sky shows: Thrive morning, Flow afternoon, Endure night.
pub fn shader_time(ticks: i64) -> i64 {
    let tick = ticks.rem_euclid(PERIOD_TICKS);
    let phase = tick / TIDE_TICKS;
    let times = [1000i64, 3000, 18000];
    let mut end = times[((phase + 1) % 3) as usize];
    let start = times[phase as usize];
    if end < start {
        end += 24000;
    }
    let t = 1.0 - blend(ticks, phase);
    ((start as f32 + (end - start) as f32 * t).round() as i64).rem_euclid(24000)
}

pub fn can_sleep(_ticks: i64, thunder: bool) -> bool {
    thunder || tide(_ticks) == Tide::Endure
}

pub fn world_ticks(host: &dyn ServerHost) -> i64 {
    host.level(OVERWORLD)
        .and_then(|level| level.game_time(host))
        .or_else(|| host.level(SIFT).and_then(|level| level.game_time(host)))
        .unwrap_or(0)
}

pub fn sift_ticks(host: &dyn ServerHost) -> i64 {
    host.level(SIFT)
        .and_then(|level| level.game_time(host))
        .unwrap_or_else(|| world_ticks(host))
}

/// `can_player_sleep`: in the Sift, beds only work during the Endure tide or a
/// thunderstorm. A clear problem from vanilla is preserved.
pub fn on_can_player_sleep(host: &mut dyn ServerHost, event: &mut CanPlayerSleepEvent<'_>) {
    let Some(player) = host.player(event.player) else { return };
    let Some(level) = player.level(host) else { return };
    let Some(dim) = level.dimension().id(host) else { return };
    if dim != SIFT {
        return;
    }
    let thunder = level.is_thundering(host).unwrap_or(false);
    let allowed = can_sleep(sift_ticks(host), thunder);
    if allowed {
        if event.problem.as_deref() == Some("not_possible_now") {
            *event.problem = None;
        }
    } else if event.problem.is_none() {
        *event.problem = Some("not_possible_now".to_owned());
    }
}

/// Whether the client is currently in the Sift dimension.
pub fn is_sift_client(host: &dyn ClientHost) -> bool {
    let Some(level) = host.client_session().client_level() else { return false };
    level.dimension().id(host).as_deref() == Some(SIFT)
}

/// The client level's game time, or 0 when no level is loaded.
pub fn client_level_ticks(host: &dyn ClientHost) -> i64 {
    let Some(level) = host.client_session().client_level() else { return 0 };
    level.game_time(host).unwrap_or(0)
}

/// The blended Sift sky colour for the current tide.
pub fn sift_palette(ticks: i64) -> [f32; 3] {
    let thrive = thrive_blend(ticks);
    let flow = flow_blend(ticks);
    let night = night_blend(ticks);
    let total = (thrive + flow + night).max(0.001);
    let colors = [
        [0.28f32, 0.66, 0.72], // Thrive: clear teal day
        [0.52f32, 0.46, 0.62], // Flow: violet-rose afternoon
        [0.05f32, 0.07, 0.16], // Endure: deep indigo night
    ];
    let mut out = [0.0f32; 3];
    for i in 0..3 {
        out[i] = (colors[0][i] * thrive + colors[1][i] * flow + colors[2][i] * night) / total;
    }
    out
}

pub fn on_sky_environment(host: &dyn ClientHost, event: &mut SkyEnvironmentEvent) {
    let Some(level) = host.client_session().client_level() else { return };
    let Some(dim) = level.dimension().id(host) else { return };
    if dim == SIFT {
        event.day_time = shader_time(event.day_time);
    }
}

pub fn on_compute_sky_color(host: &dyn ClientHost, event: &mut ComputeSkyColorEvent<'_>) {
    let Some(level) = host.client_session().client_level() else { return };
    let Some(dim) = level.dimension().id(host) else { return };
    if dim != SIFT {
        return;
    }
    let ticks = level.game_time(host).unwrap_or(0);
    let palette = sift_palette(ticks);
    for i in 0..3 {
        *event.rgb.get_mut(i).unwrap_or(&mut 0.0) = palette[i];
    }
}

// ---------------------------------------------------------------------------
// portal frames
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Frame {
    pub interior: Vec<[i32; 3]>,
    pub axis_x: bool,
    pub bottom_center: [f64; 3],
}

fn id_part(state: &str) -> &str {
    state.split(['[', '{']).next().unwrap_or(state)
}

fn name_at(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<String> {
    let state = level.block_state(host, pos)?;
    Some(id_part(&host.block_state_string(state)?).to_owned())
}

fn is_frame(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    name_at(host, level, pos).as_deref() == Some("minecraft:reinforced_deepslate")
}

fn is_clear_interior(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    let Some(id) = name_at(host, level, pos) else { return false };
    match id.as_str() {
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
        | "minecraft:sculk_vein" | "minecraft:glow_lichen" => true,
        "the_sift:sift_portal" => {
            let Some(state) = level.block_state(host, pos) else { return false };
            host.block_state_string(state).is_some_and(|s| s.contains("active=false"))
        }
        _ => false,
    }
}

fn is_open_interior(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3], closing: bool) -> bool {
    is_clear_interior(host, level, pos) || (closing && name_at(host, level, pos).as_deref() == Some(PORTAL_ID))
}

pub fn scan_frame(host: &dyn ServerHost, level: LevelRef, clicked: [i32; 3], closing: bool) -> Option<Frame> {
    scan_axis(host, level, clicked, true, closing)
        .or_else(|| scan_axis(host, level, clicked, false, closing))
}

fn scan_axis(host: &dyn ServerHost, level: LevelRef, clicked: [i32; 3], axis_x: bool, closing: bool) -> Option<Frame> {
    let (dx, dz) = if axis_x { (1, 0) } else { (0, 1) };
    let mut anchor = clicked;
    let mut steps = 0;
    while is_frame(host, level, [anchor[0], anchor[1] - 1, anchor[2]]) {
        anchor[1] -= 1;
        steps += 1;
        if steps > 23 { return None; }
    }
    steps = 0;
    while is_frame(host, level, [anchor[0] - dx, anchor[1], anchor[2] - dz]) {
        anchor[0] -= dx;
        anchor[2] -= dz;
        steps += 1;
        if steps > 23 { return None; }
    }
    let mut width = 1i32;
    while is_frame(host, level, [anchor[0] + dx * width, anchor[1], anchor[2] + dz * width]) {
        width += 1;
        if width > 23 { return None; }
    }
    let mut height = 1i32;
    while is_frame(host, level, [anchor[0], anchor[1] + height, anchor[2]]) {
        height += 1;
        if height > 23 { return None; }
    }
    if width < 3 || height < 3 {
        return None;
    }
    let mut interior = Vec::new();
    let mut has_portal = false;
    for w in 0..width {
        for h in 0..height {
            let pos = [anchor[0] + dx * w, anchor[1] + h, anchor[2] + dz * w];
            let border = w == 0 || w == width - 1 || h == 0 || h == height - 1;
            if border {
                if !is_frame(host, level, pos) {
                    return None;
                }
                continue;
            }
            if !is_open_interior(host, level, pos, closing) {
                return None;
            }
            if name_at(host, level, pos).as_deref() == Some("the_sift:sift_portal") {
                has_portal = true;
            }
            interior.push(pos);
        }
    }
    if closing && !has_portal {
        return None;
    }
    let middle = (width - 1) as f64 * 0.5;
    let bottom_center = [
        anchor[0] as f64 + 0.5 + dx as f64 * middle,
        anchor[1] as f64 + 1.0,
        anchor[2] as f64 + 0.5 + dz as f64 * middle,
    ];
    Some(Frame { interior, axis_x, bottom_center })
}

struct Growth {
    dim: String,
    positions: Vec<[i32; 3]>,
    next: usize,
    axis_x: bool,
}

static GROWTHS: OnceLock<Mutex<Vec<Growth>>> = OnceLock::new();
fn growths() -> &'static Mutex<Vec<Growth>> {
    GROWTHS.get_or_init(Default::default)
}

fn portal_state(host: &dyn ServerHost, axis_x: bool, active: bool) -> Option<BlockState> {
    host.block_state_id(&format!(
        "the_sift:sift_portal[axis={},active={}]",
        if axis_x { "x" } else { "z" },
        if active { "true" } else { "false" }
    ))
}

pub fn ignite_frame(host: &mut dyn ServerHost, level: LevelRef, frame: &Frame) {
    let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
    let Some(inactive) = portal_state(host, frame.axis_x, false) else { return };
    let mut positions = frame.interior.clone();
    // Grow from the edges to the centre.
    let cx: i32 = positions.iter().map(|p| p[0]).sum::<i32>() / positions.len().max(1) as i32;
    let cy: i32 = positions.iter().map(|p| p[1]).sum::<i32>() / positions.len().max(1) as i32;
    let cz: i32 = positions.iter().map(|p| p[2]).sum::<i32>() / positions.len().max(1) as i32;
    positions.sort_by_key(|p| std::cmp::Reverse((p[0] - cx).pow(2) + (p[1] - cy).pow(2) + (p[2] - cz).pow(2)));
    for &p in &positions {
        let _ = level.set_block(host, p, inactive, flags);
    }
    let _ = level.play_sound(host, "the_sift:block.sift_portal.trigger", frame.bottom_center, SoundSource::Blocks, 1.0, 1.0);
    let _ = level.play_sound(host, "the_sift:block.sift_portal.ambient", frame.bottom_center, SoundSource::Blocks, 0.3, 1.15);
    if let Some(dim) = level.dimension().id(host) {
        growths().lock().unwrap_or_else(|e| e.into_inner()).push(Growth {
            dim: dim.to_owned(),
            positions,
            next: 0,
            axis_x: frame.axis_x,
        });
    }
}

pub fn close_frame(host: &mut dyn ServerHost, level: LevelRef, frame: &Frame) {
    let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
    let Some(air) = host.block_state_id("minecraft:air") else { return };
    for &p in &frame.interior {
        if name_at(host, level, p).as_deref() == Some("the_sift:sift_portal") {
            let _ = level.set_block(host, p, air, flags);
        }
    }
    let _ = level.play_sound(host, "the_sift:block.sift_portal.close", frame.bottom_center, SoundSource::Blocks, 1.0, 1.0);
}

pub fn try_ignite_at(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    if !is_frame(host, level, pos) {
        return false;
    }
    let Some(frame) = scan_frame(host, level, pos, false) else { return false };
    ignite_frame(host, level, &frame);
    true
}

pub fn try_close_at(host: &mut dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    if !is_frame(host, level, pos) {
        return false;
    }
    let Some(frame) = scan_frame(host, level, pos, true) else { return false };
    close_frame(host, level, &frame);
    true
}

/// Advance the portal growth queues one block per server tick.
pub fn tick_growths(host: &mut dyn ServerHost) {
    let mut queue = growths().lock().unwrap_or_else(|e| e.into_inner());
    let mut i = 0;
    while i < queue.len() {
        if queue[i].next >= queue[i].positions.len() {
            queue.remove(i);
            continue;
        }
        let dim = queue[i].dim.clone();
        let pos = queue[i].positions[queue[i].next];
        let axis_x = queue[i].axis_x;
        queue[i].next += 1;
        let done = queue[i].next >= queue[i].positions.len();
        let Some(level) = host.level(&dim) else { queue.remove(i); continue };
        if let Some(state) = portal_state(host, axis_x, true) {
            let flags = BlockUpdateFlags::CLIENTS | BlockUpdateFlags::NEIGHBORS;
            let _ = level.set_block(host, pos, state, flags);
        }
        if done {
            let center = queue[i].positions[queue[i].positions.len().saturating_sub(1)];
            let at = [center[0] as f64 + 0.5, center[1] as f64 + 0.5, center[2] as f64 + 0.5];
            let _ = level.play_sound(host, "the_sift:block.sift_portal.ambient", at, SoundSource::Blocks, 0.3, 1.15);
            let _ = level.play_sound(host, "the_sift:block.sift_portal.open", at, SoundSource::Blocks, 4.0, 1.0);
            queue.remove(i);
        } else {
            i += 1;
        }
    }
}

pub fn clear_growths() {
    growths().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// True when `state` is an active Sift portal block.
pub fn is_active_portal(state: &str) -> bool {
    id_part(state) == "the_sift:sift_portal" && !state.contains("active=false")
}

pub fn portal_name_at(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> Option<String> {
    name_at(host, level, pos)
}

pub fn portal_active_at(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> bool {
    let Some(state) = level.block_state(host, pos) else { return false };
    let Some(s) = host.block_state_string(state) else { return false };
    is_active_portal(&s)
}

/// Collect connected portal blocks for debug/cleanup helpers.
pub fn connected_portals(host: &dyn ServerHost, level: LevelRef, start: [i32; 3]) -> Vec<[i32; 3]> {
    let mut seen = HashSet::new();
    let mut stack = vec![start];
    let mut out = Vec::new();
    while let Some(p) = stack.pop() {
        if !seen.insert(p) || out.len() > 512 {
            continue;
        }
        if name_at(host, level, p).as_deref() != Some(PORTAL_ID) {
            continue;
        }
        out.push(p);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if dx != 0 || dy != 0 || dz != 0 {
                        stack.push([p[0] + dx, p[1] + dy, p[2] + dz]);
                    }
                }
            }
        }
    }
    out
}

const PORTAL_ID: &str = "the_sift:sift_portal";
