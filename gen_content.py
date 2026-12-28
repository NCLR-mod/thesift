#!/usr/bin/env python3
"""Generate Horizon content declarations for The Sift from the carried assets/data."""
import json, os, glob

ROOT = os.path.dirname(os.path.abspath(__file__))
ASSETS = os.path.join(ROOT, "assets", "the_sift")
HORIZON = os.path.join(ROOT, "data", "the_sift", "horizon")

blocks = sorted(os.path.splitext(os.path.basename(p))[0] for p in glob.glob(os.path.join(ASSETS, "blockstates", "*.json")))
items = sorted(os.path.splitext(os.path.basename(p))[0] for p in glob.glob(os.path.join(ASSETS, "items", "*.json")))
item_set = set(items)
block_set = set(blocks)

# ---------------------------------------------------------------------------
# entity types
# ---------------------------------------------------------------------------
# name -> (template, max_health, movement_speed)
ENTITIES = {
    "singer":        ("minecraft:witch",     60.0, 0.28),
    "echo_golem":    ("minecraft:iron_golem",100.0, 0.25),
    "dark_sniffer":  ("minecraft:sniffer",   80.0, 0.20),
    "blub":          ("minecraft:frog",      12.0, 0.22),
    "seedling":      ("minecraft:rabbit",    10.0, 0.25),
    "scavenger":     ("minecraft:zombie",    30.0, 0.24),
    "stalker":       ("minecraft:zombie",    40.0, 0.26),
    "nuzzle":        ("minecraft:cow",       20.0, 0.20),
    "slabber":       ("minecraft:sheep",     28.0, 0.22),
    "nester":        ("minecraft:chicken",   18.0, 0.25),
    "pollinator":    ("minecraft:bee",       16.0, 0.30),
    "monarch":       ("minecraft:phantom",  300.0, 0.32),
    "monarch_echo":  ("minecraft:phantom",  200.0, 0.32),
    "siftite_return":("minecraft:vex",       10.0, 0.40),
}
spawn_eggs = sorted(i for i in items if i.endswith("_spawn_egg"))

# ---------------------------------------------------------------------------
# blocks
# ---------------------------------------------------------------------------
# The Sift's fluid declaration (`horizon/fluid/ichor.json`) creates the block
# `the_sift:ichor` and the bucket item `the_sift:ichor_bucket` by itself.
FLUID_BLOCKS = {"ichor"}
FLUID_ITEMS = {"ichor_bucket"}

