//! GeckoLib-style entity rendering for The Sift mobs.
//!
//! `gen_models.py` compiles the mod's `geckolib/models/entity/*.geo.json` and
//! `geckolib/animations/entity/*.animation.json` into `models.rs`. This module
//! evaluates the idle/walk (or idle/fly) keyframe tracks from the living
//! render state and draws each bone's cubes with the entity texture.

use mod_api::*;
use std::sync::Arc;

use crate::models::{AnimData, BoneData, ModelData, *};

pub struct SiftRenderer {
    model: &'static ModelData,
    idle: &'static str,
    moving: &'static str,
}

impl SiftRenderer {
    const fn new(model: &'static ModelData, idle: &'static str, moving: &'static str) -> Self {
        Self { model, idle, moving }
    }
}

fn find_anim<'a>(model: &'a ModelData, name: &str) -> Option<&'a AnimData> {
    model.anims.iter().find(|a| a.name == name)
        .or_else(|| model.anims.first())
}

fn eval_keys(keys: &[crate::models::KeyData], t: f32) -> [f32; 3] {
    if keys.is_empty() {
        return [0.0, 0.0, 0.0];
    }
    if t <= keys[0].t {
        return keys[0].v;
    }
    let last = keys[keys.len() - 1];
    if t >= last.t {
        return last.v;
    }
    let mut i = 1;
    while i < keys.len() && keys[i].t < t {
        i += 1;
    }
    let a = keys[i - 1];
    let b = keys[i];
    let span = (b.t - a.t).max(1e-6);
    let u = ((t - a.t) / span).clamp(0.0, 1.0);
    [
        a.v[0] + (b.v[0] - a.v[0]) * u,
        a.v[1] + (b.v[1] - a.v[1]) * u,
        a.v[2] + (b.v[2] - a.v[2]) * u,
    ]
}

fn draw_bone(
    draw: &mut dyn BlockEntityDrawContext,
    model: &'static ModelData,
    bones: &'static [BoneData],
    idx: usize,
    poses: &[([f32; 3], [f32; 3], [f32; 3])],
    sprite: &str,
    tint: u32,
    head_look: (f32, f32),
) {
    let b = &bones[idx];
    let (arot, apos, ascale) = poses.get(idx).copied().unwrap_or(([0.0; 3], [0.0; 3], [1.0; 3]));
    let mut rot = [
        (b.rot[0].to_radians() + arot[0]),
        (b.rot[1].to_radians() + arot[1]),
        (b.rot[2].to_radians() + arot[2]),
    ];
    if b.name.eq_ignore_ascii_case("head") {
        // Head look from the living render state: yaw around Y, pitch around X.
        rot[1] += head_look.0.to_radians();
        rot[0] += head_look.1.to_radians();
    }
    let pivot = b.pivot;
    let pos = apos;
    let scale = [ascale[0].max(0.01), ascale[1].max(0.01), ascale[2].max(0.01)];

    draw.push();
    draw.translate([pivot[0] + pos[0], pivot[1] + pos[1], pivot[2] + pos[2]]);
    if rot[0].abs() > 1e-5 {
        draw.rotate_about([1.0, 0.0, 0.0], rot[0], [0.0; 3]);
    }
    if rot[1].abs() > 1e-5 {
        draw.rotate_about([0.0, 1.0, 0.0], rot[1], [0.0; 3]);
    }
    if rot[2].abs() > 1e-5 {
        draw.rotate_about([0.0, 0.0, 1.0], rot[2], [0.0; 3]);
    }
    if (scale[0] - 1.0).abs() > 1e-5 || (scale[1] - 1.0).abs() > 1e-5 || (scale[2] - 1.0).abs() > 1e-5 {
        draw.scale(scale);
    }
    draw.translate([-pivot[0], -pivot[1], -pivot[2]]);

    for c in b.cubes {
        let faces = [
            Some(CubeFace::new(sprite).with_uv(c.uv[0])),
            Some(CubeFace::new(sprite).with_uv(c.uv[1])),
            Some(CubeFace::new(sprite).with_uv(c.uv[2])),
            Some(CubeFace::new(sprite).with_uv(c.uv[3])),
            Some(CubeFace::new(sprite).with_uv(c.uv[4])),
            Some(CubeFace::new(sprite).with_uv(c.uv[5])),
        ];
        draw.cube(c.from, c.to, faces, tint);
    }
    for (ci, child) in bones.iter().enumerate() {
        if child.parent == idx as i32 {
            draw_bone(draw, model, bones, ci, poses, sprite, tint, head_look);
        }
    }
    draw.pop();
}

impl EntityRenderer for SiftRenderer {
    fn submit(
        &self,
        entity: &EntityRenderState,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        let Some(living) = entity.living else {
            return Ok(());
        };
        let moving = living.walk_animation_speed > 0.04;
        let anim_name = if moving { self.moving } else { self.idle };
        let Some(anim) = find_anim(self.model, anim_name) else {
            return Ok(());
        };
        let mut t = entity.age / 20.0;
        if anim.looping || anim.length > 0.0 {
            t %= anim.length.max(0.001);
        }
        let n = self.model.bones.len();
        let mut poses = vec![([0.0f32; 3], [0.0f32; 3], [1.0f32; 3]); n];
        for ch in anim.chans {
            if ch.bone >= n {
                continue;
            }
            let v = eval_keys(ch.keys, t);
            match ch.kind {
                1 => poses[ch.bone].0 = v,      // rotation (already radians)
                2 => poses[ch.bone].1 = v,      // position
                3 => poses[ch.bone].2 = v,      // scale
                _ => {}
            }
        }
        // GeckoLib models are authored in pixels (16 per block); positions are
        // block offsets. Keep scale from the living state and face the body.
        let s = (living.scale * living.age_scale).max(0.01);
        draw.rotate_about([0.0, 1.0, 0.0], 180.0 - living.body_rot, [0.0; 3]);
        draw.scale([s, s, s]);

        let tint = if living.has_red_overlay { 0xFF6666 } else { 0xFFFFFF };
        let look = (living.y_rot, living.x_rot);
        for (idx, b) in self.model.bones.iter().enumerate() {
            if b.parent < 0 {
                draw_bone(draw, self.model, self.model.bones, idx, &poses, self.model.sprite, tint, look);
            }
        }
        Ok(())
    }
}

pub fn register_renderers(event: &mut RegisterEntityRenderersEvent<'_>) {
    let list: &[(&str, &'static ModelData, &'static str, &'static str)] = &[
        ("blub", &MODEL_BLUB, "sitting", "hopping"),
        ("echo_golem", &MODEL_ECHO_GOLEM, "idle", "walk"),
        ("monarch", &MODEL_MONARCH, "idle", "fly"),
        ("monarch_echo", &MODEL_MONARCH_ECHO, "idle", "fly"),
        ("nester", &MODEL_NESTER, "idle", "walk"),
        ("nuzzle", &MODEL_NUZZLE, "idle", "idle"),
        ("pollinator", &MODEL_POLLINATOR, "idle", "walk"),
        ("scavenger", &MODEL_SCAVENGER, "idle", "move"),
        ("seedling", &MODEL_SEEDLING, "running", "running"),
        ("singer", &MODEL_SINGER, "idle", "walk"),
        ("slabber", &MODEL_SLABBER, "idle", "walk"),
        ("stalker", &MODEL_STALKER, "idle", "run"),
    ];
    for &(id, model, idle, moving) in list {
        let full = format!("the_sift:{id}");
        event.renderers.register(full, Arc::new(SiftRenderer::new(model, idle, moving)));
    }
}
