//! The default server icon: a little pixel-art block in an isometric view, like the
//! blocks a Minecraft world is made of. Each server gets a random block (grass, snow,
//! stone, diamond ore, sand, planks, log or bricks) seeded by its id, so it keeps the
//! same one. The textures are drawn here from simple patterns.

use gpui_kit::*;

/// Pixels per block face edge.
const GRID: usize = 8;

/// A stable pseudo-random value in 0..1 for one texture pixel.
fn noise(seed: u32, face: u32, x: usize, y: usize) -> f32 {
    let mut h = seed
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(face.wrapping_mul(0x85EB_CA6B))
        .wrapping_add((x as u32).wrapping_mul(0xC2B2_AE35))
        .wrapping_add((y as u32).wrapping_mul(0x27D4_EB2F));
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h & 0xffff) as f32 / 65535.
}

fn pick(palette: &[u32], value: f32) -> Hsla {
    let index = ((value * palette.len() as f32) as usize).min(palette.len() - 1);
    rgb(palette[index]).into()
}

/// The blocks a server can get. Picked at random per server, then kept.
#[derive(Clone, Copy)]
enum Kind {
    Grass,
    Snow,
    Stone,
    DiamondOre,
    Sand,
    Planks,
    Log,
    Bricks,
}

const KINDS: [Kind; 8] = [
    Kind::Grass,
    Kind::Snow,
    Kind::Stone,
    Kind::DiamondOre,
    Kind::Sand,
    Kind::Planks,
    Kind::Log,
    Kind::Bricks,
];

const GRASS: [u32; 4] = [0x5d9c3a, 0x6aab42, 0x79b84c, 0x4f8a31];
const DIRT: [u32; 4] = [0x8a5a3b, 0x7a4e33, 0x96664a, 0x6b432c];
const SNOW: [u32; 3] = [0xf4f7fb, 0xe6ecf3, 0xffffff];
const STONE: [u32; 4] = [0x8c8c8c, 0x7d7d7d, 0x999999, 0x6e6e6e];
const DIAMOND: [u32; 3] = [0x5de0d6, 0x2fb8b0, 0x9af2ea];
const SAND: [u32; 4] = [0xdcd09a, 0xd2c48b, 0xe5daa8, 0xc8b97e];
const PLANKS: [u32; 3] = [0xb08a55, 0xa27c4a, 0xbb9662];
const BARK: [u32; 3] = [0x6b4f2e, 0x5a4126, 0x76583a];
const RINGS: [u32; 2] = [0xb8925a, 0x9c7746];
const BRICK: [u32; 3] = [0xa4503c, 0x96473a, 0xb05a44];

/// The color of one texture pixel. `face` is 0 for the top, 1 and 2 for the sides;
/// `y` counts down from the top edge of a side.
fn texel(kind: Kind, seed: u32, face: u32, x: usize, y: usize) -> Hsla {
    let n = noise(seed, face, x, y);
    let side = face != 0;
    // How far a top layer (grass, snow) hangs down a side, unevenly per column.
    let reach = 2 + usize::from(noise(seed, face + 7, x, 0) > 0.55);
    match kind {
        Kind::Grass if !side || y < reach => pick(&GRASS, n),
        Kind::Snow if !side || y < reach => pick(&SNOW, n),
        Kind::Grass | Kind::Snow => pick(&DIRT, n),
        Kind::Stone => pick(&STONE, n),
        Kind::DiamondOre => {
            // A few gem clusters scattered through stone.
            let cluster = noise(seed, face + 3, x / 2, y / 2) > 0.72 && n > 0.25;
            if cluster {
                pick(&DIAMOND, n)
            } else {
                pick(&STONE, n)
            }
        }
        Kind::Sand => pick(&SAND, n),
        Kind::Planks => {
            let seam = if side { y % 4 == 3 } else { x % 4 == 3 };
            if seam {
                rgb(0x7a5a33).into()
            } else {
                pick(&PLANKS, n)
            }
        }
        Kind::Log if side => {
            // Bark runs in vertical streaks.
            pick(&BARK, (n + noise(seed, face, x, 0)) / 2.)
        }
        Kind::Log => {
            // Growth rings on the cut top.
            let dx = x as f32 - 3.5;
            let dy = y as f32 - 3.5;
            let ring = (dx * dx + dy * dy).sqrt();
            if ring > 3.4 {
                pick(&BARK, n)
            } else {
                rgb(RINGS[(ring as usize) % 2]).into()
            }
        }
        Kind::Bricks => {
            // Rows of bricks with offset joints and light mortar between them.
            let row = y / 2;
            let joint = (x + if row.is_multiple_of(2) { 0 } else { 2 }) % 4 == 3;
            if y % 2 == 1 || joint {
                rgb(0xb8ada0).into()
            } else {
                pick(&BRICK, n)
            }
        }
    }
}

/// Darkens a side so the block reads as lit from above.
fn shade(color: Hsla, amount: f32) -> Hsla {
    hsla(color.h, color.s, color.l * amount, 1.)
}

/// `key` is anything stable about the server, such as its id: it decides which block
/// the server gets and the grain of the texture.
pub fn block(key: &str, size: f32) -> impl IntoElement {
    let seed = key.bytes().fold(2166136261u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(16777619)
    });
    let kind = KINDS[(seed >> 7) as usize % KINDS.len()];
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let s = f32::from(bounds.size.width.min(bounds.size.height));
            let w = s * 0.84;
            let height = w * 0.56;
            let top = (s - (w / 2. + height)) / 2.;
            let center = s / 2.;
            let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
            // Corners of the top face (a diamond) and the drop of the sides.
            let t = (center, top);
            let r = (center + w / 2., top + w / 4.);
            let b = (center, top + w / 2.);
            let l = (center - w / 2., top + w / 4.);
            // Each face as an origin and two edge vectors spanning it.
            let faces = [
                (
                    0u32,
                    t,
                    (r.0 - t.0, r.1 - t.1),
                    (l.0 - t.0, l.1 - t.1),
                    1.0f32,
                ),
                (1, l, (b.0 - l.0, b.1 - l.1), (0., height), 0.78),
                (2, b, (r.0 - b.0, r.1 - b.1), (0., height), 0.6),
            ];
            // Cells overlap by a hair so no seams show between them.
            let bleed = 0.35 / s;
            for (face, origin, u, v, light) in faces {
                for y in 0..GRID {
                    for x in 0..GRID {
                        let corner = |cu: f32, cv: f32| {
                            at(
                                origin.0 + u.0 * cu + v.0 * cv,
                                origin.1 + u.1 * cu + v.1 * cv,
                            )
                        };
                        let u0 = x as f32 / GRID as f32 - bleed;
                        let u1 = (x + 1) as f32 / GRID as f32 + bleed;
                        let v0 = y as f32 / GRID as f32 - bleed;
                        let v1 = (y + 1) as f32 / GRID as f32 + bleed;
                        let mut path = PathBuilder::fill();
                        path.move_to(corner(u0, v0));
                        path.line_to(corner(u1, v0));
                        path.line_to(corner(u1, v1));
                        path.line_to(corner(u0, v1));
                        path.close();
                        if let Ok(path) = path.build() {
                            let color = texel(kind, seed, face, x, y);
                            window.paint_path(path, shade(color, light));
                        }
                    }
                }
            }
        },
    )
    .size(px(size))
    .flex_shrink_0()
}