def block_decl(name):
    """Return the Horizon block declaration for a The Sift block id."""
    common = {"template": "minecraft:stone"}
    extra = None   # (state_properties, default_state)

    # special state layouts
    if name == "sift_portal":
        common["template"] = "minecraft:nether_portal"
        common["item"] = False
        extra = ({"active": {"type": "boolean"}}, {"active": "true"})
    elif name == "sonorous_deepslate":
        common["template"] = "minecraft:deepslate"
        extra = ({"mode": {"type": "enum", "values": ["horn", "note"]}}, {"mode": "note"})
    elif name == "royal_sculk":
        common["template"] = "minecraft:sculk"
        extra = ({"active": {"type": "boolean"}}, {"active": "false"})
    elif name in ("siftslate_growth", "soulshale_growth"):
        common["template"] = "minecraft:podzol"
    elif name == "ichor_cauldron":
        common["template"] = "minecraft:water_cauldron"
        common["item"] = False
    elif name == "ichor_snow":
        common["template"] = "minecraft:snow"
    elif name == "blubby_berries_bush":
        common["template"] = "minecraft:lilac"
        extra = ({"grown": {"type": "boolean"}}, {"grown": "false", "half": "lower"})
    elif name == "ichor_glass":
        common["template"] = "minecraft:glass"
    elif name == "ichor_glass_pane":
        common["template"] = "minecraft:glass_pane"
    elif name == "ichor_snow_block":
        common["template"] = "minecraft:snow_block"
    elif name == "soul_block":
        common["template"] = "minecraft:soul_sand"
    elif name == "sift_rubble":
        common["template"] = "minecraft:gravel"
    elif name in ("siftite_block", "charoite_block"):
        common["template"] = "minecraft:iron_block"
    elif name == "sculkflower_crop":
        common["template"] = "minecraft:wheat"
    elif name.startswith("cobbled_"):
        common["template"] = "minecraft:cobblestone"
        if name.endswith("_stairs"): common["template"] = "minecraft:cobblestone_stairs"
        elif name.endswith("_slab"): common["template"] = "minecraft:cobblestone_slab"
        elif name.endswith("_wall"): common["template"] = "minecraft:cobblestone_wall"
    elif name.startswith("siftslate") or name.startswith("soulshale") or name.startswith("polished_") or name.startswith("chiseled_") or name.startswith("reinforced_") or name.endswith("_bricks"):
        if name.endswith("_stairs"): common["template"] = "minecraft:stone_brick_stairs"
        elif name.endswith("_slab"): common["template"] = "minecraft:stone_brick_slab"
        elif name.endswith("_wall"): common["template"] = "minecraft:stone_brick_wall"
        elif "bricks" in name: common["template"] = "minecraft:stone_bricks"
        else: common["template"] = "minecraft:stone"
    elif name.endswith("_ore"):
        common["template"] = "minecraft:coal_ore"

    # wood family (ash_willow_*, overgrown_willow_*)
    if name.startswith("ash_willow") or name.startswith("overgrown_willow"):
        w = "oak"
        for suffix, tpl in [
            ("_wall_hanging_sign", f"minecraft:{w}_wall_hanging_sign"),
            ("_hanging_sign", f"minecraft:{w}_hanging_sign"),
            ("_wall_sign", f"minecraft:{w}_wall_sign"),
            ("_sign", f"minecraft:{w}_sign"),
            ("_shelf", f"minecraft:{w}_shelf"),
            ("_pressure_plate", f"minecraft:{w}_pressure_plate"),
            ("_fence_gate", f"minecraft:{w}_fence_gate"),
            ("_fence", f"minecraft:{w}_fence"),
            ("_trapdoor", f"minecraft:{w}_trapdoor"),
            ("_door", f"minecraft:{w}_door"),
            ("_button", f"minecraft:{w}_button"),
            ("_stairs", f"minecraft:{w}_stairs"),
            ("_slab", f"minecraft:{w}_slab"),
            ("_planks", f"minecraft:{w}_planks"),
            ("_sapling", f"minecraft:{w}_sapling"),
            ("_foliage", "minecraft:oak_leaves"),
            ("_vines_plant", "minecraft:weeping_vines_plant"),
            ("_vines", "minecraft:vine"),
            ("_stripped_log", f"minecraft:stripped_{w}_log"),
            ("_stripped_wood", f"minecraft:stripped_{w}_wood"),
            ("_log", f"minecraft:{w}_log"),
            ("_wood", f"minecraft:{w}_wood"),
        ]:
            if name.endswith(suffix):
                common["template"] = tpl
                break

    # generic plant-ish blocks not covered above
    if common["template"] == "minecraft:stone":
        if any(k in name for k in ("bush", "flower", "bloom", "plant", "growth", "stalks", "roots", "fronds", "chard", "coral", "crop", "sapling")):
            if name == "blubby_berries_bush":
                pass
            elif "roots" in name or "stalks" in name or "fronds" in name or "chard" in name:
                common["template"] = "minecraft:short_grass"
            elif "coral" in name and "bush" in name:
                common["template"] = "minecraft:dead_bush"
            else:
                common["template"] = "minecraft:poppy"
        elif name.endswith("_stairs"):
            common["template"] = "minecraft:stone_stairs"
        elif name.endswith("_slab"):
            common["template"] = "minecraft:stone_slab"
        elif name.endswith("_wall"):
            common["template"] = "minecraft:cobblestone_wall"

    if extra:
        common["state_properties"] = extra[0]
        common["default_state"] = extra[1]
    common["item"] = name in item_set
    return common

# ---------------------------------------------------------------------------
# items
# ---------------------------------------------------------------------------
TOOL_TEMPLATES = {
    "pickaxe": "minecraft:iron_pickaxe",
    "axe": "minecraft:iron_axe",
    "shovel": "minecraft:iron_shovel",
    "hoe": "minecraft:iron_hoe",
    "sword": "minecraft:iron_sword",
    "spear": "minecraft:iron_sword",
}
ARMOR_TEMPLATES = {
    "helmet": "minecraft:iron_helmet",
    "chestplate": "minecraft:iron_chestplate",
    "leggings": "minecraft:iron_leggings",
    "boots": "minecraft:iron_boots",
}
ARMOR_SLOTS = {"helmet": "head", "chestplate": "chest", "leggings": "legs", "boots": "feet"}
EQUIPMENT_IDS = {"siftite", "sifter_cap", "monarch_elytra"}

