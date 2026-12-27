//! Client-side presentation for The Sift: dimension transition screen,
//! procedural sky dome, fog tint, entity glow layers and particle keys.

use mod_api::*;
use std::sync::{Arc, Mutex, OnceLock};

use crate::world;

pub const ARRIVAL_SCREEN: &str = "the_sift:arrival";
pub const DEPARTURE_SCREEN: &str = "the_sift:departure";

const SKY_PIPELINE_ID: &str = "the_sift:sift_sky";
static SKY_PIPELINE: OnceLock<Mutex<Option<RenderPipelineRef>>> = OnceLock::new();
static P_SOUL: OnceLock<ParticleKey> = OnceLock::new();
static P_ICHOR: OnceLock<ParticleKey> = OnceLock::new();
static P_WAVE: OnceLock<ParticleKey> = OnceLock::new();
static P_END_ROD: OnceLock<ParticleKey> = OnceLock::new();
static P_HEART: OnceLock<ParticleKey> = OnceLock::new();

pub fn register_particles(r: &mut dyn Registrar) {
    let _ = P_SOUL.set(r.particle_key("the_sift:soul_fragment"));
    let _ = P_ICHOR.set(r.particle_key("the_sift:ichor_soul_surface"));
    let _ = P_WAVE.set(r.particle_key("the_sift:singer_sound_wave"));
    let _ = P_END_ROD.set(r.particle_key("minecraft:end_rod"));
    let _ = P_HEART.set(r.particle_key("minecraft:heart"));
}

/// Server-side particle used by SiftiteReturn (END_ROD trail) and the Warden
/// petting hearts. Unknown particle keys are ignored.
pub fn emit_vanilla_particle(host: &mut dyn ServerHost, level: LevelRef, which: &str, at: [f64; 3], spread: [f64; 3], speed: f64) {
    let key = match which {
        "end_rod" => &P_END_ROD,
        "heart" => &P_HEART,
        _ => return,
    };
    let Some(particle) = key.get().copied() else { return };
    let options = ParticleOptions::simple(particle);
    let _ = level.send_particles(host, &options, None, at, spread, speed, 1);
}

pub fn emit_ambient_particles(host: &mut dyn ServerHost, entity: EntityRef, kind: &str) {
    let (key, height, count) = match kind {
        "the_sift:singer" => (&P_SOUL, 1.8, 2),
        "the_sift:echo_golem" => (&P_ICHOR, 1.4, 2),
        "the_sift:monarch" => (&P_SOUL, 2.0, 1),
        _ => return,
    };
    let Some(particle) = key.get().copied() else { return };
    let (Some(level), Some(pos)) = (entity.level(host), entity.position(host)) else { return };
    let options = ParticleOptions::simple(particle);
    let _ = level.send_particles(
        host,
        &options,
        None,
        [pos[0], pos[1] + height * 0.6, pos[2]],
        [0.45, height * 0.35, 0.45],
        0.02,
        count,
    );
}

// ---------------------------------------------------------------------------
// dimension transition screen
// ---------------------------------------------------------------------------

pub fn register_transition_screens(event: &mut RegisterDimensionTransitionScreenEvent<'_>) {
    event.screens.push(DimensionTransitionScreen {
        screen: ARRIVAL_SCREEN.into(),
        transition: DimensionTransition::Incoming(world::SIFT.into()),
    });
    event.screens.push(DimensionTransitionScreen {
        screen: DEPARTURE_SCREEN.into(),
        transition: DimensionTransition::Outgoing(world::SIFT.into()),
    });
}

fn lerp_color(a: [f32; 3], b: [f32; 3], t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let r = (a[0] + (b[0] - a[0]) * t).clamp(0.0, 1.0);
    let g = (a[1] + (b[1] - a[1]) * t).clamp(0.0, 1.0);
    let bl = (a[2] + (b[2] - a[2]) * t).clamp(0.0, 1.0);
    0xFF000000 | ((r * 255.0) as u32) << 16 | ((g * 255.0) as u32) << 8 | (bl * 255.0) as u32
}

