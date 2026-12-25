//! The islands Modeam makes up for packs that don't have a hand-built one.

use crate::pack::Scenery;
use crate::scene::Blocks;

/// Every block an island may use besides the player's chosen one.
pub const BLOCKS: &[&str] = &[
    "dirt", "stone", "gold_ore", "oak_log", "oak_leaves", "pumpkin", "netherrack", "blackstone", "nether_gold_ore",
    "magma_block", "shroomlight", "packed_ice", "blue_ice", "diamond_ore", "bricks", "deepslate", "copper_block",
    "oxidized_copper", "glowstone",
];

pub struct Look {
    pub background: [u8; 3],
    pub dark: bool,
    pub block: &'static str,
}

pub fn look(s: Scenery) -> Look {
    let (background, dark, block) = match s {
        Scenery::Meadow => ([124, 196, 212], false, "grass_block"),
        Scenery::Depths => ([58, 18, 32], true, "crimson_nylium"),
        Scenery::Frost => ([38, 67, 122], true, "snow_block"),
        Scenery::City => ([219, 165, 72], false, "cut_copper"),
    };
    Look { background, dark, block }
}

fn rnd(a: i32, b: i32, s: u32) -> f32 {
    let mut h = (a as u32).wrapping_mul(0x9E37_79B1) ^ (b as u32).wrapping_mul(0x85EB_CA77) ^ s.wrapping_mul(0xC2B2_AE3D);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    (h ^ (h >> 15)) as f32 / u32::MAX as f32
}

pub fn generate(scenery: Scenery, block: &str, seed: u32) -> Blocks {
    let (under, rock, ore) = match scenery {
        Scenery::Meadow => ("dirt", "stone", "gold_ore"),
        Scenery::Depths => ("netherrack", "blackstone", "nether_gold_ore"),
        Scenery::Frost => ("packed_ice", "blue_ice", "diamond_ore"),
        Scenery::City => ("bricks", "deepslate", "gold_ore"),
    };
    let mut m = Blocks::new();
    let mut put = |x: i32, y: i32, z: i32, b: &str| {
        m.insert([x, y, z], b.to_string());
    };
    for x in 0..9 {
        for y in 0..9 {
            let d = ((x - 4) as f32).hypot((y - 4) as f32) + rnd(x, y, seed) * 0.9;
            if d > 5.0 {
                continue;
            }
            let hill = (2.6 - ((x - 2) as f32).hypot((y - 2) as f32) * 0.7).round().max(0.0) as i32;
            let h = if scenery == Scenery::City { 0 } else { hill };
            let depth = ((5.0 - d) * 1.1).round() as i32;
            for z in -depth - 1..=h {
                let deep = if rnd(x * 3 + z, y, seed) > 0.88 { ore } else { rock };
                put(x, y, z, if z == h { block } else if z > h - 2 { under } else { deep });
            }
            if scenery == Scenery::Depths && (x + y == 9 || x + y == 10) && h == 0 {
                put(x, y, 0, "magma_block");
            }
        }
    }
    let mut tower = |x, y, h, f: &dyn Fn(i32) -> &'static str| (1..=h).for_each(|z| put(x, y, z, f(z)));
    match scenery {
        Scenery::Meadow => {
            tower(5, 5, 4, &|_| "oak_log");
            tower(7, 4, 1, &|_| "pumpkin");
            for x in 3..8i32 {
                for y in 3..8i32 {
                    for z in 4..7 {
                        if (x - 5).abs() + (y - 5).abs() + (z - 4) < 4 {
                            put(x, y, z, "oak_leaves");
                        }
                    }
                }
            }
        }
        Scenery::Depths => {
            for (x, y, h) in [(6, 2, 4), (2, 6, 5), (6, 6, 2)] {
                tower(x, y, h, &|z| if z == h { "shroomlight" } else { "blackstone" });
            }
        }
        Scenery::Frost => {
            for (x, y, h) in [(6, 3, 5), (5, 3, 3), (6, 4, 3), (3, 6, 4), (7, 5, 2)] {
                tower(x, y, h, &|_| "packed_ice");
            }
        }
        Scenery::City => {
            for (x, y, h, b) in [(2, 2, 7, "copper_block"), (3, 2, 5, "copper_block"), (2, 5, 4, "bricks"),
                (5, 3, 3, "oxidized_copper"), (5, 2, 3, "oxidized_copper"), (6, 6, 2, "bricks")] {
                tower(x, y, h, &|z| if z % 2 == 0 && z < h { "glowstone" } else { b });
            }
        }
    }
    m
}
