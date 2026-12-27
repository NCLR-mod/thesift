// Port of The Sift's procedural tide sky dome (SiftProceduralSkyRenderer +
// ThriveSkyColors) evaluated per pixel instead of a 192x112 vertex mesh.

const TAU: f32 = 6.283185307179586;
const DEG: f32 = 0.017453292519943295;

fn sclamp(v: f32) -> f32 {
    return clamp(v, 0.0, 1.0);
}

fn smooth(v: f32) -> f32 {
    let c = sclamp(v);
    return c * c * (3.0 - 2.0 * c);
}

fn band(v: f32, center: f32, width: f32) -> f32 {
    return smooth(1.0 - abs(v - center) / width);
}

fn base_color(u: f32, v: f32, night: bool, lower: f32) -> vec4<f32> {
    let horizon = 1.0 - smooth(sclamp((v - 0.05) / 0.82));
    let wave = 0.5 + 0.5 * sin(TAU * (u * 2.0 + 0.08));
    let zenith = smooth((v - 0.68) / 0.27);
    if (night) {
        let c0 = mix(horizon, 0.025, 0.055) + wave * 0.015;
        let c1 = mix(horizon, 0.145, 0.43) + wave * 0.035;
        let c2 = mix(horizon, 0.31, 0.64) + wave * 0.055;
        let r = mix(zenith, c0, 0.035);
        let g = mix(zenith, c1, 0.19);
        let b = mix(zenith, c2, 0.43);
        return vec4<f32>(mix(lower, r, 0.055), mix(lower, g, 0.36), mix(lower, b, 0.58), 1.0);
    }
    var r = mix(horizon, 0.47, 0.98);
    var g = mix(horizon, 0.82, 0.76);
    var b = mix(horizon, 0.93, 0.88);
    let mint = 0.5 + 0.5 * sin(TAU * (u * 3.0 - 0.21));
    r = r - mint * 0.07 * (1.0 - horizon * 0.35);
    g = g + mint * 0.05 * (1.0 - horizon * 0.35);
    let rr = mix(zenith, r, 0.43);
    let rg = mix(zenith, g, 0.87);
    let rb = mix(zenith, b, 0.94);
    return vec4<f32>(mix(lower, rr, 0.94), mix(lower, rg, 0.78), mix(lower, rb, 0.88), 1.0);
}

fn thrive_color(u: f32, elevation: f32) -> vec4<f32> {
    let uu = u * TAU;
    let vv = (elevation + 14.0) / 104.0;
    let first = 0.18 + 0.12 * sin(uu * 2.0 + 0.6) + 0.035 * sin(uu * 4.0 - 0.8);
    let second = 0.5 + 0.16 * sin(uu - 1.2) + 0.035 * sin(uu * 3.0 + 0.4);
    let bands = max(band(vv, first, 0.105), band(vv, second, 0.095));
    let blend = 0.72 * bands * smooth((90.0 - elevation) / 25.0) * smooth((elevation + 70.0) / 45.0);
    return vec4<f32>(
        mix(96.0, 190.0, blend) / 255.0,
        mix(213.0, 222.0, blend) / 255.0,
        mix(200.0, 150.0, blend) / 255.0,
        1.0,
    );
}

fn ribbon_color(u: f32, v: f32, night: bool, variant: i32, lower_fade: f32) -> vec4<f32> {
    var pal: array<vec3<f32>, 5> = array<vec3<f32>, 5>(
        vec3<f32>(1.0, 0.61, 0.76),
        vec3<f32>(0.3, 0.94, 0.97),
        vec3<f32>(0.52, 1.0, 0.8),
        vec3<f32>(0.91, 0.73, 1.0),
        vec3<f32>(1.0, 0.82, 0.64),
    );
    if (night) {
        pal = array<vec3<f32>, 5>(
            vec3<f32>(0.22, 0.76, 1.0),
            vec3<f32>(0.13, 0.96, 1.0),
            vec3<f32>(0.36, 0.47, 1.0),
            vec3<f32>(0.72, 0.35, 1.0),
            vec3<f32>(0.92, 0.38, 0.88),
        );
    }
    var red = 0.0;
    var green = 0.0;
    var blue = 0.0;
    var total = 0.0;
    var combined = 0.0;
    let vf = f32(variant);
    for (var i: i32 = 0; i < 5; i = i + 1) {
        let fi = f32(i);
        let frequency = 1.0 + f32(i % 3);
        let phase = fi * 0.173 + vf * 0.271;
        let center = 0.13 + fi * 0.17
            + (0.115 - vf * 0.018) * sin(TAU * (u * frequency + phase))
            + 0.038 * sin(TAU * (u * (frequency + 2.0) - phase));
        let width = select(0.085, 0.135, variant == 0) + f32(i % 2) * 0.018;
        var b = smooth(sclamp(1.0 - abs(v - center) / width));
        let pulse = sin(TAU * (u * 2.0 + phase));
        b = b * (0.78 + 0.22 * pulse * pulse);
        b = b * (1.0 - smooth((v - 0.7) / 0.22));
        let p = pal[i];
        red = red + p.x * b;
        green = green + p.y * b;
        blue = blue + p.z * b;
        total = total + b;
        combined = 1.0 - (1.0 - combined) * (1.0 - b * 0.58);
    }
    if (total <= 0.0001) {
        return vec4<f32>(1.0, 1.0, 1.0, 0.0);
    }
    var glow = select(0.30, 0.37, night);
    if (variant == 0) {
        glow = select(0.42, 0.48, night);
    }
    return vec4<f32>(red / total, green / total, blue / total, sclamp(combined * glow * lower_fade));
}