fn argb(r: f32, g: f32, b: f32, a: f32) -> u32 {
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0) as u32;
    ch(a) << 24 | ch(r) << 16 | ch(g) << 8 | ch(b)
}

pub fn draw_transition_screen(host: &dyn ClientHost, event: &mut DimensionTransitionScreenDrawEvent<'_>) {
    let arriving = event.screen == ARRIVAL_SCREEN;
    if !arriving && event.screen != DEPARTURE_SCREEN {
        return;
    }
    let ticks = world::client_level_ticks(host);
    let palette = world::sift_palette(ticks);
    let [w, h] = event.draw.size();
    let progress = event.progress.unwrap_or(0.35).clamp(0.0, 1.0);
    let travel = matches!(event.cause(host), Some(DimensionTransitionCause::Travel));

    // Deep background with a tide-coloured wash.
    event.draw.fill_gradient([0.0, 0.0, w, h], 0xFF04080D, 0xFF0B1A20);
    let horizon = palette;
    event.draw.fill_gradient(
        [0.0, h * 0.44, w, h * 0.56],
        argb(horizon[0] * 0.35, horizon[1] * 0.35, horizon[2] * 0.35, 0.85),
        0xFF04080D,
    );

    // Three drifting tide bands (wave ribbons).
    let band_colors = [
        argb(0.24, 0.78, 0.76, 0.28),
        argb(0.88, 0.55, 0.62, 0.22),
        argb(0.32, 0.35, 0.82, 0.24),
    ];
    for (index, color) in band_colors.iter().enumerate() {
        let phase = progress + index as f32 * 0.16;
        let y = h * (0.30 + index as f32 * 0.13) + (phase * std::f32::consts::TAU).sin() * h * 0.025;
        let xoff = ((phase * 1.7).fract() - 0.5) * w * 0.25;
        event.draw.quad(
            [[xoff, y], [w * 0.55 + xoff, y - h * 0.035], [w * 0.62 + xoff, y + h * 0.03], [xoff + w * 0.08, y + h * 0.055]],
            *color,
        );
        event.draw.quad(
            [[w * 0.42 + xoff, y + h * 0.02], [w + xoff, y - h * 0.02], [w + xoff, y + h * 0.055], [w * 0.45 + xoff, y + h * 0.09]],
            *color,
        );
    }

    // Central portal ring built from rectangles.
    let cx = w * 0.5;
    let cy = h * 0.47;
    let ring_w = w * 0.24;
    let ring_h = h * 0.30;
    let pulse = 0.65 + 0.35 * ((progress * 9.0).sin() * 0.5 + 0.5);
    let glow = argb(
        (palette[0] * pulse).clamp(0.0, 1.0),
        (palette[1] * pulse).clamp(0.0, 1.0),
        (palette[2] * pulse).clamp(0.0, 1.0),
        0.90,
    );
    let dim = argb(palette[0] * 0.25, palette[1] * 0.25, palette[2] * 0.25, 0.85);
    event.draw.fill([cx - ring_w * 0.5 - 6.0, cy - ring_h * 0.5 - 6.0, ring_w + 12.0, 12.0], glow);
    event.draw.fill([cx - ring_w * 0.5 - 6.0, cy + ring_h * 0.5 - 6.0, ring_w + 12.0, 12.0], glow);
    event.draw.fill([cx - ring_w * 0.5 - 6.0, cy - ring_h * 0.5 - 6.0, 12.0, ring_h + 12.0], glow);
    event.draw.fill([cx + ring_w * 0.5 - 6.0, cy - ring_h * 0.5 - 6.0, 12.0, ring_h + 12.0], glow);
    // Rift core.
    event.draw.fill_gradient(
        [cx - ring_w * 0.5 + 6.0, cy - ring_h * 0.5 + 6.0, ring_w - 12.0, ring_h - 12.0],
        0xFF06141A,
        dim,
    );
    for i in 0..5 {
        let t = (i as f32 + 1.0) / 6.0;
        let inset = ring_w * 0.5 * t;
        let strip = argb(palette[0], palette[1], palette[2], 0.16 + 0.12 * ((progress * 14.0 + i as f32).sin() * 0.5 + 0.5));
        event.draw.fill([cx - inset, cy - ring_h * 0.5 + 8.0, 2.0, ring_h - 16.0], strip);
        event.draw.fill([cx + inset, cy - ring_h * 0.5 + 8.0, 2.0, ring_h - 16.0], strip);
    }

    // Title and subtitle.
    let title = "The Sift";
    let title_scale = (w / 150.0).clamp(2.0, 4.0);
    let title_w = event.draw.text_width(title) * title_scale;
    event.draw.text_scaled(title, [cx - title_w * 0.5, h * 0.14], 0xFFF2FBFF, true, title_scale);
    let subtitle = if arriving {
        if travel { "The tide draws you through the rift..." } else { "Entering the Sift" }
    } else if travel {
        "The tide carries you home..."
    } else {
        "Leaving the Sift"
    };
    let sub_w = event.draw.text_width(subtitle);
    event.draw.text(subtitle, [cx - sub_w * 0.5, h * 0.14 + title_scale * 10.0 + 10.0], 0xFFA9D8DD, true);

    // Tide label.
    let tide_name = match world::tide(ticks) {
        world::Tide::Thrive => "Thrive Tide",
        world::Tide::Flow => "Flow Tide",
        world::Tide::Endure => "Endure Tide",
    };
    let tide_w = event.draw.text_width(tide_name);
    event.draw.text(tide_name, [cx - tide_w * 0.5, h * 0.235], glow, true);

    // Progress bar.
    let bar_w = w * 0.44;
    let bar_x = cx - bar_w * 0.5;
    let bar_y = h * 0.83;
    event.draw.fill([bar_x - 2.0, bar_y - 2.0, bar_w + 4.0, 12.0], 0xFF102229);
    event.draw.fill_gradient(
        [bar_x, bar_y, bar_w * progress, 8.0],
        argb(palette[0], palette[1], palette[2], 0.95),
        argb(palette[0] * 0.6, palette[1] * 0.6, palette[2] * 0.6, 0.95),
    );
    let pct = format!("{}%", (progress * 100.0).round() as i32);
    let pct_w = event.draw.text_width(&pct);
    event.draw.text(&pct, [cx - pct_w * 0.5, bar_y + 16.0], 0xFFD9F4F6, true);
}

