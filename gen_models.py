#!/usr/bin/env python3
"""Compile The Sift's GeckoLib geo + animation JSON into Rust static data."""
import json, os, math

ROOT = os.path.dirname(os.path.abspath(__file__))
GEO = os.path.join(ROOT, "assets", "the_sift", "geckolib", "models", "entity")
ANIM = os.path.join(ROOT, "assets", "the_sift", "geckolib", "animations", "entity")
OUT = os.path.join(ROOT, "src", "models.rs")

MODELS = ["blub", "echo_golem", "monarch", "nester", "nuzzle", "pollinator",
          "scavenger", "seedling", "singer", "slabber", "stalker"]
FACES = ["down", "up", "north", "south", "west", "east"]

def box_uv_faces(uv, size):
    u, v = uv
    dx, dy, dz = size
    return {
        "up": [u + dz, v, dx, dz],
        "down": [u + dz + dx, v, dx, dz],
        "east": [u, v + dz, dz, dy],
        "north": [u + dz, v + dz, dx, dy],
        "west": [u + dz + dx, v + dz, dz, dy],
        "south": [u + dz + dx + dz, v + dz, dx, dy],
    }

def cube_data(c, su, sv):
    size = c.get("size", [0, 0, 0])
    origin = c.get("origin", [0, 0, 0])
    uvd = c.get("uv")
    faces = {}
    if isinstance(uvd, dict):
        for f in FACES:
            if f in uvd:
                e = uvd[f]
                uv = e.get("uv", [0, 0])
                us = e.get("uv_size") or size
                w = abs(us[0]) if isinstance(us, list) and len(us) > 0 else size[0]
                h = abs(us[1]) if isinstance(us, list) and len(us) > 1 else size[1]
                faces[f] = [uv[0] * su, uv[1] * sv, (uv[0] + w) * su, (uv[1] + h) * sv]
    elif isinstance(uvd, list) and len(uvd) >= 2:
        for f, (u, v, w, h) in box_uv_faces(uvd, size).items():
            faces[f] = [u * su, v * sv, (u + w) * su, (v + h) * sv]
    if not faces:
        for f in FACES:
            faces[f] = [0.0, 0.0, 1.0, 1.0]
    return {
        "from": [origin[i] / 16.0 for i in range(3)],
        "to": [(origin[i] + size[i]) / 16.0 for i in range(3)],
        "uv": [faces[f] for f in FACES],
    }

def compile_model(name):
    geo = json.load(open(os.path.join(GEO, name + ".geo.json")))["minecraft:geometry"][0]
    desc = geo.get("description", {})
    tw = float(desc.get("texture_width", 64))
    th = float(desc.get("texture_height", 64))
    su, sv = 16.0 / tw, 16.0 / th
    bones = geo.get("bones", [])
    index = {b["name"]: i for i, b in enumerate(bones)}
    out_bones = []
    for b in bones:
        out_bones.append({
            "name": b["name"],
            "parent": index.get(b.get("parent"), -1),
            "pivot": [float(x) / 16.0 for x in b.get("pivot", [0, 0, 0])],
            "rot": [float(x) for x in b.get("rotation", [0, 0, 0])],
            "cubes": [cube_data(c, su, sv) for c in b.get("cubes", [])],
        })
    anims = []
    ap = os.path.join(ANIM, name + ".animation.json")
    if os.path.exists(ap):
        ad = json.load(open(ap))
        for an, av in ad.get("animations", {}).items():
            length = float(av.get("animation_length", 0.0) or 0.0)
            chans = []
            for bn, bv in av.get("bones", {}).items():
                bi = index.get(bn)
                if bi is None:
                    continue
                for kind_name, kind_id in (("rotation", 1), ("position", 2), ("scale", 3)):
                    if kind_name not in bv:
                        continue
                    raw = bv[kind_name]
                    keys = []
                    if isinstance(raw, dict) and raw and all(isinstance(k, str) for k in raw):
                        for k, val in raw.items():
                            try:
                                t = float(k)
                            except Exception:
                                continue
                            vec = val.get("vector") if isinstance(val, dict) else val
                            if not isinstance(vec, list) or len(vec) < 3:
                                continue
                            try:
                                v = [float(vec[0]), float(vec[1]), float(vec[2])]
                            except (TypeError, ValueError):
                                continue
                            if kind_id == 1:
                                v = [x * math.pi / 180.0 for x in v]
                            keys.append((t, v))
                        keys.sort(key=lambda x: x[0])
                    else:
                        vec = raw.get("vector") if isinstance(raw, dict) else raw
                        if isinstance(vec, list) and len(vec) >= 3:
                            try:
                                v = [float(vec[0]), float(vec[1]), float(vec[2])]
                            except (TypeError, ValueError):
                                continue
                            if kind_id == 1:
                                v = [x * math.pi / 180.0 for x in v]
                            keys.append((0.0, v))
                    if not keys:
                        continue
                    if length <= 0:
                        length = max(length, keys[-1][0])
                    chans.append({"bone": bi, "kind": kind_id, "keys": keys})
            anims.append({
                "name": an,
                "length": max(length, 0.001),
                "looping": bool(av.get("loop", False)),
                "chans": chans,
            })
    return {"sprite": f"the_sift:entity/{name}/{name}", "bones": out_bones, "anims": anims}

