//! The default server icon: a little pixel-art block in an isometric view, like the
//! blocks a Minecraft world is made of: a grass block. The texture is drawn here from
//! a pattern seeded by the server's name, so each server's block has its own grain
//! and looks the same every time.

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

const GRASS: [u32; 4] = [0x5d9c3a, 0x6aab42, 0x79b84c, 0x4f8a31];
const DIRT: [u32; 4] = [0x8a5a3b, 0x7a4e33, 0x96664a, 0x6b432c];
/// The color of one texture pixel. `face` is 0 for the top, 1 and 2 for the sides;
/// `y` counts down from the top edge of a side.
fn texel(seed: u32, face: u32, x: usize, y: usize) -> Hsla {
    let n = noise(seed, face, x, y);
    if face == 0 {
        return pick(&GRASS, n);
    }
    // Grass hangs a little way down the sides, unevenly, over dirt.
    let reach = 2 + usize::from(noise(seed, face + 7, x, 0) > 0.55);
    if y < reach {
        pick(&GRASS, n)
    } else {
        pick(&DIRT, n)
    }
}

/// Darkens a side so the block reads as lit from above.
fn shade(color: Hsla, amount: f32) -> Hsla {
    hsla(color.h, color.s, color.l * amount, 1.)
}

pub fn block(name: &str, size: f32) -> impl IntoElement {
    let seed = name.bytes().fold(2166136261u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(16777619)
    });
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
                            let color = texel(seed, face, x, y);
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