// ---------------------------------------------------------------------------
// sky, stars, fog
// ---------------------------------------------------------------------------

fn build_sky_quads(camera: [f64; 3], ticks: i64, palette: [f32; 3]) -> Vec<WorldQuad> {
    let radius = 190.0f64;
    let top = camera[1] + 200.0;
    let bottom = camera[1] - 24.0;
    let zenith = [palette[0] * 0.36, palette[1] * 0.36, palette[2] * 0.42];
    let horizon = [palette[0] * 0.78, palette[1] * 0.78, palette[2] * 0.80];
    let mut quads = Vec::with_capacity(160);
    let bands = 10;
    let cx = camera[0];
    let cz = camera[2];

    // Four inner-facing walls. Each face is emitted in both windings so it is
    // visible regardless of face culling.
    let faces: [[(f64, f64); 2]; 4] = [
        [(-radius, -radius), (radius, -radius)],
        [(radius, -radius), (radius, radius)],
        [(radius, radius), (-radius, radius)],
        [(-radius, radius), (-radius, -radius)],
    ];
    for &[(x1, z1), (x2, z2)] in &faces {
        for band in 0..bands {
            let t0 = band as f32 / bands as f32;
            let t1 = (band + 1) as f32 / bands as f32;
            let y0 = bottom + (top - bottom) * t0 as f64;
            let y1 = bottom + (top - bottom) * t1 as f64;
            let c0 = lerp_color(horizon, zenith, t0 * t0);
            let c1 = lerp_color(horizon, zenith, t1 * t1);
            let p = [
                [cx + x1, y0, cz + z1],
                [cx + x2, y0, cz + z2],
                [cx + x2, y1, cz + z2],
                [cx + x1, y1, cz + z1],
            ];
            quads.push(WorldQuad::new(p, c0, WorldDepth::Tested));
            quads.push(WorldQuad::new([p[3], p[2], p[1], p[0]], c1, WorldDepth::Tested));
        }
    }

    // Top cap.
    let cap = [
        [cx - radius, top, cz - radius],
        [cx + radius, top, cz - radius],
        [cx + radius, top, cz + radius],
        [cx - radius, top, cz + radius],
    ];
    let cap_color = argb(zenith[0], zenith[1], zenith[2], 1.0);
    quads.push(WorldQuad::new(cap, cap_color, WorldDepth::Tested));
    quads.push(WorldQuad::new([cap[3], cap[2], cap[1], cap[0]], cap_color, WorldDepth::Tested));

    // Aurora ribbons drifting around the dome.
    let ribbon_color = argb(
        (palette[0] * 0.55 + 0.25).clamp(0.0, 1.0),
        (palette[1] * 0.55 + 0.35).clamp(0.0, 1.0),
        (palette[2] * 0.55 + 0.45).clamp(0.0, 1.0),
        0.16,
    );
    let ribbon_color2 = argb(0.85, 0.72, 0.95, 0.10);
    let spin = (ticks as f64) * 0.0022;
    let ribbons = 3;
    for r in 0..ribbons {
        let base_angle = spin * (1.0 + r as f64 * 0.25) + r as f64 * 2.1;
        let alt = camera[1] + 120.0 + r as f64 * 16.0;
        let half_span = 0.65 + r as f64 * 0.12;
        let segments = 16;
        for s in 0..segments {
            let a0 = base_angle + half_span * (s as f64 / segments as f64 * 2.0 - 1.0);
            let a1 = base_angle + half_span * ((s + 1) as f64 / segments as f64 * 2.0 - 1.0);
            let wave0 = ((s as f64) * 0.55 + spin * 6.0 + r as f64).sin() * 8.0;
            let wave1 = (((s + 1) as f64) * 0.55 + spin * 6.0 + r as f64).sin() * 8.0;
            let rr = 150.0;
            let p = [
                [cx + a0.cos() * rr, alt + wave0, cz + a0.sin() * rr],
                [cx + a1.cos() * rr, alt + wave1, cz + a1.sin() * rr],
                [cx + a1.cos() * rr, alt + wave1 + 14.0, cz + a1.sin() * rr],
                [cx + a0.cos() * rr, alt + wave0 + 14.0, cz + a0.sin() * rr],
            ];
            let color = if (s + r as usize) % 2 == 0 { ribbon_color } else { ribbon_color2 };
            quads.push(WorldQuad::new(p, color, WorldDepth::Tested));
            quads.push(WorldQuad::new([p[3], p[2], p[1], p[0]], color, WorldDepth::Tested));
        }
    }
    quads
}