// The dome sample for `layer` as seen along world-ray `world_dir`.
// layers: 0 base day, 1 base night, 6 thrive, 2 far day, 3 far night, 4 near day, 5 near night.
fn dome_layer(world_dir: vec3<f32>, yaw: f32, roll: f32, layer: i32) -> vec4<f32> {
    let cy = cos(yaw);
    let sy = sin(yaw);
    let x1 = world_dir.x * cy - world_dir.z * sy;
    let z1 = world_dir.x * sy + world_dir.z * cy;
    let y1 = world_dir.y;
    let cr = cos(roll);
    let sr = sin(roll);
    let x2 = x1 * cr + y1 * sr;
    let y2 = -x1 * sr + y1 * cr;
    let d = vec3<f32>(x2, y2, z1);
    let elevation = asin(clamp(d.y, -1.0, 1.0)) / DEG;
    var az = atan2(d.x, d.z);
    if (az < 0.0) {
        az = az + TAU;
    }
    let u = az / TAU;
    let art_v = sclamp((elevation + 14.0) / 104.0);
    let lower = smooth(sclamp((-14.0 - elevation) / 68.0));
    let ribbon_fade = 1.0 - smooth(sclamp((-14.0 - elevation) / 16.0));
    if (layer == 0) {
        return base_color(u, art_v, false, lower);
    }
    if (layer == 1) {
        return base_color(u, art_v, true, lower);
    }
    if (layer == 6) {
        return thrive_color(u, elevation);
    }
    if (layer == 2) {
        return ribbon_color(u, art_v, false, 0, ribbon_fade);
    }
    if (layer == 3) {
        return ribbon_color(u, art_v, true, 0, ribbon_fade);
    }
    if (layer == 4) {
        return ribbon_color(u, art_v, false, 1, ribbon_fade);
    }
    return ribbon_color(u, art_v, true, 1, ribbon_fade);
}

fn pipeline_fragment(input: PipelineInput) -> vec4<f32> {
    let dir = normalize(input.position - frame.eye);
    // sky[0]: time(seconds), weather(0..1), thrive, day
    // sky[1]: night, 0, 0, 0
    let time = sky[0].x;
    let weather = sky[0].y;
    let thrive = sky[0].z;
    let day = sky[0].w;
    let night = sky[1].x;

    let base_day = dome_layer(dir, time * 0.0001, 0.0, 0).rgb;
    var col = base_day * weather;

    let alpha_night = select(night / max(1.0 - thrive, 0.00001), 0.0, thrive >= 0.99999);
    if (alpha_night > 0.001) {
        let c = dome_layer(dir, time * 0.0001, 0.0, 1).rgb * weather;
        col = mix(col, c, alpha_night);
    }
    if (thrive > 0.001) {
        let c = dome_layer(dir, time * 0.0001, 0.0, 6).rgb * weather;
        col = mix(col, c, thrive);
    }
    let far_yaw = time * 0.00135;
    let far_roll = sin(time * 0.004) * 0.01;
    let far_day = day * 0.96;
    if (far_day > 0.001) {
        let c = dome_layer(dir, far_yaw, far_roll, 2).rgb * weather;
        col = mix(col, c, far_day);
    }
    let far_night = night * 0.96;
    if (far_night > 0.001) {
        let c = dome_layer(dir, far_yaw, far_roll, 3).rgb * weather;
        col = mix(col, c, far_night);
    }
    let near_yaw = -time * 0.00205;
    let near_roll = sin(time * 0.0065 + 1.8) * 0.016;
    let near_day = day * 0.78;
    if (near_day > 0.001) {
        let c = dome_layer(dir, near_yaw, near_roll, 4).rgb * weather;
        col = mix(col, c, near_day);
    }
    let near_night = night * 0.82;
    if (near_night > 0.001) {
        let c = dome_layer(dir, near_yaw, near_roll, 5).rgb * weather;
        col = mix(col, c, near_night);
    }

    // Java's colours are display (sRGB) values; the pipeline returns linear light.
    let linear = pow(max(col, vec3<f32>(0.0)), vec3<f32>(2.2));
    return vec4<f32>(linear, 1.0);
}
