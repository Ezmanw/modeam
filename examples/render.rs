//! cargo run --release --example render CLIENT_JAR OUT_DIR
use modeam_core::{font::Word, islands, pack::Scenery, scene::*, textures::Textures};
use std::{collections::HashMap, path::Path, time::Instant};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let mut tex = Textures::open(Path::new(&a[1]), &[])?;
    let mut mats = HashMap::new();
    for b in islands::BLOCKS.iter().copied().chain(["grass_block", "crimson_nylium", "snow_block", "cut_copper"]) {
        mats.insert(b.to_string(), Material::new(b, &tex.faces(b)?));
    }
    for (i, s) in [Scenery::Meadow, Scenery::Depths, Scenery::Frost, Scenery::City].into_iter().enumerate() {
        let look = islands::look(s);
        let blocks = islands::generate(s, look.block, i as u32);
        let t = Instant::now();
        let r = 34.0;
        let img = Scene::new(&blocks, &mats).render(r, ((r * 18.0) as u32, (r * 23.0) as u32), (r * 9.0, r * 10.0));
        println!("{s:?} {:?}", t.elapsed());
        save(img, look.background, &format!("{}/island{i}.png", a[2]))?;
    }
    let w = |s| Word::new(s).unwrap();
    let cube = Cube { material: Material::new("grass_block", &tex.faces("grass_block")?), words: [w("WORLDS"), w("MODS"), w("PLAY")] };
    let shadow = Cube::shadow(312.0);
    for ss in [1, 2] {
        let t = Instant::now();
        let img = cube.render(312.0, &shadow, [0.0, 0.4, 0.6], ss);
        println!("cube x{ss} {:?}", t.elapsed());
        save(img, [124, 196, 212], &format!("{}/cube{ss}.png", a[2]))?;
    }
    save(cube.render(312.0, &shadow, [1.0, 0.0, 0.0], 2), [124, 196, 212], &format!("{}/cube3.png", a[2]))?;
    Ok(())
}

fn save(mut img: image::RgbaImage, bg: [u8; 3], to: &str) -> anyhow::Result<()> {
    for p in img.pixels_mut() {
        let a = 1.0 - p[3] as f32 / 255.0;
        (0..3).for_each(|i| p[i] = (p[i] as f32 + bg[i] as f32 * a).min(255.0) as u8);
        p[3] = 255;
    }
    Ok(img.save(to)?)
}
