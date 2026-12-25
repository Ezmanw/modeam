//! Block pictures for the launcher's own UI, read from the player's installed game.
//! Nothing from Minecraft is shipped with the launcher.

use anyhow::{Context, Result, bail};
use image::{Rgba, RgbaImage, imageops};
use serde_json::Value;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use zip::ZipArchive;

enum Source {
    Zip(Box<ZipArchive<File>>),
    Dir(PathBuf),
}

impl Source {
    fn open(path: &Path) -> Result<Self> {
        if path.is_dir() {
            return Ok(Self::Dir(path.to_path_buf()));
        }
        let f = File::open(path).with_context(|| format!("can't open {}", path.display()))?;
        let zip = ZipArchive::new(f).with_context(|| format!("{} isn't a texture pack", path.display()))?;
        Ok(Self::Zip(Box::new(zip)))
    }

    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        match self {
            Self::Dir(d) => fs::read(crate::paths::safe_join(d, name).ok()?).ok(),
            Self::Zip(z) => {
                let mut out = Vec::new();
                z.by_name(name).ok()?.read_to_end(&mut out).ok()?;
                Some(out)
            }
        }
    }
}

/// The three sides of a block that are visible in the launcher's isometric view.
pub struct Faces {
    pub top: RgbaImage,
    pub left: RgbaImage,
    pub right: RgbaImage,
}

/// Texture packs layered over the game's own files. A block a pack doesn't cover falls through.
pub struct Textures {
    sources: Vec<Source>,
}

impl Textures {
    /// `packs` are zips or folders, highest priority first. `client_jar` should be 1.13 or newer.
    pub fn open(client_jar: &Path, packs: &[PathBuf]) -> Result<Self> {
        // A texture pack that was since deleted or is damaged just doesn't apply.
        let mut sources: Vec<Source> = packs.iter().filter_map(|p| Source::open(p).ok()).collect();
        sources.push(Source::open(client_jar)?);
        Ok(Self { sources })
    }

    /// Blocks that can be drawn as a full cube, for the block picker.
    pub fn blocks(&mut self) -> Vec<String> {
        let Some(Source::Zip(jar)) = self.sources.last() else { return Vec::new() };
        let mut ids: Vec<String> = jar
            .file_names()
            .filter_map(|n| n.strip_prefix("assets/minecraft/blockstates/")?.strip_suffix(".json"))
            .map(str::to_string)
            .collect();
        ids.sort();
        ids.retain(|id| self.model(id).is_ok_and(|(_, elements)| elements.iter().any(is_full_cube)));
        ids
    }

    pub fn faces(&mut self, block: &str) -> Result<Faces> {
        let (textures, elements) = self.model(block)?;
        let tint = if block.contains("leaves") { [0x77, 0xAB, 0x2F] } else { [0x91, 0xBD, 0x59] };
        let mut out = Vec::new();
        for side in ["up", "south", "east"] {
            let mut img: Option<RgbaImage> = None;
            // Some blocks stack layers, such as the tinted fringe on the side of grass.
            for face in elements.iter().filter(|e| is_full_cube(e)).filter_map(|e| e["faces"].get(side)) {
                let name = resolve(&textures, face["texture"].as_str().unwrap_or_default())
                    .with_context(|| format!("{block} has no {side} texture"))?;
                let mut layer = self.texture(&name)?;
                if face.get("tintindex").is_some() {
                    for Rgba([r, g, b, _]) in layer.pixels_mut() {
                        for (c, t) in [(r, tint[0]), (g, tint[1]), (b, tint[2])] {
                            *c = (*c as u16 * t as u16 / 255) as u8;
                        }
                    }
                }
                img = Some(match img {
                    None => layer,
                    Some(mut base) => {
                        // A texture pack may supply only one of the layers, at another resolution.
                        let w = base.width().max(layer.width());
                        let fit = |i: RgbaImage| match i.width() == w {
                            true => i,
                            false => imageops::resize(&i, w, w, imageops::FilterType::Nearest),
                        };
                        base = fit(base);
                        imageops::overlay(&mut base, &fit(layer), 0, 0);
                        base
                    }
                });
            }
            out.push(img.with_context(|| format!("{block} isn't a full block"))?);
        }
        let mut it = out.into_iter();
        Ok(Faces { top: it.next().unwrap(), left: it.next().unwrap(), right: it.next().unwrap() })
    }

    fn read(&mut self, name: &str) -> Option<Vec<u8>> {
        self.sources.iter_mut().find_map(|s| s.read(name))
    }

    fn json(&mut self, name: &str) -> Result<Value> {
        let data = self.read(name).with_context(|| format!("{name} not found"))?;
        serde_json::from_slice(&data).with_context(|| format!("{name} is damaged"))
    }