def fmt(x):
    s = f"{x:.5f}".rstrip("0").rstrip(".")
    if s in ("-0", ""):
        s = "0"
    if "." not in s:
        s += ".0"
    return s

def arr(v):
    return "[" + ",".join(fmt(x) for x in v) + "]"

def sanitize(n):
    return "".join(ch if ch.isalnum() else "_" for ch in n).upper()

def main():
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    compiled = {n: compile_model(n) for n in MODELS}
    compiled["monarch_echo"] = dict(compiled["monarch"])
    compiled["monarch_echo"]["sprite"] = "the_sift:entity/monarch/monarch_echo"
    L = []
    L.append("// @generated by gen_models.py from The Sift's GeckoLib geo/animation JSON. Do not edit.\n")
    L.append("#[derive(Clone, Copy)]\npub struct CubeData { pub from: [f32; 3], pub to: [f32; 3], pub uv: [[f32; 4]; 6] }\n")
    L.append("#[derive(Clone, Copy)]\npub struct BoneData { pub name: &'static str, pub parent: i32, pub pivot: [f32; 3], pub rot: [f32; 3], pub cubes: &'static [CubeData] }\n")
    L.append("#[derive(Clone, Copy)]\npub struct KeyData { pub t: f32, pub v: [f32; 3] }\n")
    L.append("#[derive(Clone, Copy)]\npub struct ChanData { pub bone: usize, pub kind: u8, pub keys: &'static [KeyData] }\n")
    L.append("#[derive(Clone, Copy)]\npub struct AnimData { pub name: &'static str, pub length: f32, pub looping: bool, pub chans: &'static [ChanData] }\n")
    L.append("#[derive(Clone, Copy)]\npub struct ModelData { pub sprite: &'static str, pub bones: &'static [BoneData], pub anims: &'static [AnimData] }\n\n")

    for name, m in compiled.items():
        up = name.upper()
        # cubes first
        for b in m["bones"]:
            if not b["cubes"]:
                continue
            cname = f"CUBES_{up}_{sanitize(b['name'])}"
            L.append(f"static {cname}: &[CubeData] = &[\n")
            for c in b["cubes"]:
                uvs = ",".join(arr(u) for u in c["uv"])
                L.append(f"    CubeData {{ from: {arr(c['from'])}, to: {arr(c['to'])}, uv: [{uvs}] }},\n")
            L.append("];\n")
        # bones
        L.append(f"static BONES_{up}: &[BoneData] = &[\n")
        for b in m["bones"]:
            cubes = f"CUBES_{up}_{sanitize(b['name'])}" if b["cubes"] else "&[]"
            L.append(f"    BoneData {{ name: {json.dumps(b['name'])}, parent: {b['parent']}, pivot: {arr(b['pivot'])}, rot: {arr(b['rot'])}, cubes: {cubes} }},\n")
        L.append("];\n")
        # animations: key arrays first, then channel arrays
        for ai, a in enumerate(m["anims"]):
            apref = f"ANIM_{up}_{ai}"
            for ci, ch in enumerate(a["chans"]):
                L.append(f"static {apref}_K{ci}: &[KeyData] = &[")
                L.append(",".join(f"KeyData {{ t: {fmt(t)}, v: {arr(v)} }}" for t, v in ch["keys"]))
                L.append("];\n")
            L.append(f"static {apref}_CH: &[ChanData] = &[\n")
            for ci, ch in enumerate(a["chans"]):
                L.append(f"    ChanData {{ bone: {ch['bone']}, kind: {ch['kind']}, keys: {apref}_K{ci} }},\n")
            L.append("];\n")
        L.append(f"static ANIMS_{up}: &[AnimData] = &[\n")
        for ai, a in enumerate(m["anims"]):
            L.append(f"    AnimData {{ name: {json.dumps(a['name'])}, length: {fmt(a['length'])}, looping: {'true' if a['looping'] else 'false'}, chans: ANIM_{up}_{ai}_CH }},\n")
        L.append("];\n")
        L.append(f"pub static MODEL_{up}: ModelData = ModelData {{ sprite: {json.dumps(m['sprite'])}, bones: BONES_{up}, anims: ANIMS_{up} }};\n\n")

    open(OUT, "w").write("".join(L))
    print("models:", len(compiled), "bytes:", os.path.getsize(OUT))

if __name__ == "__main__":
    main()
