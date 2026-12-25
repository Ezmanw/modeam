//! Modeam's "shader": ray-traces small block scenes with sun shadows, soft corners and glow.
//! It takes any set of blocks, so islands can be generated or come from a real world.

use crate::font::Word;
use crate::textures::Faces;
use image::RgbaImage;
use std::collections::HashMap;

/// Half the width of a block seen from the corner, per unit of block height.
const C: f32 = 0.866_025_4;
/// Towards the sun: up, and from the left of the screen.
const SUN: [f32; 3] = [-0.234, 0.561, 0.794];
const SUN_COLOR: [f32; 3] = [1.18, 1.06, 0.86];
const SKY: [f32; 3] = [0.30, 0.35, 0.44];
const GLOW_RANGE: f32 = 6.0;

type V3 = [f32; 3];

struct Tex {
    size: usize,
    px: Vec<[f32; 4]>,
}

impl Tex {
    fn new(img: &RgbaImage) -> Self {
        let lin = |v: u8| (v as f32 / 255.0).powf(2.2);
        let px = img.pixels().map(|p| [lin(p[0]), lin(p[1]), lin(p[2]), p[3] as f32 / 255.0]).collect();
        Self { size: img.width() as usize, px }
    }
    fn at(&self, u: f32, v: f32) -> [f32; 4] {
        let i = |t: f32| ((t * self.size as f32) as usize).min(self.size - 1);
        self.px[i(v) * self.size + i(u)]
    }
}

/// Faces in axis order: right (+x), left (+y), top (+z).
pub struct Material {
    faces: [Tex; 3],
    glow: Option<V3>,
}

impl Material {
    pub fn new(block: &str, f: &Faces) -> Self {
        let faces = [Tex::new(&f.right), Tex::new(&f.left), Tex::new(&f.top)];
        let shines = ["glowstone", "shroomlight", "magma_block", "sea_lantern", "jack_o_lantern", "froglight", "ochre"];
        let glow = shines.iter().any(|s| block.contains(s)).then(|| {
            let t = &faces[2].px;
            let mut c = [0.0; 3];
            for p in t {
                (0..3).for_each(|i| c[i] += p[i] / t.len() as f32);
            }
            let max = c.iter().cloned().fold(0.05, f32::max);
            let strength = if block == "magma_block" { 0.5 } else { 1.0 };
            c.map(|v| v / max * strength)
        });
        Self { faces, glow }
    }
}

pub type Blocks = HashMap<[i32; 3], String>;

pub struct Scene<'a> {
    min: [i32; 3],
    size: [i32; 3],
    cells: Vec<Option<&'a Material>>,
    lights: Vec<([i32; 3], V3)>,
    /// Whether glowing blocks light up the air around them.
    pub halo: bool,
}

struct Hit {
    cell: [i32; 3],
    axis: usize,
    pos: V3,
    color: V3,
    glow: Option<V3>,
}

impl<'a> Scene<'a> {
    pub fn new(blocks: &Blocks, mats: &'a HashMap<String, Material>) -> Self {
        let bound = |f: fn(i32, i32) -> i32, i: usize| blocks.keys().map(|k| k[i]).reduce(f).unwrap_or(0);
        let min = [0, 1, 2].map(|i| bound(i32::min, i));
        let size = [0, 1, 2].map(|i| bound(i32::max, i) - min[i] + 1);
        let mut s = Self { min, size, cells: vec![None; (size[0] * size[1] * size[2]) as usize], lights: vec![], halo: true };
        for (k, name) in blocks {
            let m = mats.get(name);
            let i = s.index(*k).unwrap();
            s.cells[i] = m;
        }
        for (k, name) in blocks {
            // Buried lights can't be seen or light anything.
            let open = [[1, 0, 0], [0, 1, 0], [0, 0, 1], [-1, 0, 0], [0, -1, 0]]
                .iter()
                .any(|d| s.get([k[0] + d[0], k[1] + d[1], k[2] + d[2]]).is_none());
            if let (true, Some(g)) = (open, mats.get(name).and_then(|m| m.glow)) {
                s.lights.push((*k, g));
            }
        }
        s
    }