pub fn register_render_pipelines(event: &mut RegisterRenderPipelinesEvent<'_>) {
    let Ok(id) = Identifier::parse(SKY_PIPELINE_ID) else { return };
    let pipeline = RenderPipeline::new(id.clone(), id, PipelineBlend::Translucent, WorldDepth::Tested)
        .reads_buffer("sky", 32)
        .optional();
    event.pipelines.push(pipeline);
}

fn refresh_sky_pipeline(host: &dyn ClientHost) {
    let Ok(id) = Identifier::parse(SKY_PIPELINE_ID) else { return };
    let resolved = host.render_assets().render_pipeline(&id).ok();
    *SKY_PIPELINE.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner()) = resolved;
}

pub fn on_client_setup(host: &mut dyn ClientHost, _event: &mut ClientSetupEvent) {
    refresh_sky_pipeline(host);
}

pub fn on_client_resources_reloaded(host: &mut dyn ClientHost, _event: &mut ClientResourcesReloadedEvent) {
    refresh_sky_pipeline(host);
}

fn sky_pipeline() -> Option<RenderPipelineRef> {
    *SKY_PIPELINE.get_or_init(|| Mutex::new(None)).lock().unwrap_or_else(|e| e.into_inner())
}

/// The six faces of a camera-centred cube (both windings each) used to feed
/// the procedural sky shader one ray per pixel.
fn build_sky_cube(camera: [f64; 3], radius: f64) -> Vec<PipelineQuad> {
    let [cx, cy, cz] = camera;
    let r = radius;
    let mut out = Vec::with_capacity(12);
    let mut add = |p: [[f64; 3]; 4]| {
        let q = PipelineQuad::spanning(p, 0xFFFFFFFF);
        let rev = [p[3], p[2], p[1], p[0]];
        out.push(q);
        out.push(PipelineQuad::spanning(rev, 0xFFFFFFFF));
    };
    // -Z / +Z
    let z0 = cz - r;
    let z1 = cz + r;
    add([[cx - r, cy - r, z0], [cx + r, cy - r, z0], [cx + r, cy + r, z0], [cx - r, cy + r, z0]]);
    add([[cx - r, cy - r, z1], [cx + r, cy - r, z1], [cx + r, cy + r, z1], [cx - r, cy + r, z1]]);
    // -X / +X
    let x0 = cx - r;
    let x1 = cx + r;
    add([[x0, cy - r, cz - r], [x0, cy - r, cz + r], [x0, cy + r, cz + r], [x0, cy + r, cz - r]]);
    add([[x1, cy - r, cz - r], [x1, cy - r, cz + r], [x1, cy + r, cz + r], [x1, cy + r, cz - r]]);
    // -Y / +Y
    let y0 = cy - r;
    let y1 = cy + r;
    add([[cx - r, y0, cz - r], [cx + r, y0, cz - r], [cx + r, y0, cz + r], [cx - r, y0, cz + r]]);
    add([[cx - r, y1, cz - r], [cx + r, y1, cz - r], [cx + r, y1, cz + r], [cx - r, y1, cz + r]]);
    out
}

