//! `the_sift:sculkers_lair`: a faithful port of the Java structure assembly.
//! It embeds the pack's 79 structure NBT templates and runs the original
//! layout joins, rotation, block-entity / entity placement and the custom
//! `SculkersLairProcessor` (soulshale -> sculk colonies, catalysts, veins).

use flate2::read::GzDecoder;
use mod_api::*;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};

use crate::lair_templates::{self, BLOCK_IDS};

pub fn register(r: &mut dyn Registrar) {
    let mut map = HashMap::with_capacity(BLOCK_IDS.len());
    for &id in BLOCK_IDS {
        map.insert(id, r.block_key(id));
    }
    let _ = BLOCK_KEYS.set(map);
    r.register_structure_type("the_sift:sculkers_lair", LairStructure);
}

static BLOCK_KEYS: OnceLock<HashMap<&'static str, BlockKey>> = OnceLock::new();

fn block_key(id: &str) -> Option<BlockKey> {
    if let Some(map) = BLOCK_KEYS.get() {
        if let Some(k) = map.get(id) {
            return Some(*k);
        }
    }
    // Fall back to the canonical list (handles dynamically named ids we know).
    let map = BLOCK_KEYS.get()?;
    map.get(id).copied()
}

pub fn clear() {
    if let Some(c) = PREPARED.get() {
        c.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

// ---------------------------------------------------------------------------
// NBT reading
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Nbt {
    End,
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<u8>),
    String(String),
    List(Vec<Nbt>),
    Compound(BTreeMap<String, Nbt>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.pos + n > self.data.len() {
            return None;
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn i8(&mut self) -> Option<i8> {
        self.take(1).map(|b| b[0] as i8)
    }
    fn i16(&mut self) -> Option<i16> {
        self.take(2).map(|b| i16::from_be_bytes([b[0], b[1]]))
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }
    fn i32(&mut self) -> Option<i32> {
        self.take(4).map(|b| i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn i64(&mut self) -> Option<i64> {
        self.take(8).map(|b| i64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }
    fn f32(&mut self) -> Option<f32> {
        self.i32().map(|v| f32::from_bits(v as u32))
    }
    fn f64(&mut self) -> Option<f64> {
        self.i64().map(|v| f64::from_bits(v as u64))
    }
    fn string(&mut self) -> Option<String> {
        let n = self.u16()? as usize;
        let b = self.take(n)?;
        Some(String::from_utf8_lossy(b).into_owned())
    }
    fn payload(&mut self, ty: u8) -> Option<Nbt> {
        Some(match ty {
            1 => Nbt::Byte(self.i8()?),
            2 => Nbt::Short(self.i16()?),
            3 => Nbt::Int(self.i32()?),
            4 => Nbt::Long(self.i64()?),
            5 => Nbt::Float(self.f32()?),
            6 => Nbt::Double(self.f64()?),
            7 => {
                let n = self.i32()?.max(0) as usize;
                Nbt::ByteArray(self.take(n)?.to_vec())
            }
            8 => Nbt::String(self.string()?),
            9 => {
                let elem = self.u8()?;
                let n = self.i32()?.max(0) as usize;
                let mut out = Vec::with_capacity(n.min(65536));
                for _ in 0..n {
                    out.push(self.payload(elem)?);
                }
                Nbt::List(out)
            }
            10 => {
                let mut map = BTreeMap::new();
                loop {
                    let t = self.u8()?;
                    if t == 0 {
                        break;
                    }
                    let name = self.string()?;
                    let v = self.payload(t)?;
                    map.insert(name, v);
                }
                Nbt::Compound(map)
            }
            11 => {
                let n = self.i32()?.max(0) as usize;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(self.i32()?);
                }
                Nbt::IntArray(v)
            }
            12 => {
                let n = self.i32()?.max(0) as usize;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(self.i64()?);
                }
                Nbt::LongArray(v)
            }
            _ => return None,
        })
    }
    fn root(&mut self) -> Option<Nbt> {
        let ty = self.u8()?;
        let _name = self.string()?;
        self.payload(ty)
    }
}

fn nbt_compound_get<'a>(n: &'a Nbt, key: &str) -> Option<&'a Nbt> {
    match n {
        Nbt::Compound(map) => map.get(key),
        _ => None,
    }
}

fn nbt_int(n: &Nbt) -> Option<i32> {
    match n {
        Nbt::Int(v) => Some(*v),
        Nbt::Short(v) => Some(i32::from(*v)),
        Nbt::Byte(v) => Some(i32::from(*v)),
        _ => None,
    }
}

fn nbt_f64(n: &Nbt) -> Option<f64> {
    match n {
        Nbt::Double(v) => Some(*v),
        Nbt::Float(v) => Some(f64::from(*v)),
        Nbt::Int(v) => Some(f64::from(*v)),
        _ => None,
    }
}

fn nbt_str(n: &Nbt) -> Option<&str> {
    match n {
        Nbt::String(s) => Some(s),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// templates
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct PaletteEntry {
    id: &'static str,
    props: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
struct TBlock {
    pos: [i32; 3],
    state: usize,
    nbt: Option<Nbt>,
}

#[derive(Clone, Debug)]
struct TEntity {
    pos: [f64; 3],
    nbt: Nbt,
}

struct Template {
    size: [i32; 3],
    palette: Vec<PaletteEntry>,
    blocks: Vec<TBlock>,
    entities: Vec<TEntity>,
}

static TEMPLATES: OnceLock<Mutex<HashMap<String, Arc<Template>>>> = OnceLock::new();

fn templates() -> &'static Mutex<HashMap<String, Arc<Template>>> {
    TEMPLATES.get_or_init(Default::default)
}

fn intern_id(s: &str) -> Option<&'static str> {
    BLOCK_IDS.iter().copied().find(|id| *id == s)
}

fn parse_template(name: &str) -> Option<Template> {
    let bytes = lair_templates::bytes(name)?;
    let mut raw = Vec::new();
    if bytes.starts_with(&[0x1f, 0x8b]) {
        GzDecoder::new(bytes).read_to_end(&mut raw).ok()?;
    } else {
        raw.extend_from_slice(bytes);
    }
    let mut reader = Reader { data: &raw, pos: 0 };
    let root = reader.root()?;

    let size_v = match nbt_compound_get(&root, "size")? {
        Nbt::List(v) => v,
        _ => return None,
    };
    let size = [
        nbt_int(size_v.first()?)?,
        nbt_int(size_v.get(1)?)?,
        nbt_int(size_v.get(2)?)?,
    ];

    let palette_v = match nbt_compound_get(&root, "palette")? {
        Nbt::List(v) => v,
        _ => return None,
    };
    let mut palette = Vec::with_capacity(palette_v.len());
    for entry in palette_v {
        let id_str = nbt_str(nbt_compound_get(entry, "id")?)?;
        let id = intern_id(id_str)?;
        let mut props = Vec::new();
        if let Some(Nbt::Compound(pm)) = nbt_compound_get(entry, "properties") {
            for (k, v) in pm {
                if let Some(s) = nbt_str(v) {
                    props.push((k.clone(), s.to_owned()));
                }
            }
        }
        palette.push(PaletteEntry { id, props });
    }

    let blocks_v = match nbt_compound_get(&root, "blocks")? {
        Nbt::List(v) => v,
        _ => return None,
    };
    let mut blocks = Vec::with_capacity(blocks_v.len());
    for b in blocks_v {
        let pos_v = match nbt_compound_get(b, "pos")? {
            Nbt::List(v) => v,
            _ => return None,
        };
        if pos_v.len() < 3 {
            return None;
        }
        let pos = [nbt_int(&pos_v[0])?, nbt_int(&pos_v[1])?, nbt_int(&pos_v[2])?];
        let state = nbt_int(nbt_compound_get(b, "state")?)? as usize;
        let nbt = nbt_compound_get(b, "nbt").cloned();
        blocks.push(TBlock { pos, state, nbt });
    }

    let mut entities = Vec::new();
    if let Some(Nbt::List(evs)) = nbt_compound_get(&root, "entities") {
        for e in evs {
            let pos = match nbt_compound_get(e, "pos") {
                Some(Nbt::List(v)) if v.len() >= 3 => {
                    [nbt_f64(&v[0])?, nbt_f64(&v[1])?, nbt_f64(&v[2])?]
                }
                _ => [0.0, 0.0, 0.0],
            };
            if let Some(nbt) = nbt_compound_get(e, "nbt") {
                entities.push(TEntity { pos, nbt: nbt.clone() });
            }
        }
    }

    Some(Template { size, palette, blocks, entities })
}

fn template(name: &str) -> Option<Arc<Template>> {
    let mut cache = templates().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = cache.get(name) {
        return Some(Arc::clone(t));
    }
    let parsed = Arc::new(parse_template(name)?);
    cache.insert(name.to_owned(), Arc::clone(&parsed));
    Some(parsed)
}

// ---------------------------------------------------------------------------
// directions and rotations
// ---------------------------------------------------------------------------

// Minecraft Direction.values() order: DOWN, UP, NORTH, SOUTH, WEST, EAST.
const DIRS: [[i32; 3]; 6] = [
    [0, -1, 0],
    [0, 1, 0],
    [0, 0, -1],
    [0, 0, 1],
    [-1, 0, 0],
    [1, 0, 0],
];
const DIR_NAMES: [&str; 6] = ["down", "up", "north", "south", "west", "east"];
const DOWN: usize = 0;
const UP: usize = 1;
const NORTH: usize = 2;
const SOUTH: usize = 3;
const WEST: usize = 4;
const EAST: usize = 5;

fn opposite_dir(d: usize) -> usize {
    match d {
        DOWN => UP,
        UP => DOWN,
        NORTH => SOUTH,
        SOUTH => NORTH,
        WEST => EAST,
        _ => WEST,
    }
}

fn add3(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn rotate_dir_index(d: usize, rot: Rot) -> usize {
    match rot {
        Rot::None => d,
        Rot::Cw90 => match d {
            NORTH => EAST,
            EAST => SOUTH,
            SOUTH => WEST,
            WEST => NORTH,
            _ => d,
        },
        Rot::Cw180 => match d {
            NORTH => SOUTH,
            SOUTH => NORTH,
            EAST => WEST,
            WEST => EAST,
            _ => d,
        },
        Rot::Ccw90 => match d {
            NORTH => WEST,
            WEST => SOUTH,
            SOUTH => EAST,
            EAST => NORTH,
            _ => d,
        },
    }
}

fn rotate_dir_name(name: &str, rot: Rot) -> &'static str {
    let idx = match name {
        "down" => Some(DOWN),
        "up" => Some(UP),
        "north" => Some(NORTH),
        "south" => Some(SOUTH),
        "west" => Some(WEST),
        "east" => Some(EAST),
        _ => None,
    };
    match idx {
        Some(i) => DIR_NAMES[rotate_dir_index(i, rot)],
        None => "north",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rot {
    None,
    Cw90,
    Cw180,
    Ccw90,
}

impl Rot {
    fn from_index(i: i32) -> Self {
        match i {
            1 => Rot::Cw90,
            2 => Rot::Cw180,
            3 => Rot::Ccw90,
            _ => Rot::None,
        }
    }
    fn index(self) -> i32 {
        match self {
            Rot::None => 0,
            Rot::Cw90 => 1,
            Rot::Cw180 => 2,
            Rot::Ccw90 => 3,
        }
    }
    /// `StructureTemplate.rotate(BlockPos)` around the origin.
    fn block(self, p: [i32; 3]) -> [i32; 3] {
        match self {
            Rot::None => p,
            Rot::Cw90 => [-p[2], p[1], p[0]],
            Rot::Cw180 => [-p[0], p[1], -p[2]],
            Rot::Ccw90 => [p[2], p[1], -p[0]],
        }
    }
    fn point(self, p: [f64; 3]) -> [f64; 3] {
        match self {
            Rot::None => p,
            Rot::Cw90 => [-p[2], p[1], p[0]],
            Rot::Cw180 => [-p[0], p[1], -p[2]],
            Rot::Ccw90 => [p[2], p[1], -p[0]],
        }
    }
    fn dir(self, d: usize) -> usize {
        rotate_dir_index(d, self)
    }
}

// ---------------------------------------------------------------------------
// local block states and the SculkersLairProcessor port
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct StateKey {
    id: &'static str,
    props: Vec<(String, String)>,
}

fn air_state() -> StateKey {
    StateKey { id: "minecraft:air", props: Vec::new() }
}

fn sculk_state() -> StateKey {
    StateKey { id: "minecraft:sculk", props: Vec::new() }
}

fn catalyst_state() -> StateKey {
    StateKey { id: "minecraft:sculk_catalyst", props: Vec::new() }
}

fn prop<'a>(s: &'a StateKey, key: &str) -> Option<&'a str> {
    s.props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn set_prop(props: &mut Vec<(String, String)>, key: &str, value: &str) {
    if let Some(slot) = props.iter_mut().find(|(k, _)| k == key) {
        slot.1 = value.to_owned();
    } else {
        props.push((key.to_owned(), value.to_owned()));
    }
}

fn is_air_state(s: &StateKey) -> bool {
    matches!(s.id, "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air")
}

fn has_fluid(s: &StateKey) -> bool {
    s.id == "the_sift:ichor"
        || prop(s, "waterlogged") == Some("true")
        || prop(s, "ichorlogged") == Some("true")
}

fn can_be_replaced(s: &StateKey) -> bool {
    is_air_state(s)
        || matches!(
            s.id,
            "minecraft:sculk_vein"
                | "the_sift:soulshale_growth"
                | "the_sift:grim_bush"
                | "the_sift:healthy_sculk_sprouts"
                | "the_sift:whisperbloom"
        )
}

fn is_exposed_state(s: &StateKey) -> bool {
    !has_fluid(s) && (is_air_state(s) || can_be_replaced(s))
}

fn is_face_sturdy(s: &StateKey, face: usize) -> bool {
    if has_fluid(s) || is_air_state(s) || can_be_replaced(s) {
        return false;
    }
    if s.id.ends_with("_slab") {
        return match face {
            UP | DOWN => true,
            _ => prop(s, "type") == Some("double"),
        };
    }
    if s.id.ends_with("_stairs") {
        return false;
    }
    if s.id.ends_with("_wall") {
        return matches!(face, UP | DOWN);
    }
    true
}

fn rotate_state(key: &StateKey, rot: Rot) -> StateKey {
    if rot == Rot::None || key.props.is_empty() {
        return key.clone();
    }
    let mut props = Vec::with_capacity(key.props.len());
    for (k, v) in &key.props {
        match k.as_str() {
            "facing" => {
                let dir = match v.as_str() {
                    "down" => DOWN,
                    "up" => UP,
                    "north" => NORTH,
                    "south" => SOUTH,
                    "west" => WEST,
                    _ => EAST,
                };
                props.push(("facing".to_owned(), DIR_NAMES[rotate_dir_index(dir, rot)].to_owned()));
            }
            "axis" => {
                let nv = match (rot, v.as_str()) {
                    (Rot::Cw90 | Rot::Ccw90, "x") => "z",
                    (Rot::Cw90 | Rot::Ccw90, "z") => "x",
                    _ => v.as_str(),
                };
                props.push(("axis".to_owned(), nv.to_owned()));
            }
            "rotation" => {
                if let Ok(n) = v.parse::<i32>() {
                    if (0..16).contains(&n) {
                        let add = match rot {
                            Rot::None => 0,
                            Rot::Cw90 => 4,
                            Rot::Cw180 => 8,
                            Rot::Ccw90 => 12,
                        };
                        props.push(("rotation".to_owned(), ((n + add) & 15).to_string()));
                        continue;
                    }
                }
                props.push((k.clone(), v.clone()));
            }
            "north" | "south" | "west" | "east" => {
                props.push((rotate_dir_name(k, rot).to_owned(), v.clone()));
            }
            _ => props.push((k.clone(), v.clone())),
        }
    }
    StateKey { id: key.id, props }
}

fn terrain_hash(mut value: i64) -> i64 {
    value = (value ^ (((value as u64) >> 30) as i64)).wrapping_mul(-4658895280553007687i64);
    value = (value ^ (((value as u64) >> 27) as i64)).wrapping_mul(-7723592293110705685i64);
    value ^ (((value as u64) >> 31) as i64)
}

fn block_hash(p: [i32; 3], seed: i64) -> u64 {
    terrain_hash(
        (seed as u64)
            .wrapping_add((p[0] as i64 as u64).wrapping_mul(-7046029254386353131i64 as u64))
            .wrapping_add((p[1] as i64 as u64).wrapping_mul(7146057691288625177u64))
            .wrapping_add((p[2] as i64 as u64).wrapping_mul(-7723592293110705685i64 as u64))
            as i64,
    ) as u64
}

fn corner(seed: i64, x: i32, y: i32, z: i32) -> f64 {
    let h = (seed as u64)
        .wrapping_add((x as i64 as u64).wrapping_mul(-7046029254386353131i64 as u64))
        .wrapping_add((y as i64 as u64).wrapping_mul(7146057691288625177u64))
        .wrapping_add((z as i64 as u64).wrapping_mul(-7723592293110705685i64 as u64));
    let h = terrain_hash(h as i64) as u64;
    ((h >> 11) as f64) * 2.220446049250313e-16 - 1.0
}

fn fade(t: f64) -> f64 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(t: f64, a: f64, b: f64) -> f64 {
    a + (b - a) * t
}

fn organic_sample(seed: i64, x: f64, y: f64, z: f64) -> f64 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let iz = z.floor() as i32;
    let tx = fade(x - ix as f64);
    let ty = fade(y - iy as f64);
    let tz = fade(z - iz as f64);
    let a = lerp(tx, corner(seed, ix, iy, iz), corner(seed, ix + 1, iy, iz));
    let b = lerp(tx, corner(seed, ix, iy + 1, iz), corner(seed, ix + 1, iy + 1, iz));
    let c = lerp(tx, corner(seed, ix, iy, iz + 1), corner(seed, ix + 1, iy, iz + 1));
    let d = lerp(tx, corner(seed, ix, iy + 1, iz + 1), corner(seed, ix + 1, iy + 1, iz + 1));
    lerp(tz, lerp(ty, a, b), lerp(ty, c, d))
}

fn dist2(a: [i32; 3], b: [i32; 3]) -> f64 {
    let dx = f64::from(a[0] - b[0]);
    let dy = f64::from(a[1] - b[1]);
    let dz = f64::from(a[2] - b[2]);
    dx * dx + dy * dy + dz * dz
}

fn is_air_at(states: &HashMap<[i32; 3], StateKey>, p: [i32; 3]) -> bool {
    states.get(&p).is_some_and(is_air_state)
}

fn is_exposed_at(states: &HashMap<[i32; 3], StateKey>, p: [i32; 3]) -> bool {
    states.get(&p).is_some_and(is_exposed_state)
}

#[derive(Clone, Copy)]
struct Lobe {
    radii: [f64; 3],
    priority: i32,
    axis: usize,
    area: f64,
}

fn priority_face(face: usize) -> i32 {
    match face {
        UP => 0,
        DOWN => 2,
        _ => 1,
    }
}

fn run_axis(
    p: [i32; 3],
    dir: usize,
    normal: usize,
    surface: &HashSet<[i32; 3]>,
    states: &HashMap<[i32; 3], StateKey>,
) -> i32 {
    let mut n = 0;
    while n < 6 {
        let step = n + 1;
        let next = [
            p[0] + DIRS[dir][0] * step,
            p[1] + DIRS[dir][1] * step,
            p[2] + DIRS[dir][2] * step,
        ];
        let mut found = false;
        for s in -1..=1i32 {
            let q = [
                next[0] + DIRS[normal][0] * s,
                next[1] + DIRS[normal][1] * s,
                next[2] + DIRS[normal][2] * s,
            ];
            if surface.contains(&q) {
                let out = add3(q, DIRS[normal]);
                if is_exposed_at(states, out) {
                    found = true;
                    break;
                }
            }
        }
        if !found {
            break;
        }
        n += 1;
    }
    n
}

fn compute_lobe(
    p: [i32; 3],
    surface: &HashSet<[i32; 3]>,
    states: &HashMap<[i32; 3], StateKey>,
) -> Option<Lobe> {
    let mut best: Option<Lobe> = None;
    for face in [UP, NORTH, SOUTH, WEST, EAST, DOWN] {
        if !is_exposed_at(states, add3(p, DIRS[face])) {
            continue;
        }
        let axis = if face == UP || face == DOWN {
            1
        } else if face == NORTH || face == SOUTH {
            2
        } else {
            0
        };
        let mut radii = [1.8, 1.8, 1.8];
        let mut product = 1.0;
        for tangent in 0..3 {
            if tangent == axis {
                continue;
            }
            let positive = match tangent {
                0 => EAST,
                1 => UP,
                _ => SOUTH,
            };
            let a = run_axis(p, positive, face, surface, states);
            let b = run_axis(p, opposite_dir(positive), face, surface, states);
            let radius = (f64::from(a.min(b)) - 0.35).min(3.8);
            radii[tangent] = radius;
            product *= radius;
        }
        if product < 5.5 || radii.iter().any(|&r| r <= 0.0) {
            continue;
        }
        let priority = priority_face(face);
        if let Some(best) = best {
            if priority > best.priority || (priority == best.priority && product <= best.area) {
                continue;
            }
        }
        best = Some(Lobe { radii, priority, axis, area: product });
    }
    best
}

fn fluid_footprint(states: &HashMap<[i32; 3], StateKey>) -> HashSet<[i32; 3]> {
    let mut reach: HashMap<[i32; 3], i32> = HashMap::new();
    let mut queue: VecDeque<([i32; 3], i32)> = VecDeque::new();
    for (pos, state) in states {
        if has_fluid(state) {
            reach.insert(*pos, 7);
            queue.push_back((*pos, 7));
        }
    }
    while let Some((pos, r)) = queue.pop_front() {
        for face in 0..6 {
            if face == UP {
                continue;
            }
            let next = if face == DOWN { 7 } else { r - 1 };
            if next < 0 {
                continue;
            }
            let p = add3(pos, DIRS[face]);
            let Some(state) = states.get(&p) else { continue };
            if !is_air_state(state) && state.id != "minecraft:sculk_vein" {
                continue;
            }
            if reach.get(&p).copied().unwrap_or(-1) >= next {
                continue;
            }
            reach.insert(p, next);
            queue.push_back((p, next));
        }
    }
    reach.into_keys().collect()
}

fn near_wet(wet: &HashSet<[i32; 3]>, p: [i32; 3]) -> bool {
    if wet.contains(&p) {
        return true;
    }
    DIRS.iter().any(|d| wet.contains(&add3(p, *d)))
}

fn apply_processor(states: &mut HashMap<[i32; 3], StateKey>, order: &[[i32; 3]], world_seed: i64) {
    if states.is_empty() {
        return;
    }
    let seed = world_seed ^ 0x5343_554C_4B4C_4149u64 as i64;
    let mut min = [i32::MAX; 3];
    let mut max = [i32::MIN; 3];
    for p in states.keys() {
        for i in 0..3 {
            min[i] = min[i].min(p[i]);
            max[i] = max[i].max(p[i]);
        }
    }
    let wet = fluid_footprint(states);
    let mut stone: HashSet<[i32; 3]> = HashSet::new();
    let mut surface: HashSet<[i32; 3]> = HashSet::new();
    for (&p, state) in states.iter() {
        if p[0] <= min[0] + 1
            || p[0] >= max[0] - 1
            || p[1] <= min[1] + 1
            || p[1] >= max[1] - 1
            || p[2] <= min[2] + 1
            || p[2] >= max[2] - 1
            || has_fluid(state)
            || !matches!(
                state.id,
                "the_sift:soulshale" | "the_sift:soulshale_slab" | "the_sift:soulshale_stairs"
            )
        {
            continue;
        }
        stone.insert(p);
        if DIRS.iter().any(|d| is_exposed_at(states, add3(p, *d))) {
            surface.insert(p);
        }
    }
    let mut surface_sorted: Vec<[i32; 3]> = surface.iter().copied().collect();
    surface_sorted.sort_by_key(|p| block_hash(*p, seed) as i64);

    let mut lobes: HashMap<[i32; 3], Lobe> = HashMap::new();
    for p in &surface_sorted {
        if let Some(lobe) = compute_lobe(*p, &surface, states) {
            lobes.insert(*p, lobe);
        }
    }

    let mut ordered: Vec<[i32; 3]> = surface_sorted.clone();
    ordered.sort_by_key(|p| {
        let pri = lobes.get(p).map_or(3, |l| l.priority);
        (pri, block_hash(*p, seed) as i64)
    });

    let mut visited: HashSet<[i32; 3]> = HashSet::new();
    let mut patches: HashSet<[i32; 3]> = HashSet::new();
    let mut centers: Vec<[i32; 3]> = Vec::new();
    let mut counts = [0usize; 3];
    for &first in &ordered {
        if !visited.insert(first) {
            continue;
        }
        let mut component: Vec<[i32; 3]> = Vec::new();
        let mut queue: VecDeque<[i32; 3]> = VecDeque::new();
        queue.push_back(first);
        while let Some(p) = queue.pop_front() {
            component.push(p);
            for d in DIRS {
                let next = add3(p, d);
                if surface.contains(&next) && visited.insert(next) {
                    queue.push_back(next);
                }
            }
        }
        if component.len() < 12 {
            continue;
        }
        let component_set: HashSet<[i32; 3]> = component.iter().copied().collect();
        let mut count = 0usize;
        let limit_per_comp = if component.len() > 180 { 4 } else { 2 };
        for &center in &ordered {
            if !component_set.contains(&center) {
                continue;
            }
            if centers.iter().any(|c| dist2(*c, center) < 49.0) {
                continue;
            }
            let Some(lobe) = lobes.get(&center) else { continue };
            let kind = lobe.priority as usize;
            let max_kind = if kind == 2 { 1 } else { 2 };
            if counts[kind] >= max_kind {
                continue;
            }
            let dx = lobe.radii[0].ceil() as i32;
            let dy = lobe.radii[1].ceil() as i32;
            let dz = lobe.radii[2].ceil() as i32;
            let mut colony: HashSet<[i32; 3]> = HashSet::new();
            for x in -dx..=dx {
                for y in -dy..=dy {
                    for z in -dz..=dz {
                        let p6 = add3(center, [x, y, z]);
                        if !stone.contains(&p6) {
                            continue;
                        }
                        let distance = f64::from(x * x) / (lobe.radii[0] * lobe.radii[0])
                            + f64::from(y * y) / (lobe.radii[1] * lobe.radii[1])
                            + f64::from(z * z) / (lobe.radii[2] * lobe.radii[2]);
                        let edge = 0.9
                            + 0.16
                                * organic_sample(
                                    seed ^ 0x1F,
                                    f64::from(p6[0]) / 2.9,
                                    f64::from(p6[1]) / 2.9,
                                    f64::from(p6[2]) / 2.9,
                                );
                        if distance < edge {
                            colony.insert(p6);
                        }
                    }
                }
            }
            let mut connected: HashSet<[i32; 3]> = HashSet::new();
            let mut q2: VecDeque<[i32; 3]> = VecDeque::new();
            q2.push_back(center);
            while let Some(p7) = q2.pop_front() {
                if !colony.contains(&p7) || !connected.insert(p7) {
                    continue;
                }
                for d in DIRS {
                    q2.push_back(add3(p7, d));
                }
            }
            if connected.iter().filter(|p| surface.contains(*p)).count() < 12 {
                continue;
            }
            patches.extend(connected);
            centers.push(center);
            counts[kind] += 1;
            count += 1;
            if count >= limit_per_comp {
                break;
            }
        }
    }
    for &p in &patches {
        states.insert(p, sculk_state());
    }

    // Catalysts near patches.
    let mut catalysts: Vec<[i32; 3]> = Vec::new();
    for &block_pos in &surface_sorted {
        let above = add3(block_pos, DIRS[UP]);
        if !is_air_at(states, above) || near_wet(&wet, above) {
            continue;
        }
        let Some(state) = states.get(&block_pos) else { continue };
        if !is_face_sturdy(state, UP) {
            continue;
        }
        if !patches.iter().any(|q| dist2(*q, block_pos) <= 9.0) {
            continue;
        }
        let mut walls = 0;
        for face in [NORTH, SOUTH, WEST, EAST] {
            if !is_air_at(states, add3(above, DIRS[face])) {
                walls += 1;
            }
        }
        if walls < 2
            || catalysts.len() >= 2
            || catalysts.iter().any(|q| dist2(*q, above) < 36.0)
        {
            continue;
        }
        states.insert(above, catalyst_state());
        catalysts.push(above);
    }

    // Vein fringe around patches.
    let mut fringe: HashMap<[i32; 3], i32> = HashMap::new();
    for &p10 in &patches {
        for x in -2..=2i32 {
            for y in -2..=2i32 {
                for z in -2..=2i32 {
                    let d = x * x + y * y + z * z;
                    if d > 5 {
                        continue;
                    }
                    let p = add3(p10, [x, y, z]);
                    fringe.entry(p).and_modify(|v| *v = (*v).min(d)).or_insert(d);
                }
            }
        }
    }

    for &p11 in order {
        let Some(state) = states.get(&p11).cloned() else { continue };
        if (!is_air_state(&state) && state.id != "minecraft:sculk_vein") || has_fluid(&state) {
            continue;
        }
        let existing = state.id == "minecraft:sculk_vein";
        if near_wet(&wet, p11) {
            continue;
        }
        let mut props: Vec<(String, String)> = DIR_NAMES
            .iter()
            .map(|name| ((*name).to_owned(), "false".to_owned()))
            .collect();
        let mut supported = false;
        for face in 0..6 {
            let neighbor = add3(p11, DIRS[face]);
            let Some(support) = states.get(&neighbor) else { continue };
            if has_fluid(support) {
                continue;
            }
            let keep = existing && prop(&state, DIR_NAMES[face]) == Some("true");
            let d = fringe.get(&neighbor).copied().unwrap_or(99);
            let chance = if d == 0 {
                0.2
            } else {
                0.85 - (f64::from(d)).sqrt() * 0.25
            };
            let h = block_hash(neighbor, (seed as u64 ^ face as u64) as i64);
            let roll = ((h >> 11) as f64) * 1.110223e-16;
            if !keep && (d > 5 || !(roll < chance)) {
                continue;
            }
            if !is_face_sturdy(support, opposite_dir(face)) {
                continue;
            }
            set_prop(&mut props, DIR_NAMES[face], "true");
            supported = true;
        }
        if supported {
            states.insert(
                p11,
                StateKey { id: "minecraft:sculk_vein", props },
            );
        } else if existing {
            states.insert(p11, air_state());
        }
    }
}

// ---------------------------------------------------------------------------
// prepared pieces
// ---------------------------------------------------------------------------

struct PreparedBlock {
    pos: [i32; 3],
    state: usize,
    nbt: Option<Nbt>,
}

struct Prepared {
    palette: Vec<StateKey>,
    blocks: Vec<PreparedBlock>,
}

static PREPARED: OnceLock<Mutex<HashMap<(String, i64), Arc<Prepared>>>> = OnceLock::new();

fn prepared(name: &str, world_seed: i64) -> Option<Arc<Prepared>> {
    let cache = PREPARED.get_or_init(Default::default);
    let key = (name.to_owned(), world_seed);
    if let Some(p) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return Some(Arc::clone(p));
    }
    let tpl = template(name)?;
    // Local states with jigsaw blocks replaced by their final state (air in these templates).
    let mut states: HashMap<[i32; 3], StateKey> = HashMap::with_capacity(tpl.blocks.len());
    let mut nbt_at: HashMap<[i32; 3], Nbt> = HashMap::new();
    let mut order: Vec<[i32; 3]> = Vec::with_capacity(tpl.blocks.len());
    for b in &tpl.blocks {
        order.push(b.pos);
        let pal = &tpl.palette[b.state.min(tpl.palette.len().saturating_sub(1))];
        let mut st = StateKey { id: pal.id, props: pal.props.clone() };
        if st.id == "minecraft:jigsaw" {
            let final_id = b
                .nbt
                .as_ref()
                .and_then(|n| nbt_compound_get(n, "final_state"))
                .and_then(nbt_str)
                .unwrap_or("minecraft:air");
            let base = final_id.split('[').next().unwrap_or("minecraft:air");
            st = StateKey {
                id: intern_id(base).unwrap_or("minecraft:air"),
                props: Vec::new(),
            };
        } else if let Some(nbt) = &b.nbt {
            nbt_at.insert(b.pos, nbt.clone());
        }
        states.insert(b.pos, st);
    }
    apply_processor(&mut states, &order, world_seed);
    let prepared = prepare_from_states(&order, &states, &nbt_at);
    let arc = Arc::new(prepared);
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(key, Arc::clone(&arc));
    Some(arc)
}

fn prepare_from_states(
    order: &[[i32; 3]],
    states: &HashMap<[i32; 3], StateKey>,
    nbt_at: &HashMap<[i32; 3], Nbt>,
) -> Prepared {
    let mut palette: Vec<StateKey> = Vec::new();
    let mut index: HashMap<StateKey, usize> = HashMap::new();
    let mut blocks = Vec::with_capacity(order.len());
    for &pos in order {
        let Some(st) = states.get(&pos) else { continue };
        let si = match index.get(st) {
            Some(&i) => i,
            None => {
                let i = palette.len();
                palette.push(st.clone());
                index.insert(st.clone(), i);
                i
            }
        };
        blocks.push(PreparedBlock { pos, state: si, nbt: nbt_at.get(&pos).cloned() });
    }
    Prepared { palette, blocks }
}

// ---------------------------------------------------------------------------
// pieces
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct LairPiece {
    template: String,
    origin: [i32; 3],
    rotation: Rot,
    seed: i64,
    bbox: BoundingBox,
}

fn template_bbox(tpl: &Template, origin: [i32; 3], rot: Rot) -> BoundingBox {
    let mut min = [i32::MAX; 3];
    let mut max = [i32::MIN; 3];
    for b in &tpl.blocks {
        let p = rot.block(b.pos);
        for i in 0..3 {
            let v = origin[i] + p[i];
            min[i] = min[i].min(v);
            max[i] = max[i].max(v);
        }
    }
    if min[0] == i32::MAX {
        return BoundingBox::new(origin, origin);
    }
    BoundingBox::new(min, max)
}

fn make_piece(name: String, origin: [i32; 3], rotation: Rot, seed: i64) -> Option<LairPiece> {
    let tpl = template(&name)?;
    let bbox = template_bbox(&tpl, origin, rotation);
    Some(LairPiece { template: name, origin, rotation, seed, bbox })
}

fn to_tag(n: &Nbt) -> Tag {
    match n {
        Nbt::End => Tag::End,
        Nbt::Byte(v) => Tag::Byte(*v),
        Nbt::Short(v) => Tag::Short(*v),
        Nbt::Int(v) => Tag::Int(*v),
        Nbt::Long(v) => Tag::Long(*v),
        Nbt::Float(v) => Tag::Float(v.to_bits()),
        Nbt::Double(v) => Tag::Double(v.to_bits()),
        Nbt::ByteArray(v) => Tag::ByteArray(v.clone()),
        Nbt::String(v) => Tag::String(v.as_str().into()),
        Nbt::List(v) => Tag::List(v.iter().map(to_tag).collect()),
        Nbt::Compound(v) => Tag::Compound(to_compound_map(v)),
        Nbt::IntArray(v) => Tag::IntArray(v.clone()),
        Nbt::LongArray(v) => Tag::LongArray(v.clone()),
    }
}

fn to_compound_map(map: &BTreeMap<String, Nbt>) -> Compound {
    let mut out = Compound::new();
    for (k, v) in map {
        out.insert(k.as_str().into(), to_tag(v));
    }
    out
}

fn to_compound(n: &Nbt) -> Compound {
    match n {
        Nbt::Compound(map) => to_compound_map(map),
        _ => Compound::new(),
    }
}

impl StructurePiece for LairPiece {
    fn bounding_box(&self) -> BoundingBox {
        self.bbox
    }

    fn post_process(&self, context: &mut dyn PieceContext) -> Result<(), StructureError> {
        let Some(tpl) = template(&self.template) else { return Ok(()) };
        let Some(prep) = prepared(&self.template, self.seed) else { return Ok(()) };
        let chunk_box = context.chunk_box();
        if self.bbox.max[0] < chunk_box.min[0]
            || self.bbox.min[0] > chunk_box.max[0]
            || self.bbox.max[2] < chunk_box.min[2]
            || self.bbox.min[2] > chunk_box.max[2]
            || self.bbox.max[1] < chunk_box.min[1]
            || self.bbox.min[1] > chunk_box.max[1]
        {
            return Ok(());
        }

        // Resolve the prepared palette once (in rotated form).
        let states: Vec<BlockState> = prep
            .palette
            .iter()
            .map(|key| {
                let rotated = rotate_state(key, self.rotation);
                let bk = block_key(rotated.id).unwrap_or_else(|| {
                    block_key("minecraft:air").expect("air block key registered")
                });
                let props: Vec<(&str, &str)> = rotated
                    .props
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                context.state_with(bk, &props)
            })
            .collect();

        for block in &prep.blocks {
            let tp = self.rotation.block(block.pos);
            let pos = [
                self.origin[0] + tp[0],
                self.origin[1] + tp[1],
                self.origin[2] + tp[2],
            ];
            if pos[0] < chunk_box.min[0]
                || pos[0] > chunk_box.max[0]
                || pos[1] < chunk_box.min[1]
                || pos[1] > chunk_box.max[1]
                || pos[2] < chunk_box.min[2]
                || pos[2] > chunk_box.max[2]
            {
                continue;
            }
            let Some(&state) = states.get(block.state) else { continue };
            if context.set_block(pos, state) {
                if let Some(nbt) = &block.nbt {
                    context.block_entity(pos, to_compound(nbt));
                }
            }
        }

        // Template entities.
        let chunk = context.chunk();
        let (cx0, cz0) = (chunk.x * 16, chunk.z * 16);
        for ent in &tpl.entities {
            let tp = self.rotation.point(ent.pos);
            let mut pos = [
                f64::from(self.origin[0]) + tp[0],
                f64::from(self.origin[1]) + tp[1],
                f64::from(self.origin[2]) + tp[2],
            ];
            let bx = pos[0].floor() as i32;
            let bz = pos[2].floor() as i32;
            if bx < cx0 || bx >= cx0 + 16 || bz < cz0 || bz >= cz0 + 16 {
                continue;
            }
            if pos[1] < f64::from(chunk_box.min[1]) || pos[1] > f64::from(chunk_box.max[1]) {
                continue;
            }
            let mut nbt = match &ent.nbt {
                Nbt::Compound(map) => map.clone(),
                _ => continue,
            };
            nbt.insert(
                "Pos".to_owned(),
                Nbt::List(vec![Nbt::Double(pos[0]), Nbt::Double(pos[1]), Nbt::Double(pos[2])]),
            );
            let delta = match self.rotation {
                Rot::Cw90 => 90.0f64,
                Rot::Cw180 => 180.0,
                Rot::Ccw90 => -90.0,
                Rot::None => 0.0,
            };
            if delta != 0.0 {
                if let Some(Nbt::List(rot)) = nbt.get("Rotation").cloned() {
                    if rot.len() >= 2 {
                        if let Some(yaw) = nbt_f64(&rot[0]) {
                            let mut r = rot.clone();
                            r[0] = Nbt::Float(yaw as f32 + delta as f32);
                            nbt.insert("Rotation".to_owned(), Nbt::List(r));
                        }
                    }
                }
            }
            // Paintings keep their wall anchor in `block_pos` and a 2D facing code
            // (SOUTH=0, WEST=1, NORTH=2, EAST=3); rotate both with the piece.
            if let Some(Nbt::IntArray(bp)) = nbt.get("block_pos").cloned() {
                if bp.len() == 3 {
                    let rp = self.rotation.block([bp[0], bp[1], bp[2]]);
                    nbt.insert(
                        "block_pos".to_owned(),
                        Nbt::IntArray(vec![
                            self.origin[0] + rp[0],
                            self.origin[1] + rp[1],
                            self.origin[2] + rp[2],
                        ]),
                    );
                }
            }
            let facing_rot = match self.rotation {
                Rot::None => 0,
                Rot::Cw90 => 1,
                Rot::Cw180 => 2,
                Rot::Ccw90 => 3,
            };
            if facing_rot != 0 {
                match nbt.get("facing").cloned() {
                    Some(Nbt::Int(v)) => {
                        nbt.insert("facing".to_owned(), Nbt::Int((v + facing_rot) & 3));
                    }
                    Some(Nbt::Byte(v)) => {
                        nbt.insert("facing".to_owned(), Nbt::Byte((v + facing_rot as i8) & 3));
                    }
                    _ => {}
                }
            }
            nbt.insert("horizon:finalize".to_owned(), Nbt::Byte(1));
            let _ = &mut pos;
            context.entity(to_compound(&Nbt::Compound(nbt)));
        }
        Ok(())
    }

    fn add_additional_save_data(&self, tag: &mut Compound) {
        tag.insert("Template".into(), Tag::String(self.template.as_str().into()));
        tag.insert("Origin".into(), Tag::IntArray(self.origin.to_vec()));
        tag.insert("Rotation".into(), Tag::Int(self.rotation.index()));
        tag.insert("Seed".into(), Tag::Long(self.seed));
    }
}

// ---------------------------------------------------------------------------
// structure type
// ---------------------------------------------------------------------------

struct LairStructure;

fn permutation(size: i32, random: &mut dyn StructureRandom) -> Vec<i32> {
    let mut result: Vec<i32> = (1..=size).collect();
    let mut i = size - 1;
    while i > 0 {
        let j = random.next_int_bound(i + 1);
        result.swap(i as usize, j as usize);
        i -= 1;
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn join_piece(
    pieces: &mut Vec<LairPiece>,
    parent_index: usize,
    exit: [i32; 3],
    facing: usize,
    element: String,
    entrance: [i32; 3],
    entrance_facing: usize,
    seed: i64,
) {
    let Some(parent) = pieces.get(parent_index) else { return };
    let parent_rot = parent.rotation;
    let parent_origin = parent.origin;
    let world_facing = parent_rot.dir(facing);
    let mut rotation = Rot::None;
    for candidate in [Rot::None, Rot::Cw90, Rot::Cw180, Rot::Ccw90] {
        if candidate.dir(entrance_facing) == opposite_dir(world_facing) {
            rotation = candidate;
            break;
        }
    }
    let rotated_exit = parent_rot.block(exit);
    let rotated_entrance = rotation.block(entrance);
    let origin = [
        parent_origin[0] + rotated_exit[0] + DIRS[world_facing][0] - rotated_entrance[0],
        parent_origin[1] + rotated_exit[1] + DIRS[world_facing][1] - rotated_entrance[1],
        parent_origin[2] + rotated_exit[2] + DIRS[world_facing][2] - rotated_entrance[2],
    ];
    if let Some(piece) = make_piece(element, origin, rotation, seed) {
        pieces.push(piece);
    }
}

impl StructureType for LairStructure {
    fn find_generation_point(&self, context: &mut dyn GenerationContext) -> Option<FoundStructure> {
        let chunk = context.chunk();
        let seed = context.seed();
        let random = context.random();
        let origin = [chunk.x * 16, 24 + random.next_int_bound(17), chunk.z * 16];
        let corridors = permutation(6, random);
        let connectors = permutation(4, random);
        let rooms = permutation(6, random);

        let element = |stem: &str, crowded: bool| {
            if crowded {
                format!("{stem}_crowded")
            } else {
                stem.to_owned()
            }
        };

        let mut pieces: Vec<LairPiece> = Vec::new();
        let root_name = element(&format!("first_corridor_{}", corridors[0]), random.next_boolean());
        let rotation = Rot::from_index(random.next_int_bound(4));
        let root = make_piece(root_name, origin, rotation, seed)?;
        pieces.push(root);

        join_piece(
            &mut pieces,
            0,
            [4, 6, 16],
            SOUTH,
            "first_corridor_ending_1".to_owned(),
            [5, 6, 0],
            NORTH,
            seed,
        );
        join_piece(
            &mut pieces,
            0,
            [4, 5, 0],
            NORTH,
            element(&format!("first_connector_{}", connectors[0]), random.next_boolean()),
            [5, 5, 11],
            SOUTH,
            seed,
        );
        join_piece(
            &mut pieces,
            2,
            [11, 5, 6],
            EAST,
            element(&format!("second_corridor_{}", corridors[1]), random.next_boolean()),
            [5, 5, 16],
            SOUTH,
            seed,
        );
        join_piece(
            &mut pieces,
            3,
            [4, 5, 0],
            NORTH,
            element(&format!("third_corridor_{}", corridors[2]), random.next_boolean()),
            [5, 5, 16],
            SOUTH,
            seed,
        );
        join_piece(
            &mut pieces,
            4,
            [6, 5, 0],
            NORTH,
            element(&format!("second_connector_{}", connectors[1]), random.next_boolean()),
            [6, 5, 11],
            SOUTH,
            seed,
        );
        join_piece(
            &mut pieces,
            5,
            [0, 5, 6],
            WEST,
            element("monarch_room_1", random.next_boolean()),
            [18, 5, 27],
            SOUTH,
            seed,
        );
        for index in 0..3 {
            let mirrored = index == 2;
            let parent = [0usize, 3, 4][index];
            let exit = [if mirrored { 10 } else { 0 }, 5, 8];
            let facing = if mirrored { EAST } else { WEST };
            let stem = format!(
                "mini_room_{}{}",
                rooms[index],
                if index == 0 { "_treasure" } else { "" }
            );
            join_piece(
                &mut pieces,
                parent,
                exit,
                facing,
                element(&stem, random.next_boolean()),
                [17, 5, 8],
                EAST,
                seed,
            );
        }

        // Java rejects the whole start when any two piece boxes intersect.
        for i in 0..pieces.len() {
            for j in (i + 1)..pieces.len() {
                let a = pieces[i].bbox;
                let b = pieces[j].bbox;
                let intersects = a.max[0] >= b.min[0]
                    && a.min[0] <= b.max[0]
                    && a.max[1] >= b.min[1]
                    && a.min[1] <= b.max[1]
                    && a.max[2] >= b.min[2]
                    && a.min[2] <= b.max[2];
                if intersects {
                    return None;
                }
            }
        }

        Some(FoundStructure {
            position: origin,
            pieces: pieces
                .into_iter()
                .map(|p| Arc::new(p) as Arc<dyn StructurePiece>)
                .collect(),
        })
    }

    fn load_piece(
        &self,
        _metadata: &dyn BlockMetadata,
        tag: &Compound,
    ) -> Result<Arc<dyn StructurePiece>, StructureError> {
        let template = match tag.get(&"Template".into()) {
            Some(Tag::String(s)) => s.to_string_lossy(),
            _ => return Err(StructureError("lair piece missing Template".into())),
        };
        let origin = match tag.get(&"Origin".into()) {
            Some(Tag::IntArray(v)) if v.len() == 3 => [v[0], v[1], v[2]],
            _ => return Err(StructureError("lair piece missing Origin".into())),
        };
        let rotation = match tag.get(&"Rotation".into()) {
            Some(Tag::Int(v)) => Rot::from_index(*v),
            _ => return Err(StructureError("lair piece missing Rotation".into())),
        };
        let seed = match tag.get(&"Seed".into()) {
            Some(Tag::Long(v)) => *v,
            _ => 0,
        };
        let piece = make_piece(template, origin, rotation, seed)
            .ok_or_else(|| StructureError("lair piece template missing".into()))?;
        Ok(Arc::new(piece))
    }
}

// Silence the unused warning on hash3 import if the pack changes.