    fn index(&self, c: [i32; 3]) -> Option<usize> {
        let p = [0, 1, 2].map(|i| c[i] - self.min[i]);
        (0..3).all(|i| p[i] >= 0 && p[i] < self.size[i]).then(|| ((p[2] * self.size[1] + p[1]) * self.size[0] + p[0]) as usize)
    }

    fn get(&self, c: [i32; 3]) -> Option<&'a Material> {
        self.index(c).and_then(|i| self.cells[i])
    }

    /// Steps from block to block along a ray until something solid. Leaves have real holes.
    fn trace(&self, o: V3, d: V3, max: f32) -> Option<Hit> {
        // Skip straight to the scene's edge.
        let (mut near, mut far, mut axis) = (0.0f32, max, 2);
        for i in 0..3 {
            let (lo, hi) = (self.min[i] as f32, (self.min[i] + self.size[i]) as f32);
            if d[i].abs() < 1e-6 {
                if o[i] < lo || o[i] > hi {
                    return None;
                }
                continue;
            }
            let (a, b) = ((lo - o[i]) / d[i], (hi - o[i]) / d[i]);
            if a.min(b) > near {
                near = a.min(b);
                axis = i;
            }
            far = far.min(a.max(b));
        }
        if near >= far {
            return None;
        }
        let start = [0, 1, 2].map(|i| o[i] + d[i] * (near + 1e-4));
        let mut cell = start.map(|v| v.floor() as i32);
        let step = d.map(|v| if v > 0.0 { 1 } else { -1 });
        let delta = d.map(|v| if v.abs() < 1e-6 { f32::INFINITY } else { 1.0 / v.abs() });
        let mut next = [0, 1, 2].map(|i| {
            if d[i].abs() < 1e-6 {
                return f32::INFINITY;
            }
            let edge = cell[i] as f32 + if step[i] > 0 { 1.0 } else { 0.0 };
            (edge - o[i]) / d[i]
        });
        let mut t = near;
        while t < far {
            if let Some(m) = self.get(cell) {
                let p = [0, 1, 2].map(|i| o[i] + d[i] * t);
                let f = [0, 1, 2].map(|i| (p[i] - cell[i] as f32).clamp(0.0, 0.9999));
                let (u, v) = match axis {
                    0 => (0.9999 - f[1], 0.9999 - f[2]),
                    1 => (f[0], 0.9999 - f[2]),
                    _ => (f[0], f[1]),
                };
                let c = m.faces[axis].at(u, v);
                if c[3] > 0.5 {
                    return Some(Hit { cell, axis, pos: p, color: [c[0], c[1], c[2]], glow: m.glow });
                }
            }
            axis = if next[0] < next[1] && next[0] < next[2] { 0 } else if next[1] < next[2] { 1 } else { 2 };
            t = next[axis];
            next[axis] += delta[axis];
            cell[axis] += step[axis];
        }
        None
    }

    /// Darkens creases where blocks meet, smoothly across each face.
    fn corners(&self, h: &Hit) -> f32 {
        let (a, b) = ((h.axis + 1) % 3, (h.axis + 2) % 3);
        let solid = |da: i32, db: i32| {
            let mut c = h.cell;
            c[h.axis] += 1;
            c[a] += da;
            c[b] += db;
            self.get(c).is_some() as i32
        };
        let corner = |da: i32, db: i32| {
            let (s1, s2) = (solid(da, 0), solid(0, db));
            let n = if s1 + s2 == 2 { 3 } else { s1 + s2 + solid(da, db) };
            [1.0, 0.72, 0.52, 0.38][n as usize]
        };
        let (x, y) = (h.pos[a] - h.cell[a] as f32, h.pos[b] - h.cell[b] as f32);
        let lerp = |p: f32, q: f32, t: f32| p + (q - p) * t.clamp(0.0, 1.0);
        lerp(lerp(corner(-1, -1), corner(1, -1), x), lerp(corner(-1, 1), corner(1, 1), x), y)
    }

    /// Returns the lit colour, and how much of it should bleed into a halo.
    fn shade(&self, h: &Hit) -> (V3, V3) {
        if let Some(g) = h.glow {
            let c = h.color.map(|v| v * 1.9);
            let lum = h.color[0] * 0.5 + h.color[1] * 0.4 + h.color[2] * 0.1;
            return (c, [0, 1, 2].map(|i| g[i] * lum));
        }
        let mut from = h.pos;
        from[h.axis] += 0.002;
        let ao = self.corners(h);
        // The shaded side still gets light bounced off its surroundings.
        let mut light = SKY.map(|v| v * ao * [0.95, 1.0, 1.1][h.axis]);
        let facing = SUN[h.axis];
        if facing > 0.0 && self.trace(from, SUN, 64.0).is_none() {
            (0..3).for_each(|i| light[i] += SUN_COLOR[i] * facing);
        }
        for (cell, color) in &self.lights {
            let to = [0, 1, 2].map(|i| cell[i] as f32 + 0.5 - from[i]);
            let dist = (to[0] * to[0] + to[1] * to[1] + to[2] * to[2]).sqrt();
            if dist > GLOW_RANGE || to[h.axis] <= 0.0 {
                continue;
            }
            let dir = to.map(|v| v / dist);
            if self.trace(from, dir, dist).is_some_and(|x| x.cell != *cell) {
                continue;
            }
            let k = 1.9 * dir[h.axis] * (1.0 - dist / GLOW_RANGE).powi(2) / (0.4 + dist * dist * 0.5);
            (0..3).for_each(|i| light[i] += color[i] * k);
        }
        ([0, 1, 2].map(|i| h.color[i] * light[i]), [0.0; 3])
    }

    /// `s` is one block's height in pixels; `center` is where block corner (0,0,0) lands.
    /// The result has premultiplied alpha.
    pub fn render(&self, s: f32, size: (u32, u32), center: (f32, f32)) -> RgbaImage {
        let halo = std::sync::Mutex::new(vec![[0.0f32; 3]; (size.0 * size.1) as usize]);
        let mut img = render(size, 2, |x, y| {
            let (a, b) = ((x - center.0) / (C * s), (y - center.1) / s);
            let far = 200.0;
            let o = [a / 2.0 + far, -a / 2.0 + far, -b + far];
            let h = self.trace(o, [-1.0; 3], 400.0)?;
            let (c, glow) = self.shade(&h);
            if glow != [0.0; 3] {
                let i = (y as u32 * size.0 + x as u32) as usize;
                let mut halo = halo.lock().unwrap();
                (0..3).for_each(|k| halo[i][k] += glow[k] / 4.0);
            }
            Some(c)
        });
        if self.halo && !self.lights.is_empty() {
            add_halo(&mut img, halo.into_inner().unwrap(), (s * 0.55) as usize);
        }
        img
    }
}