pub fn on_render_level_stage(host: &dyn ClientHost, event: &mut RenderLevelStageEvent<'_>) {
    if event.stage != RenderLevelStage::AfterSky {
        return;
    }
    if !world::is_sift_client(host) {
        return;
    }
    let ticks = world::client_level_ticks(host);
    let palette = world::sift_palette(ticks);
    if let Some(pipeline) = sky_pipeline() {
        let level = host.client_session().client_level();
        let rain = level.and_then(|l| l.weather(host)).map(|(r, _)| r).unwrap_or(0.0);
        let weather = (1.0 - rain * 0.16).clamp(0.0, 1.0);
        let thrive = world::thrive_blend(ticks) as f32;
        let day = world::flow_blend(ticks) as f32;
        let night = world::night_blend(ticks) as f32;
        let time = (ticks.max(0) as f32) / 20.0;
        let mut bytes = [0u8; 32];
        for (i, v) in [time, weather, thrive, day, night, 0.0f32, 0.0, 0.0].iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        if event.draw.write_pipeline_buffer(pipeline, 0, 0, &bytes).is_ok() {
            let quads = build_sky_cube(event.view.camera, 99.0);
            if event.draw.pipeline_quads(pipeline, &quads).is_ok() {
                return;
            }
        }
    }
    let quads = build_sky_quads(event.view.camera, ticks, palette);
    let _ = event.draw.quads(&quads);
}

pub fn on_render_fog(host: &dyn ClientHost, event: &mut RenderFogEvent<'_>) {
    if !world::is_sift_client(host) {
        return;
    }
    if !matches!(event.fog_type, FogType::Atmospheric) {
        return;
    }
    let ticks = world::client_level_ticks(host);
    let palette = world::sift_palette(ticks);
    event.fog.color = [palette[0] * 0.78, palette[1] * 0.78, palette[2] * 0.80, 1.0];
    event.fog.environmental_start = event.fog.environmental_start.min(0.15);
    event.fog.environmental_end = event.fog.environmental_end.min(1.6);
    event.fog.sky_end = event.fog.sky_end.min(0.8);
}

// ---------------------------------------------------------------------------
// entity dynamic lights (Horizon `visuals` hook)
// ---------------------------------------------------------------------------