    /// Follows a block's model and its parents, returning its textures and shapes.
    fn model(&mut self, block: &str) -> Result<(HashMap<String, String>, Vec<Value>)> {
        let state = self.json(&format!("assets/minecraft/blockstates/{}.json", local(block)?))?;
        let variant = state["variants"].as_object().and_then(|v| v.get("").or(v.values().next()));
        let variant = variant.with_context(|| format!("{block} has no simple model"))?;
        let variant = variant.get(0).unwrap_or(variant);
        let mut next = variant["model"].as_str().map(str::to_string);

        let (mut textures, mut elements) = (HashMap::new(), Vec::new());
        for _ in 0..16 {
            let Some(name) = next else { break };
            if name.starts_with("builtin/") {
                break;
            }
            let m = self.json(&format!("assets/minecraft/models/{}.json", local(&name)?))?;
            for (k, v) in m["textures"].as_object().into_iter().flatten() {
                // Either a plain name, or an object with the name in `sprite`.
                if let Some(v) = v.as_str().or(v["sprite"].as_str()) {
                    textures.entry(k.clone()).or_insert_with(|| v.to_string()); // children win
                }
            }
            if let (true, Some(e)) = (elements.is_empty(), m["elements"].as_array()) {
                elements = e.clone();
            }
            next = m["parent"].as_str().map(str::to_string);
        }
        Ok((textures, elements))
    }

    fn texture(&mut self, name: &str) -> Result<RgbaImage> {
        let path = format!("assets/minecraft/textures/{}.png", local(name)?);
        let data = self.read(&path).with_context(|| format!("{path} not found"))?;
        let img = image::load_from_memory_with_format(&data, image::ImageFormat::Png)
            .with_context(|| format!("{path} is damaged"))?
            .to_rgba8();
        // Animated textures are a tall strip of frames; the first one will do.
        let side = img.width().min(img.height());
        Ok(imageops::crop_imm(&img, 0, 0, side, side).to_image())
    }
}

fn local(name: &str) -> Result<&str> {
    match name.split_once(':') {
        None => Ok(name),
        Some(("minecraft", n)) => Ok(n),
        Some(_) => bail!("{name} comes from a mod, which isn't supported yet"),
    }
}

fn resolve(textures: &HashMap<String, String>, name: &str) -> Option<String> {
    let mut name = name.to_string();
    for _ in 0..16 {
        match name.strip_prefix('#') {
            None => return Some(name).filter(|n| !n.is_empty()),
            Some(k) => name = textures.get(k)?.clone(),
        }
    }
    None
}

fn is_full_cube(e: &Value) -> bool {
    let is = |v: &Value, n: f64| v.as_array().is_some_and(|a| a.len() == 3 && a.iter().all(|x| x.as_f64() == Some(n)));
    is(&e["from"], 0.0) && is(&e["to"], 16.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn png(px: [u8; 4], w: u32, h: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(w, h, Rgba(px)).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn packs_override_and_fall_through() {
        let d = tempfile::tempdir().unwrap();
        let jar = d.path().join("client.jar");
        let mut z = zip::ZipWriter::new(File::create(&jar).unwrap());
        let mut add = |n: &str, data: &[u8]| {
            z.start_file(format!("assets/minecraft/{n}"), zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(data).unwrap();
        };
        add("blockstates/b.json", br#"{"variants":{"":[{"model":"minecraft:block/b"}]}}"#);
        add("blockstates/torch.json", br#"{"variants":{"":{"model":"block/torch"}}}"#);
        add("models/block/torch.json", br#"{"elements":[{"from":[7,0,7],"to":[9,10,9],"faces":{}}]}"#);
        add("models/block/b.json", br##"{"parent":"block/cube","textures":{"top":"block/t","side":"block/s"}}"##);
        add("models/block/cube.json", br##"{"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{
            "up":{"texture":"#top"},"south":{"texture":"#side"},"east":{"texture":"#side"}}}]}"##);
        add("textures/block/t.png", &png([1, 1, 1, 255], 16, 48)); // animated
        add("textures/block/s.png", &png([2, 2, 2, 255], 16, 16));
        z.finish().unwrap();

        let pack = d.path().join("pack");
        fs::create_dir_all(pack.join("assets/minecraft/textures/block")).unwrap();
        fs::write(pack.join("assets/minecraft/textures/block/s.png"), png([9, 9, 9, 255], 32, 32)).unwrap();

        let mut t = Textures::open(&jar, &[pack]).unwrap();
        assert_eq!(t.blocks(), ["b"]);
        let f = t.faces("minecraft:b").unwrap();
        assert_eq!((f.top.dimensions(), f.top.get_pixel(0, 0).0[0]), ((16, 16), 1));
        assert_eq!((f.left.dimensions(), f.left.get_pixel(0, 0).0[0]), ((32, 32), 9));
        assert!(t.faces("torch").is_err());
    }
}