/// Runs `f` for `ss` x `ss` points in every pixel, across all CPU cores.
fn render(size: (u32, u32), ss: u32, f: impl Fn(f32, f32) -> Option<V3> + Sync) -> RgbaImage {
    let (w, h) = (size.0.max(1), size.1.max(1));
    let mut buf = vec![0u8; (w * h * 4) as usize];
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let row = (w * 4) as usize;
    let rows = std::sync::Mutex::new(buf.chunks_mut(row * 8).enumerate());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let Some((chunk, data)) = rows.lock().unwrap().next() else { break };
                for (i, p) in data.chunks_exact_mut(4).enumerate() {
                    let (x, y) = (i as u32 % w, (chunk * 8) as u32 + i as u32 / w);
                    let (mut c, mut n) = ([0.0; 3], 0.0);
                    for k in 0..ss * ss {
                        let at = |p: u32, k: u32| p as f32 + (k as f32 + 0.5) / ss as f32;
                        if let Some(v) = f(at(x, k % ss), at(y, k / ss)) {
                            (0..3).for_each(|i| c[i] += encode(v[i]));
                            n += 1.0;
                        }
                    }
                    let t = (ss * ss) as f32;
                    (0..3).for_each(|i| p[i] = (c[i] / t * 255.0 + 0.5) as u8);
                    p[3] = (n / t * 255.0 + 0.5) as u8;
                }
            });
        }
    });
    RgbaImage::from_raw(w, h, buf).unwrap()
}

/// Linear light to screen, rolling highlights off gently rather than clipping them.
fn encode(v: f32) -> f32 {
    let v = if v > 0.7 { 0.7 + 0.3 * (1.0 - (-(v - 0.7) / 0.3).exp()) } else { v };
    v.max(0.0).powf(1.0 / 2.2)
}