pub fn on_visuals(host: &dyn ClientHost, event: &mut VisualsEvent<'_>) {
    if !world::is_sift_client(host) {
        return;
    }
    let Some(level) = host.client_session().client_level() else { return };
    let Some(player) = host.local_player() else { return };
    let Some(pos) = player.entity().position(host) else { return };
    let range = 24.0;
    let min = [pos[0] - range, pos[1] - range, pos[2] - range];
    let max = [pos[0] + range, pos[1] + range, pos[2] + range];
    let Some(entities) = level.entities_in(host, min, max) else { return };
    let mut lights: Vec<(f64, ColoredLight)> = Vec::new();
    for entity in entities {
        let Some(kind) = entity.kind(host) else { continue };
        let kind = kind.id(host);
        let (rgb, radius, height) = match kind.as_str() {
            // Singer carrying the soul block (Lamb: luminance 15).
            "the_sift:singer" => (0xF2FBFFu32, 15.0f32, 2.35f64),
            // Echo Golem with its soul block (Lamb: luminance 14).
            "the_sift:echo_golem" => (0xFFE9B0u32, 14.0f32, 1.45f64),
            _ => continue,
        };
        let Some(epos) = entity.position(host) else { continue };
        let at = [epos[0], epos[1] + height, epos[2]];
        let dx = at[0] - pos[0];
        let dy = at[1] - (pos[1] + 1.2);
        let dz = at[2] - pos[2];
        let dist2 = dx * dx + dy * dy + dz * dz;
        lights.push((dist2, ColoredLight::new(at, rgb, radius, 1.0)));
    }
    lights.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    for (_, light) in lights.into_iter().take(8) {
        event.lights.push(light);
    }
}

// ---------------------------------------------------------------------------
// entity render layers
// ---------------------------------------------------------------------------

fn cube_faces(sprite: &'static str) -> [Option<CubeFace<'static>>; 6] {
    let face = CubeFace::new(sprite);
    [Some(face); 6]
}

fn draw_box(draw: &mut dyn BlockEntityDrawContext, from: [f32; 3], to: [f32; 3], sprite: &'static str, tint: u32) {
    let faces = cube_faces(sprite);
    let _ = draw.cube(from, to, faces, tint);
}

struct GlowOutline {
    width: f32,
    height: f32,
    color: u32,
}

impl EntityRenderLayer for GlowOutline {
    fn submit(
        &self,
        _entity: &EntityRenderState,
        _parts: Option<&PosedParts>,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        draw.unlit(true);
        let half = self.width * 0.5 + 0.07;
        let top = self.height + 0.10;
        let t = 0.045;
        // Four glowing corner pillars framing the mob.
        for sx in [-1.0f32, 1.0] {
            for sz in [-1.0f32, 1.0] {
                let x = sx * half;
                let z = sz * half;
                draw_box(draw, [x - t, 0.0, z - t], [x + t, top, z + t], "block/white_concrete", self.color);
            }
        }
        // Top rim.
        for sz in [-1.0f32, 1.0] {
            draw_box(draw, [-half, top - t, sz * half - t], [half, top, sz * half + t], "block/white_concrete", self.color);
        }
        for sx in [-1.0f32, 1.0] {
            draw_box(draw, [sx * half - t, top - t, -half], [sx * half + t, top, half], "block/white_concrete", self.color);
        }
        // Bottom rim.
        for sz in [-1.0f32, 1.0] {
            draw_box(draw, [-half, 0.0, sz * half - t], [half, t, sz * half + t], "block/white_concrete", self.color);
        }
        for sx in [-1.0f32, 1.0] {
            draw_box(draw, [sx * half - t, 0.0, -half], [sx * half + t, t, half], "block/white_concrete", self.color);
        }
        Ok(())
    }
}

struct SingerSoulLayer;