def item_decl(name):
    d = {"template": "minecraft:iron_ingot"}
    if name.endswith("_spawn_egg"):
        eid = name[:-len("_spawn_egg")]
        if eid in ENTITIES:
            d = {"template": "minecraft:pig_spawn_egg", "components": {
                "minecraft:entity_data": {"id": f"the_sift:{eid}"},
                "minecraft:item_model": f"the_sift:{name}",
            }}
        return d
    if name.endswith("_boat") or name.endswith("_chest_boat"):
        d["template"] = "minecraft:oak_chest_boat" if name.endswith("_chest_boat") else "minecraft:oak_boat"
        return d
    if name.endswith("_map"):
        d["template"] = "minecraft:filled_map"
        return d
    if name.endswith("_music_disc") or name in ("music_disc_rift", "music_disc_wellspring"):
        d["template"] = "minecraft:music_disc_pigstep"
        return d
    for suffix, tpl in TOOL_TEMPLATES.items():
        if name.endswith("_" + suffix):
            if name.startswith("siftite_"):
                d["template"] = tpl
                d["components"] = {"minecraft:max_damage": 900}
                d["max_stack_size"] = 1
            return d
    for suffix, tpl in ARMOR_TEMPLATES.items():
        if name.endswith("_" + suffix) and name.startswith("siftite_"):
            d["template"] = tpl
            d["components"] = {
                "minecraft:equippable": {"slot": ARMOR_SLOTS[suffix], "asset_id": "the_sift:siftite"},
                "minecraft:max_damage": 500,
            }
            d["max_stack_size"] = 1
            return d
    if name == "monarch_elytra":
        d["template"] = "minecraft:elytra"
        return d
    if name in ("ichor_bottle", "ichor_shard"):
        d["template"] = "minecraft:potion" if name == "ichor_bottle" else "minecraft:amethyst_shard"
        return d
    if name in ("raw_nuzzle_meat", "raw_sifter_meat", "raw_slabber_meat"):
        d["template"] = "minecraft:beef"
        return d
    if name in ("cooked_nuzzle_meat", "cooked_sifter_meat", "cooked_slabber_meat"):
        d["template"] = "minecraft:cooked_beef"
        return d
    if name == "blubby_berries":
        d["template"] = "minecraft:sweet_berries"
        return d
    if name == "sculkflower_seeds":
        d["template"] = "minecraft:wheat_seeds"
        return d
    if name == "sift_rift":
        d["template"] = "minecraft:ender_pearl"
        return d
    if "smithing_template" in name:
        d["template"] = "minecraft:netherite_upgrade_smithing_template"
        return d
    return d

# ---------------------------------------------------------------------------
# write
# ---------------------------------------------------------------------------
for sub in ("block", "item", "entity_type", "creative_tab", "fluid"):
    os.makedirs(os.path.join(HORIZON, sub), exist_ok=True)

# clean stale block/item/entity declarations before regenerating
for sub in ("block", "item", "entity_type", "creative_tab"):
    for p in glob.glob(os.path.join(HORIZON, sub, "*.json")):
        os.remove(p)

for name in blocks:
    if name in FLUID_BLOCKS:
        continue
    with open(os.path.join(HORIZON, "block", name + ".json"), "w") as f:
        json.dump(block_decl(name), f, indent=2, ensure_ascii=False)

for name in items:
    if name in FLUID_ITEMS or name in block_set:
        continue
    d = item_decl(name)
    d.setdefault("components", {})["minecraft:item_model"] = f"the_sift:{name}"
    with open(os.path.join(HORIZON, "item", name + ".json"), "w") as f:
        json.dump(d, f, indent=2, ensure_ascii=False)

ATTACK = {"scavenger": 3.0, "stalker": 5.0, "monarch": 8.0, "monarch_echo": 5.0,
          "singer": 4.0, "seedling": 4.0, "nester": 5.0, "echo_golem": 7.0, "pollinator": 1.5}
for name, (tpl, hp, speed) in ENTITIES.items():
    tex_mod = "monarch" if name == "monarch_echo" else name
    d = {
        "template": tpl,
        "attributes": {
            "minecraft:max_health": hp,
            "minecraft:movement_speed": speed,
            "minecraft:attack_damage": ATTACK.get(name, 2.0),
        },
        "texture": f"the_sift:entity/{tex_mod}/{name}" if name != "monarch" else "the_sift:entity/monarch/monarch",
    }
    with open(os.path.join(HORIZON, "entity_type", name + ".json"), "w") as f:
        json.dump(d, f, indent=2, ensure_ascii=False)

with open(os.path.join(HORIZON, "fluid", "ichor.json"), "w") as f:
    json.dump({"sprite": "the_sift:block/ichor_still", "world": {}}, f, indent=2)

block_ids = [f"the_sift:{b}" for b in blocks if b not in FLUID_BLOCKS]
item_ids = [f"the_sift:{i}" for i in items if i not in FLUID_ITEMS and not i.endswith("_spawn_egg")]
egg_ids = [f"the_sift:{i}" for i in spawn_eggs]
tabs = [
    ("sift_blocks", "The Sift: Blocks", block_ids[0] if block_ids else "the_sift:ichor_bucket", block_ids),
    ("sift_items", "The Sift: Items", item_ids[0] if item_ids else "the_sift:blubby_berries", item_ids + egg_ids),
]
for name, title, icon, ids in tabs:
    with open(os.path.join(HORIZON, "creative_tab", name + ".json"), "w") as f:
        json.dump({"title": title, "icon": icon, "items": ids}, f, indent=2, ensure_ascii=False)

print(f"blocks={len(glob.glob(os.path.join(HORIZON,'block','*.json')))} items={len(glob.glob(os.path.join(HORIZON,'item','*.json')))} entities={len(ENTITIES)} tabs={len(tabs)}")