fn add_halo(img: &mut RgbaImage, mut halo: Vec<V3>, r: usize) {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut tmp = halo.clone();
    let blur = |src: &[V3], dst: &mut [V3], lines: usize, len: usize, line: usize, step: usize| {
        for l in 0..lines {
            let mut sum = [0.0f32; 3];
            for i in 0..len + r {
                if i < len {
                    (0..3).for_each(|k| sum[k] += src[l * line + i * step][k]);
                }
                if i > 2 * r {
                    (0..3).for_each(|k| sum[k] -= src[l * line + (i - 2 * r - 1) * step][k]);
                }
                if i >= r {
                    dst[l * line + (i - r) * step] = sum.map(|v| v / (2 * r + 1) as f32);
                }
            }
        }
    };
    for _ in 0..3 {
        blur(&halo, &mut tmp, h, w, w, 1);
        blur(&tmp, &mut halo, w, h, 1, w);
    }
    for (p, g) in img.pixels_mut().zip(&halo) {
        // Rounding in the blur leaves faint streaks far from any light; drop those.
        let g = g.map(|v| ((v - 0.004).max(0.0) * 1.3).min(0.8));
        for i in 0..3 {
            p[i] = 255 - ((255 - p[i]) as f32 * (1.0 - g[i])) as u8;
        }
        // Outside the island the halo needs some opacity of its own to show up.
        let a = g.iter().cloned().fold(0.0, f32::max);
        p[3] = p[3].max((a * 255.0) as u8).max(p[0]).max(p[1]).max(p[2]);
    }
}

/// The giant pack block with a word on each visible side.
pub struct Cube {
    pub material: Material,
    /// Right, left, top.
    pub words: [Word; 3],
}

/// Size of the Cube's picture, in cube edges, and where its base corner sits in it.
pub const CUBE_FRAME: (f32, f32) = (3.0, 2.4);
const CUBE_CENTER: (f32, f32) = (1.05, 1.2);
const LIFT: f32 = 0.15;

fn cube_size(edge: f32) -> (u32, u32) {
    ((CUBE_FRAME.0 * edge) as u32, (CUBE_FRAME.1 * edge) as u32)
}

impl Cube {
    /// How dark the ground is, 0 to 1. It never changes, so it's worked out once per size.
    pub fn shadow(edge: f32) -> Vec<f32> {
        let (w, h) = cube_size(edge);
        let mut out = vec![0.0; (w * h) as usize];
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let rows = (h as usize).div_ceil(threads);
        std::thread::scope(|s| {
            for (n, part) in out.chunks_mut(rows * w as usize).enumerate() {
                s.spawn(move || {
                    for (i, p) in part.iter_mut().enumerate() {
                        let (x, y) = (i % w as usize, n * rows + i / w as usize);
                        // A hard edge, checked at 16 points per pixel so it's straight, not jagged.
                        let hits = (0..16).filter(|k| {
                            let at = |v: usize, k: usize| v as f32 + (k as f32 + 0.5) / 4.0;
                            let a = (at(x, k % 4) / edge - CUBE_CENTER.0) / C;
                            let b = at(y, k / 4) / edge - CUBE_CENTER.1;
                            let (mut near, mut far) = (0.0f32, 9.0f32);
                            for (p, d) in [(b + a / 2.0, SUN[0]), (b - a / 2.0, SUN[1]), (0.0, SUN[2])] {
                                let (t0, t1) = (-p / d, (1.0 - p) / d);
                                near = near.max(t0.min(t1));
                                far = far.min(t0.max(t1));
                            }
                            near < far
                        });
                        *p = hits.count() as f32 / 16.0;
                    }
                });
            }
        });
        out
    }

    /// `raised` says how far each side (right, left, top) is popped out, from 0 to 1.
    pub fn render(&self, edge: f32, shadow: &[f32], raised: [f32; 3], ss: u32) -> RgbaImage {
        let size = cube_size(edge);
        let mut img = render(size, ss, |x, y| self.sample((x / edge - CUBE_CENTER.0) / C, y / edge - CUBE_CENTER.1, raised));
        for (p, dark) in img.pixels_mut().zip(shadow) {
            p[3] += ((255 - p[3]) as f32 * 0.36 * dark) as u8;
        }
        img
    }