impl EntityRenderLayer for SingerSoulLayer {
    fn submit(
        &self,
        entity: &EntityRenderState,
        _parts: Option<&PosedParts>,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        draw.unlit(true);
        draw.push();
        let bob = (entity.age * 0.09).sin() * 0.08;
        draw.translate([0.0, 2.35 + bob, 0.0]);
        draw.rotate_about([0.0, 1.0, 0.0], entity.age * 2.4, [0.0, 0.0, 0.0]);
        draw_box(draw, [-0.16, -0.16, -0.16], [0.16, 0.16, 0.16], "block/sea_lantern", 0x6FF6EE);
        // Two orbiting shards.
        for i in 0..2 {
            let angle = entity.age * 2.4 + i as f32 * std::f32::consts::PI;
            let x = angle.cos() * 0.42;
            let z = angle.sin() * 0.42;
            draw_box(draw, [x - 0.06, -0.06, z - 0.06], [x + 0.06, 0.08, z + 0.06], "block/sea_lantern", 0xB8FFF8);
        }
        draw.pop();
        Ok(())
    }
}

struct EchoGolemCoreLayer;

impl EntityRenderLayer for EchoGolemCoreLayer {
    fn submit(
        &self,
        entity: &EntityRenderState,
        _parts: Option<&PosedParts>,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        draw.unlit(true);
        let pulse = 0.35 + 0.15 * (entity.age * 0.12).sin();
        let s = pulse;
        draw.translate([0.0, 1.35 + (entity.age * 0.07).sin() * 0.04, 0.44]);
        draw_box(draw, [-s, -s, -s], [s, s, s], "block/shroomlight", 0xFFE8A8);
        Ok(())
    }
}

struct NuzzleWoolLayer;

impl EntityRenderLayer for NuzzleWoolLayer {
    fn submit(
        &self,
        entity: &EntityRenderState,
        _parts: Option<&PosedParts>,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        let puff = 0.025 * (entity.age * 0.15).sin();
        draw.unlit(false);
        // Soft wool tufts along the back.
        for (i, &(x, y, z)) in [(-0.22f32, 0.72f32, -0.18f32), (0.22, 0.72, -0.18), (0.0, 0.78, 0.12)].iter().enumerate() {
            let r = 0.16 + puff + i as f32 * 0.01;
            draw_box(draw, [x - r, y - r, z - r], [x + r, y + r, z + r], "block/white_wool", 0xF3EFE6);
        }
        Ok(())
    }
}

pub fn register_entity_layers(event: &mut RegisterEntityLayersEvent<'_>) {
    // Glowing outline for the Sift's living mobs.
    let outlines: &[(&str, f32, f32, u32)] = &[
        ("the_sift:blub", 0.7, 0.6, 0x7FE8F2),
        ("the_sift:dark_sniffer", 2.0, 1.9, 0xB98CFF),
        ("the_sift:echo_golem", 1.2, 2.2, 0x79F2DA),
        ("the_sift:monarch", 1.0, 2.6, 0xFF78E0),
        ("the_sift:monarch_echo", 0.9, 2.2, 0xFF9CE8),
        ("the_sift:nester", 1.0, 1.0, 0x9BEF8A),
        ("the_sift:nuzzle", 0.9, 0.8, 0xFFE184),
        ("the_sift:pollinator", 0.7, 0.7, 0xFFB35C),
        ("the_sift:scavenger", 0.8, 1.4, 0xFF7D6E),
        ("the_sift:seedling", 0.6, 0.7, 0xCCF56B),
        ("the_sift:singer", 0.9, 2.2, 0xA8F4FF),
        ("the_sift:slabber", 0.9, 0.9, 0xE0B08A),
        ("the_sift:stalker", 1.0, 1.8, 0xC38BFF),
    ];
    for &(id, width, height, color) in outlines {
        let layer = Arc::new(GlowOutline { width, height, color });
        let _ = event.layers.add(LayerTarget::Entity(id.into()), layer);
    }
    let _ = event.layers.add(LayerTarget::Entity("the_sift:singer".into()), Arc::new(SingerSoulLayer));
    let _ = event.layers.add(LayerTarget::Entity("the_sift:echo_golem".into()), Arc::new(EchoGolemCoreLayer));
    let _ = event.layers.add(LayerTarget::Entity("the_sift:nuzzle".into()), Arc::new(NuzzleWoolLayer));
}