    fn sample(&self, a: f32, b: f32, raised: [f32; 3]) -> Option<V3> {
        let p = [a / 2.0, -a / 2.0, -b];
        // The cube itself, then a plate on each side that slides out.
        let mut best: Option<(f32, usize, usize)> = None;
        for part in 0..4 {
            let (mut lo, mut hi) = ([0.0; 3], [1.0; 3]);
            if part < 3 {
                if raised[part] < 0.004 {
                    continue;
                }
                (lo[part], hi[part]) = (1.0, 1.0 + LIFT * raised[part]);
            }
            let ts = [0, 1, 2].map(|i| hi[i] - p[i]);
            let axis = if ts[0] < ts[1] && ts[0] < ts[2] { 0 } else if ts[1] < ts[2] { 1 } else { 2 };
            let out = (0..3).map(|i| lo[i] - p[i]).fold(f32::MIN, f32::max);
            if ts[axis] > out && best.is_none_or(|b| ts[axis] > b.0) {
                best = Some((ts[axis], axis, part));
            }
        }
        let (t, axis, part) = best?;
        let h = p.map(|v| v + t);
        let lit = [0, 1, 2].map(|i| SKY[i] + SUN_COLOR[i] * SUN[axis].max(0.0) + if axis == 0 { 0.06 } else { 0.0 });
        if part < 3 && part != axis {
            return Some(lit.map(|v| v * 0.8));
        }
        let (u, v) = match axis {
            0 => (1.0 - h[1], 1.0 - h[2]),
            1 => (h[0], 1.0 - h[2]),
            _ => (h[0], h[1]),
        };
        let r = raised[axis];
        let rim = 0.027 * r;
        if u < rim || v < rim || u > 1.0 - rim || v > 1.0 - rim {
            return Some([0.98; 3]);
        }
        let word = &self.words[axis];
        let q = 0.82 / word.width() as f32;
        let on = |d: f32| word.at(((u - d - 0.09) / q).floor() as i32, ((v - d - 0.5) / q + 3.5).floor() as i32);
        if on(0.0) {
            return Some([0.62 + 0.38 * r; 3]);
        }
        if (1..=7).any(|k| on(k as f32 * 0.004)) {
            return Some([0.006, 0.005, 0.01]);
        }
        let c = self.material.faces[axis].at(u, v);
        let ground = if axis == 2 { 1.0 } else { 0.72 + 0.28 * h[2].clamp(0.0, 1.0) };
        let bright = (0.55 + 0.55 * r) * ground;
        // The selected side is always easy to see, even on the shaded side.
        let light = lit.map(|v| (v + (0.95 - v).max(0.0) * r * 0.8) * bright);
        let back = [0.02, 0.03, 0.012];
        Some([0, 1, 2].map(|i| (if c[3] > 0.5 { c[i] } else { back[i] }) * light[i]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn mat(name: &str, c: [u8; 4]) -> (String, Material) {
        let f = || RgbaImage::from_pixel(16, 16, Rgba(c));
        (name.into(), Material::new(name, &Faces { top: f(), left: f(), right: f() }))
    }

    #[test]
    fn sun_casts_shadows_and_glass_does_not() {
        let mats = HashMap::from([mat("stone", [200, 200, 200, 255]), mat("air_ish", [0, 0, 0, 0])]);
        let mut b = Blocks::new();
        for x in 0..5 {
            for y in 0..5 {
                b.insert([x, y, 0], "stone".into());
            }
        }
        // A wall towards the sun (+y) of the floor block at (2,1).
        let light = |b: &Blocks| {
            let s = Scene::new(b, &mats);
            let h = s.trace([2.5, 1.5, 20.0], [0.0, 0.0, -1.0], 40.0).unwrap();
            assert_eq!(h.cell, [2, 1, 0]);
            s.shade(&h).0[0]
        };
        let open = light(&b);
        for z in 1..4 {
            b.insert([2, 2, z], "air_ish".into());
        }
        let clear = light(&b);
        for z in 1..4 {
            b.insert([2, 2, z], "stone".into());
        }
        assert!(light(&b) < open * 0.5);
        assert!(clear > open * 0.6);
    }
}
