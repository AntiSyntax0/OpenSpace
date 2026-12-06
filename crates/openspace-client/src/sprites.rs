//! Procedural isometric sprite generation (pure CPU, no GPU needed).
//!
//! Conventions (artists overriding `assets/sprites/<key>.png` must follow them):
//! * Ground tiles are 64x32.
//! * A building of footprint `s` tiles is `64*s` px wide; its footprint diamond
//!   sits at the bottom of the image, and the bottom-centre pixel is tile
//!   corner `(x, y)` (the nearest corner of the footprint).
//! * Unit sprites are 40x40 with the ground contact point 8 px above the
//!   bottom-centre.
//! * Light comes from the top-left: the left face is bright, the right face dark.
//!
//! Keys: `<id>` (player team), `<id>_enemy`, `<id>_npc` for buildings and
//! units; walls additionally have `<id>_m<mask>` variants with a connection
//! mask (bit0 = +x neighbour, bit1 = -x, bit2 = +y, bit3 = -y).

use image::RgbaImage;
use openspace_data::{
    BuildingDef, BuildingKind, Content, Domain, ResourceKind, UnitClass, UnitDef,
};

pub type C = [f32; 4];

pub const UNIT_SIZE: u32 = 40;
pub const UNIT_ANCHOR_FROM_BOTTOM: f32 = 8.0;
pub const FX_FRAMES: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Tint {
    Player,
    Enemy,
    Npc,
}

impl Tint {
    pub const ALL: [Tint; 3] = [Tint::Player, Tint::Enemy, Tint::Npc];
    pub fn suffix(self) -> &'static str {
        match self {
            Tint::Player => "",
            Tint::Enemy => "_enemy",
            Tint::Npc => "_npc",
        }
    }
    pub fn color(self) -> C {
        match self {
            Tint::Player => rgb(0.20, 0.78, 1.0),
            Tint::Enemy => rgb(1.0, 0.36, 0.20),
            Tint::Npc => rgb(0.72, 0.40, 1.0),
        }
    }
}

pub fn building_key(id: &str, tint: Tint) -> String {
    format!("{id}{}", tint.suffix())
}
pub fn wall_key(id: &str, tint: Tint, mask: u8) -> String {
    format!("{id}{}_m{mask}", tint.suffix())
}
pub fn unit_key(id: &str, tint: Tint) -> String {
    format!("{id}{}", tint.suffix())
}

// ---------------------------------------------------------------------------
// Colour helpers
// ---------------------------------------------------------------------------

pub fn rgb(r: f32, g: f32, b: f32) -> C {
    [r, g, b, 1.0]
}
fn shade(c: C, k: f32) -> C {
    [
        (c[0] * k).min(1.0),
        (c[1] * k).min(1.0),
        (c[2] * k).min(1.0),
        c[3],
    ]
}
fn mix(a: C, b: C, t: f32) -> C {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}
fn alpha(c: C, a: f32) -> C {
    [c[0], c[1], c[2], a]
}
fn hash(s: &str) -> u32 {
    (openspace_data::fnv1a(s.as_bytes()) >> 16) as u32
}
fn noise(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
        ^ (y as u32).wrapping_mul(0x85EB_CA6B)
        ^ seed.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h & 0xFFFF) as f32 / 65535.0
}

fn res_color(k: ResourceKind) -> C {
    match k {
        ResourceKind::Ferrite => rgb(0.88, 0.52, 0.26),
        ResourceKind::Helium3 => rgb(0.38, 0.80, 1.0),
        ResourceKind::Plasma => rgb(0.86, 0.30, 0.95),
    }
}

// ---------------------------------------------------------------------------
// Software canvas with 2x supersampling
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub enum Paint {
    Solid(C),
    /// Top to bottom over the polygon bounds.
    V(C, C),
    /// Left to right over the polygon bounds.
    H(C, C),
    Radial {
        cx: f32,
        cy: f32,
        r: f32,
        inner: C,
        outer: C,
    },
}

pub struct Canvas {
    pub w: u32,
    pub h: u32,
    ss: u32,
    buf: Vec<C>,
}

impl Canvas {
    pub fn new(w: u32, h: u32) -> Self {
        let ss = 2;
        Canvas {
            w,
            h,
            ss,
            buf: vec![[0.0; 4]; (w * ss * h * ss) as usize],
        }
    }

    fn blend(&mut self, ix: i32, iy: i32, c: C) {
        let (sw, sh) = ((self.w * self.ss) as i32, (self.h * self.ss) as i32);
        if ix < 0 || iy < 0 || ix >= sw || iy >= sh || c[3] <= 0.0 {
            return;
        }
        let d = &mut self.buf[(iy * sw + ix) as usize];
        let a = c[3];
        let oa = a + d[3] * (1.0 - a);
        if oa <= 0.0 {
            return;
        }
        for i in 0..3 {
            d[i] = (c[i] * a + d[i] * d[3] * (1.0 - a)) / oa;
        }
        d[3] = oa;
    }

    pub fn fill(&mut self, pts: &[(f32, f32)], paint: Paint) {
        if pts.len() < 3 {
            return;
        }
        let ss = self.ss as f32;
        let (mut minx, mut maxx, mut miny, mut maxy) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for p in pts {
            minx = minx.min(p.0);
            maxx = maxx.max(p.0);
            miny = miny.min(p.1);
            maxy = maxy.max(p.1);
        }
        let y_start = ((miny * ss).floor() as i32).max(0);
        let y_end = ((maxy * ss).ceil() as i32).min((self.h * self.ss) as i32 - 1);
        let mut xs: Vec<f32> = Vec::with_capacity(8);
        for iy in y_start..=y_end {
            let y = (iy as f32 + 0.5) / ss;
            xs.clear();
            for i in 0..pts.len() {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                if (a.1 <= y && b.1 > y) || (b.1 <= y && a.1 > y) {
                    xs.push(a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0));
                }
            }
            xs.sort_by(|a, b| a.total_cmp(b));
            for pair in xs.chunks(2).filter(|p| p.len() == 2) {
                let x0 = ((pair[0] * ss - 0.5).ceil() as i32).max(0);
                let x1 = ((pair[1] * ss - 0.5).floor() as i32).min((self.w * self.ss) as i32 - 1);
                for ix in x0..=x1 {
                    let x = (ix as f32 + 0.5) / ss;
                    let c = match paint {
                        Paint::Solid(c) => c,
                        Paint::V(a, b) => mix(
                            a,
                            b,
                            ((y - miny) / (maxy - miny).max(0.001)).clamp(0.0, 1.0),
                        ),
                        Paint::H(a, b) => mix(
                            a,
                            b,
                            ((x - minx) / (maxx - minx).max(0.001)).clamp(0.0, 1.0),
                        ),
                        Paint::Radial {
                            cx,
                            cy,
                            r,
                            inner,
                            outer,
                        } => {
                            let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() / r.max(0.001);
                            mix(inner, outer, d.clamp(0.0, 1.0))
                        }
                    };
                    self.blend(ix, iy, c);
                }
            }
        }
    }

    pub fn solid(&mut self, pts: &[(f32, f32)], c: C) {
        self.fill(pts, Paint::Solid(c));
    }

    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), thick: f32, c: C) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt().max(0.001);
        let (nx, ny) = (-dy / len * thick / 2.0, dx / len * thick / 2.0);
        self.solid(
            &[
                (a.0 + nx, a.1 + ny),
                (b.0 + nx, b.1 + ny),
                (b.0 - nx, b.1 - ny),
                (a.0 - nx, a.1 - ny),
            ],
            c,
        );
    }

    pub fn ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, paint: Paint) {
        self.fill(
            &ellipse_pts(cx, cy, rx, ry, 0.0, std::f32::consts::TAU, 28),
            paint,
        );
    }

    pub fn circle(&mut self, cx: f32, cy: f32, r: f32, c: C) {
        self.ellipse(cx, cy, r, r, Paint::Solid(c));
    }

    /// Glowing blob: radial gradient fading to transparent.
    pub fn glow(&mut self, cx: f32, cy: f32, r: f32, c: C) {
        self.ellipse(
            cx,
            cy,
            r,
            r,
            Paint::Radial {
                cx,
                cy,
                r,
                inner: c,
                outer: alpha(c, 0.0),
            },
        );
    }

    pub fn into_image(self) -> RgbaImage {
        let ss = self.ss;
        let sw = self.w * ss;
        let mut img = RgbaImage::new(self.w, self.h);
        let n = (ss * ss) as f32;
        for y in 0..self.h {
            for x in 0..self.w {
                let (mut r, mut g, mut b, mut a) = (0.0, 0.0, 0.0, 0.0);
                for sy in 0..ss {
                    for sx in 0..ss {
                        let p = self.buf[((y * ss + sy) * sw + x * ss + sx) as usize];
                        r += p[0] * p[3];
                        g += p[1] * p[3];
                        b += p[2] * p[3];
                        a += p[3];
                    }
                }
                let px = if a > 0.0 {
                    [r / a, g / a, b / a, a / n]
                } else {
                    [0.0; 4]
                };
                img.put_pixel(
                    x,
                    y,
                    image::Rgba(px.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)),
                );
            }
        }
        img
    }
}

fn ellipse_pts(cx: f32, cy: f32, rx: f32, ry: f32, a0: f32, a1: f32, n: usize) -> Vec<(f32, f32)> {
    (0..=n)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            (cx + rx * a.cos(), cy + ry * a.sin())
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Iso scene helper
// ---------------------------------------------------------------------------

struct Scene {
    c: Canvas,
    w: f32,
    h: f32,
    tint: C,
}

impl Scene {
    fn new(s: f32, head: f32, tint: Tint) -> Self {
        let (w, h) = (64.0 * s, 32.0 * s + head);
        Scene {
            c: Canvas::new(w as u32, h as u32),
            w,
            h,
            tint: tint.color(),
        }
    }
    /// Footprint-local (u along +x, v along +y, z up in px) -> image px.
    fn p(&self, u: f32, v: f32, z: f32) -> (f32, f32) {
        (self.w / 2.0 + (u - v) * 32.0, self.h - (u + v) * 16.0 - z)
    }
    fn quad(
        &mut self,
        a: (f32, f32, f32),
        b: (f32, f32, f32),
        cc: (f32, f32, f32),
        d: (f32, f32, f32),
        paint: Paint,
    ) {
        let pts = [
            self.p(a.0, a.1, a.2),
            self.p(b.0, b.1, b.2),
            self.p(cc.0, cc.1, cc.2),
            self.p(d.0, d.1, d.2),
        ];
        self.c.fill(&pts, paint);
    }
    fn lline(&mut self, a: (f32, f32, f32), b: (f32, f32, f32), thick: f32, col: C) {
        let (pa, pb) = (self.p(a.0, a.1, a.2), self.p(b.0, b.1, b.2));
        self.c.line(pa, pb, thick, col);
    }

    /// Axis-aligned box lit from the top-left.
    fn box3(&mut self, u0: f32, v0: f32, u1: f32, v1: f32, z0: f32, z1: f32, col: C) {
        let left = shade(col, 0.98);
        let right = shade(col, 0.60);
        let top = shade(col, 1.22);
        self.quad(
            (u0, v0, z0),
            (u0, v1, z0),
            (u0, v1, z1),
            (u0, v0, z1),
            Paint::V(left, shade(left, 0.78)),
        );
        self.quad(
            (u0, v0, z0),
            (u1, v0, z0),
            (u1, v0, z1),
            (u0, v0, z1),
            Paint::V(right, shade(right, 0.78)),
        );
        self.quad(
            (u0, v0, z1),
            (u1, v0, z1),
            (u1, v1, z1),
            (u0, v1, z1),
            Paint::Solid(top),
        );
        // highlights / edges
        let hi = shade(col, 1.55);
        self.lline((u0, v0, z1), (u0, v1, z1), 0.9, hi);
        self.lline((u0, v0, z1), (u1, v0, z1), 0.9, shade(col, 1.3));
        self.lline((u0, v0, z0), (u0, v0, z1), 0.9, shade(col, 0.5));
    }

    /// Glowing window strips on the left face of a box.
    fn windows_left(&mut self, v0: f32, v1: f32, u: f32, z0: f32, z1: f32, n: usize, col: C) {
        for i in 0..n {
            let t0 = v0 + (v1 - v0) * (i as f32 + 0.25) / n as f32;
            let t1 = v0 + (v1 - v0) * (i as f32 + 0.65) / n as f32;
            self.quad(
                (u, t0, z0),
                (u, t1, z0),
                (u, t1, z1),
                (u, t0, z1),
                Paint::Solid(col),
            );
        }
    }
    fn windows_right(&mut self, u0: f32, u1: f32, v: f32, z0: f32, z1: f32, n: usize, col: C) {
        for i in 0..n {
            let t0 = u0 + (u1 - u0) * (i as f32 + 0.25) / n as f32;
            let t1 = u0 + (u1 - u0) * (i as f32 + 0.65) / n as f32;
            self.quad(
                (t0, v, z0),
                (t1, v, z0),
                (t1, v, z1),
                (t0, v, z1),
                Paint::Solid(shade(col, 0.8)),
            );
        }
    }

    /// Upright cylinder.
    fn cyl(&mut self, cu: f32, cv: f32, r: f32, z0: f32, z1: f32, col: C) {
        let (x, y0) = self.p(cu, cv, z0);
        let y1 = y0 - (z1 - z0);
        let (rx, ry) = (r * 45.0, r * 22.6);
        let hi = shade(col, 1.25);
        let lo = shade(col, 0.55);
        self.c.ellipse(x, y0, rx, ry, Paint::Solid(shade(col, 0.5)));
        self.c.fill(
            &[(x - rx, y0), (x - rx, y1), (x + rx, y1), (x + rx, y0)],
            Paint::H(hi, lo),
        );
        // lower rim
        let rim = ellipse_pts(x, y0, rx, ry, 0.0, std::f32::consts::PI, 20);
        let mut body = rim;
        body.push((x - rx, y1));
        body.push((x + rx, y1));
        self.c
            .fill(&body, Paint::H(shade(col, 1.1), shade(col, 0.5)));
        self.c.ellipse(
            x,
            y1,
            rx,
            ry,
            Paint::Radial {
                cx: x - rx * 0.3,
                cy: y1 - ry * 0.3,
                r: rx * 1.4,
                inner: shade(col, 1.45),
                outer: shade(col, 1.1),
            },
        );
    }

    fn dome(&mut self, cu: f32, cv: f32, r: f32, z: f32, col: C) {
        let (x, y) = self.p(cu, cv, z);
        let (rx, ry) = (r * 45.0, r * 22.6);
        let h = rx * 0.95;
        let mut pts = ellipse_pts(x, y, rx, h, std::f32::consts::PI, std::f32::consts::TAU, 24);
        pts.extend(ellipse_pts(x, y, rx, ry, 0.0, std::f32::consts::PI, 16));
        self.c.fill(
            &pts,
            Paint::Radial {
                cx: x - rx * 0.35,
                cy: y - h * 0.55,
                r: rx * 1.7,
                inner: shade(col, 1.6),
                outer: shade(col, 0.55),
            },
        );
    }

    fn slab(&mut self, s: f32, col: C) {
        self.box3(0.0, 0.0, s, s, 0.0, 3.0, col);
        let t = self.tint;
        self.lline((0.0, 0.0, 3.0), (0.0, s, 3.0), 1.4, t);
        self.lline((0.0, 0.0, 3.0), (s, 0.0, 3.0), 1.4, shade(t, 0.7));
    }

    fn light(&mut self, u: f32, v: f32, z: f32, col: C) {
        let (x, y) = self.p(u, v, z);
        self.c.glow(x, y, 6.0, alpha(col, 0.8));
        self.c
            .circle(x, y, 1.6, mix(col, [1.0, 1.0, 1.0, 1.0], 0.6));
    }
}

// ---------------------------------------------------------------------------
// Buildings
// ---------------------------------------------------------------------------

fn head_for(def: &BuildingDef) -> f32 {
    match def.kind {
        BuildingKind::Core => 96.0,
        BuildingKind::Wall => 34.0,
        _ => 30.0 + 16.0 * def.size as f32,
    }
}

pub fn building_sprite(def: &BuildingDef, tint: Tint) -> RgbaImage {
    let s = def.size as f32;
    let mut sc = Scene::new(s, head_for(def), tint);
    let h = hash(&def.id);
    let t = sc.tint;
    let steel = rgb(0.46, 0.50, 0.58);
    let dark = rgb(0.22, 0.25, 0.31);
    match def.kind {
        BuildingKind::Core => {
            sc.slab(s, dark);
            sc.box3(0.7, 0.7, s - 0.7, s - 0.7, 3.0, 34.0, rgb(0.50, 0.55, 0.66));
            sc.windows_left(0.7, s - 0.7, 0.7, 12.0, 20.0, 5, mix(t, [1.0; 4], 0.3));
            sc.windows_right(0.7, s - 0.7, 0.7, 12.0, 20.0, 5, mix(t, [1.0; 4], 0.3));
            sc.box3(
                1.25,
                1.25,
                s - 1.25,
                s - 1.25,
                34.0,
                56.0,
                rgb(0.58, 0.62, 0.74),
            );
            for (u, v) in [
                (0.2, 0.2),
                (s - 0.55, 0.2),
                (0.2, s - 0.55),
                (s - 0.55, s - 0.55),
            ] {
                sc.box3(u, v, u + 0.35, v + 0.35, 3.0, 22.0, steel);
                sc.light(u + 0.17, v + 0.17, 24.0, t);
            }
            let (x, y) = sc.p(s / 2.0, s / 2.0, 56.0);
            sc.c.glow(x, y - 8.0, 30.0, alpha(t, 0.55));
            sc.c.ellipse(
                x,
                y - 8.0,
                11.0,
                11.0,
                Paint::Radial {
                    cx: x - 3.0,
                    cy: y - 11.0,
                    r: 12.0,
                    inner: [1.0, 1.0, 1.0, 1.0],
                    outer: t,
                },
            );
            sc.lline(
                (s / 2.0, s / 2.0, 56.0),
                (s / 2.0, s / 2.0, 66.0),
                1.5,
                steel,
            );
        }
        BuildingKind::DroneBay => {
            sc.slab(s, dark);
            sc.box3(0.3, 0.3, s - 0.3, s - 0.3, 3.0, 14.0, rgb(0.42, 0.48, 0.52));
            let (x, y) = sc.p(s / 2.0, s / 2.0, 14.0);
            sc.c.ellipse(x, y, 30.0, 15.0, Paint::Solid(rgb(0.16, 0.18, 0.22)));
            sc.c.ellipse(x, y, 24.0, 12.0, Paint::Solid(alpha(t, 0.55)));
            sc.c.ellipse(x, y, 16.0, 8.0, Paint::Solid(rgb(0.16, 0.18, 0.22)));
            sc.c.ellipse(
                x,
                y - 17.0,
                7.0,
                3.0,
                Paint::Solid(rgb(0.0, 0.0, 0.0).map_a(0.25)),
            );
            sc.c.ellipse(x, y - 24.0, 6.0, 3.5, Paint::Solid(rgb(0.85, 0.88, 0.95)));
            sc.c.line((x - 9.0, y - 26.0), (x + 9.0, y - 26.0), 1.2, t);
            sc.light(0.45, 0.45, 15.0, t);
        }
        BuildingKind::Extractor(k) => {
            let rc = res_color(k);
            sc.slab(s, rgb(0.26, 0.24, 0.26));
            sc.box3(
                0.25,
                0.25,
                s - 0.25,
                s - 0.25,
                3.0,
                12.0,
                mix(rgb(0.45, 0.45, 0.5), rc, 0.15),
            );
            match k {
                ResourceKind::Ferrite => {
                    // derrick with drill bit
                    let (x, y) = sc.p(s / 2.0, s / 2.0, 12.0);
                    let top = y - 46.0;
                    sc.c.solid(
                        &[(x - 11.0, y), (x - 3.0, top), (x + 3.0, top), (x + 11.0, y)],
                        rgb(0.70, 0.40, 0.2),
                    );
                    sc.c.fill(
                        &[(x - 11.0, y), (x - 3.0, top), (x, top), (x, y)],
                        Paint::Solid(rgb(0.95, 0.60, 0.30)),
                    );
                    for i in 1..5 {
                        let yy = y - i as f32 * 9.0;
                        sc.c.line(
                            (x - 9.0 + i as f32 * 1.5, yy),
                            (x + 9.0 - i as f32 * 1.5, yy),
                            1.2,
                            rgb(0.25, 0.2, 0.2),
                        );
                    }
                    sc.c.solid(
                        &[(x - 3.0, y), (x + 3.0, y), (x, y + 7.0)],
                        rgb(0.85, 0.85, 0.9),
                    );
                    sc.light(s / 2.0, s / 2.0, 62.0, rc);
                }
                ResourceKind::Helium3 => {
                    sc.cyl(0.65, 0.65, 0.3, 12.0, 38.0, rgb(0.6, 0.72, 0.82));
                    sc.cyl(s - 0.65, s - 0.65, 0.25, 12.0, 30.0, rgb(0.55, 0.66, 0.78));
                    let (a, b) = (sc.p(0.65, 0.65, 34.0), sc.p(s - 0.65, s - 0.65, 28.0));
                    sc.c.line(a, b, 3.0, rc);
                    sc.dome(0.65, 0.65, 0.3, 38.0, rc);
                }
                ResourceKind::Plasma => {
                    sc.cyl(s / 2.0, s / 2.0, 0.6, 12.0, 34.0, rgb(0.40, 0.34, 0.5));
                    let (x, y) = sc.p(s / 2.0, s / 2.0, 44.0);
                    sc.c.glow(x, y, 22.0, alpha(rc, 0.6));
                    sc.c.ellipse(
                        x,
                        y,
                        9.0,
                        9.0,
                        Paint::Radial {
                            cx: x - 2.0,
                            cy: y - 3.0,
                            r: 10.0,
                            inner: [1.0, 0.9, 1.0, 1.0],
                            outer: rc,
                        },
                    );
                    sc.c.ellipse(x, y, 20.0, 6.0, Paint::Solid(alpha(rc, 0.35)));
                }
            }
        }
        BuildingKind::Storage(k) => {
            let rc = res_color(k);
            sc.slab(s, rgb(0.25, 0.27, 0.32));
            match k {
                ResourceKind::Ferrite => {
                    sc.cyl(s / 2.0, s / 2.0, 0.62, 3.0, 40.0, rgb(0.62, 0.52, 0.46));
                    sc.dome(s / 2.0, s / 2.0, 0.62, 40.0, rgb(0.72, 0.58, 0.48));
                    let (x, y) = sc.p(s / 2.0, s / 2.0, 24.0);
                    sc.c.ellipse(x, y, 28.0, 14.0, Paint::Solid(alpha(rc, 0.0)));
                    sc.lline(
                        (s / 2.0 - 0.6, s / 2.0 - 0.6, 24.0),
                        (s / 2.0 + 0.6, s / 2.0 - 0.6, 24.0),
                        2.0,
                        alpha(rc, 0.9),
                    );
                }
                ResourceKind::Helium3 => {
                    for (u, v) in [(0.45, 0.45), (s - 0.55, 0.45), (0.45, s - 0.55)] {
                        sc.lline((u, v, 3.0), (u + 0.1, v + 0.1, 14.0), 1.8, steel);
                    }
                    sc.dome(
                        s / 2.0 - 0.1,
                        s / 2.0 - 0.1,
                        0.78,
                        22.0,
                        rgb(0.55, 0.78, 0.92),
                    );
                    sc.cyl(
                        s / 2.0 - 0.1,
                        s / 2.0 - 0.1,
                        0.78,
                        14.0,
                        22.0,
                        rgb(0.5, 0.68, 0.8),
                    );
                    sc.dome(
                        s / 2.0 - 0.1,
                        s / 2.0 - 0.1,
                        0.78,
                        22.0,
                        rgb(0.6, 0.82, 0.95),
                    );
                    sc.light(s / 2.0, 0.2, 14.0, rc);
                }
                ResourceKind::Plasma => {
                    sc.cyl(0.8, 0.8, 0.38, 3.0, 36.0, rgb(0.42, 0.36, 0.5));
                    sc.cyl(s - 0.8, s - 0.8, 0.38, 3.0, 30.0, rgb(0.42, 0.36, 0.5));
                    sc.cyl(s / 2.0, s / 2.0, 0.42, 3.0, 44.0, rgb(0.46, 0.38, 0.56));
                    sc.dome(s / 2.0, s / 2.0, 0.42, 44.0, rc);
                    sc.light(0.8, 0.8, 38.0, rc);
                }
            }
        }
        BuildingKind::Factory(Domain::Ground) => {
            sc.slab(s, dark);
            let base = rgb(0.46, 0.52, 0.48);
            sc.box3(0.3, 0.3, s - 0.3, s - 0.3, 3.0, 26.0, base);
            // sawtooth roof
            for i in 0..3 {
                let u0 = 0.3 + i as f32 * (s - 0.6) / 3.0;
                sc.box3(
                    u0,
                    0.3,
                    u0 + (s - 0.6) / 3.0 - 0.08,
                    s - 0.3,
                    26.0,
                    34.0 - i as f32 * 2.0,
                    shade(base, 1.1),
                );
            }
            sc.quad(
                (0.9, 0.3, 3.0),
                (1.9, 0.3, 3.0),
                (1.9, 0.3, 17.0),
                (0.9, 0.3, 17.0),
                Paint::Solid(rgb(0.08, 0.10, 0.12)),
            );
            sc.lline((0.9, 0.3, 17.0), (1.9, 0.3, 17.0), 1.6, t);
            sc.cyl(s - 0.55, s - 0.55, 0.2, 26.0, 52.0, rgb(0.35, 0.35, 0.4));
            sc.windows_left(0.5, s - 0.5, 0.3, 14.0, 20.0, 4, mix(t, [1.0; 4], 0.4));
        }
        BuildingKind::Factory(Domain::Air) => {
            sc.slab(s, rgb(0.28, 0.30, 0.36));
            sc.box3(0.2, 0.2, s - 0.2, s - 0.2, 3.0, 7.0, rgb(0.34, 0.37, 0.43));
            let (x, y) = sc.p(s / 2.0 - 0.15, s / 2.0 - 0.15, 7.0);
            sc.c.ellipse(x, y, 48.0, 24.0, Paint::Solid(rgb(0.2, 0.22, 0.27)));
            sc.c.ellipse(x, y, 42.0, 21.0, Paint::Solid(alpha(t, 0.45)));
            sc.c.ellipse(x, y, 36.0, 18.0, Paint::Solid(rgb(0.23, 0.25, 0.30)));
            sc.c.line(
                (x - 8.0, y - 5.0),
                (x - 8.0, y + 5.0),
                2.0,
                rgb(0.9, 0.9, 0.95),
            );
            sc.c.line(
                (x + 8.0, y - 5.0),
                (x + 8.0, y + 5.0),
                2.0,
                rgb(0.9, 0.9, 0.95),
            );
            sc.c.line((x - 8.0, y), (x + 8.0, y), 2.0, rgb(0.9, 0.9, 0.95));
            sc.box3(
                s - 0.75,
                s - 0.75,
                s - 0.25,
                s - 0.25,
                3.0,
                40.0,
                rgb(0.52, 0.56, 0.64),
            );
            sc.box3(
                s - 0.85,
                s - 0.85,
                s - 0.15,
                s - 0.15,
                40.0,
                50.0,
                rgb(0.3, 0.7, 0.85),
            );
            sc.light(s - 0.5, s - 0.5, 54.0, t);
        }
        BuildingKind::Lab => {
            sc.slab(s, dark);
            sc.box3(0.4, 0.4, s - 0.4, s - 0.4, 3.0, 22.0, rgb(0.78, 0.82, 0.88));
            sc.windows_left(0.4, s - 0.4, 0.4, 8.0, 17.0, 5, rgb(0.25, 0.75, 0.95));
            sc.windows_right(0.4, s - 0.4, 0.4, 8.0, 17.0, 5, rgb(0.25, 0.75, 0.95));
            let (x, y) = sc.p(s / 2.0, s / 2.0, 22.0);
            sc.dome(s / 2.0, s / 2.0, 0.8, 22.0, rgb(0.45, 0.85, 0.95));
            sc.c.glow(x, y - 12.0, 12.0, alpha(t, 0.7));
            sc.c.solid(
                &[
                    (x - 4.0, y - 18.0),
                    (x + 4.0, y - 18.0),
                    (x + 7.0, y - 4.0),
                    (x - 7.0, y - 4.0),
                ],
                alpha(rgb(0.9, 1.0, 0.95), 0.85),
            );
            sc.lline((0.7, 0.7, 22.0), (0.7, 0.7, 48.0), 1.4, steel);
            sc.light(0.7, 0.7, 50.0, t);
        }
        BuildingKind::Comms => {
            sc.slab(s, dark);
            sc.box3(0.4, 0.4, s - 0.9, s - 0.9, 3.0, 14.0, rgb(0.44, 0.48, 0.56));
            let (x, y) = sc.p(s - 1.0, s - 1.0, 14.0);
            sc.c.line((x, y), (x, y - 26.0), 3.0, steel);
            let dc = (x + 2.0, y - 32.0);
            let pts: Vec<_> = ellipse_pts(dc.0, dc.1, 22.0, 13.0, 0.0, std::f32::consts::TAU, 24)
                .into_iter()
                .map(|(a, b)| (a + (b - dc.1) * -0.35, b))
                .collect();
            sc.c.fill(
                &pts,
                Paint::Radial {
                    cx: dc.0 - 6.0,
                    cy: dc.1 - 4.0,
                    r: 24.0,
                    inner: rgb(0.92, 0.94, 0.98),
                    outer: rgb(0.50, 0.55, 0.64),
                },
            );
            sc.c.line(dc, (dc.0 + 8.0, dc.1 - 14.0), 1.4, steel);
            sc.light(dc.0.max(0.0) * 0.0 + 0.6, 0.6, 16.0, t);
            sc.c.glow(dc.0 + 8.0, dc.1 - 15.0, 6.0, alpha(t, 0.9));
        }
        BuildingKind::Defense => {
            sc.slab(s, rgb(0.26, 0.28, 0.33));
            sc.box3(
                0.35,
                0.35,
                s - 0.35,
                s - 0.35,
                3.0,
                10.0,
                rgb(0.40, 0.43, 0.50),
            );
            let (x, y) = sc.p(s / 2.0, s / 2.0, 10.0);
            match def.id.as_str() {
                "flak_battery" => {
                    sc.c.ellipse(
                        x,
                        y - 5.0,
                        15.0,
                        9.0,
                        Paint::Radial {
                            cx: x - 4.0,
                            cy: y - 9.0,
                            r: 18.0,
                            inner: rgb(0.7, 0.75, 0.82),
                            outer: rgb(0.32, 0.35, 0.42),
                        },
                    );
                    for i in 0..4 {
                        let dx = -9.0 + i as f32 * 6.0;
                        sc.c.line(
                            (x + dx, y - 8.0),
                            (x + dx * 1.7, y - 34.0),
                            3.0,
                            rgb(0.2, 0.22, 0.27),
                        );
                        sc.c.circle(x + dx * 1.7, y - 34.0, 1.8, t);
                    }
                }
                "missile_silo" => {
                    sc.c.ellipse(x, y - 2.0, 24.0, 12.0, Paint::Solid(rgb(0.15, 0.16, 0.2)));
                    sc.c.solid(
                        &[
                            (x - 6.0, y - 2.0),
                            (x - 6.0, y - 26.0),
                            (x, y - 38.0),
                            (x + 6.0, y - 26.0),
                            (x + 6.0, y - 2.0),
                        ],
                        rgb(0.88, 0.9, 0.95),
                    );
                    sc.c.fill(
                        &[
                            (x - 6.0, y - 2.0),
                            (x - 6.0, y - 26.0),
                            (x, y - 38.0),
                            (x, y - 2.0),
                        ],
                        Paint::Solid(rgb(1.0, 1.0, 1.0)),
                    );
                    sc.c.solid(
                        &[
                            (x - 6.0, y - 24.0),
                            (x + 6.0, y - 24.0),
                            (x + 6.0, y - 19.0),
                            (x - 6.0, y - 19.0),
                        ],
                        t,
                    );
                    sc.c.solid(
                        &[(x - 6.0, y - 8.0), (x - 12.0, y), (x - 6.0, y - 2.0)],
                        rgb(0.5, 0.5, 0.56),
                    );
                    sc.c.solid(
                        &[(x + 6.0, y - 8.0), (x + 12.0, y), (x + 6.0, y - 2.0)],
                        rgb(0.4, 0.4, 0.46),
                    );
                }
                "tesla_coil" => {
                    for i in 0..5 {
                        let w = 14.0 - i as f32 * 2.0;
                        let yy = y - 4.0 - i as f32 * 8.0;
                        sc.c.ellipse(
                            x,
                            yy,
                            w,
                            w * 0.5,
                            Paint::H(rgb(0.78, 0.7, 0.55), rgb(0.35, 0.3, 0.25)),
                        );
                        sc.c.ellipse(
                            x,
                            yy - 3.0,
                            w * 0.7,
                            w * 0.35,
                            Paint::Solid(rgb(0.55, 0.45, 0.35)),
                        );
                    }
                    let top = (x, y - 52.0);
                    sc.c.glow(top.0, top.1, 22.0, alpha(t, 0.55));
                    sc.c.ellipse(
                        top.0,
                        top.1,
                        7.0,
                        7.0,
                        Paint::Radial {
                            cx: top.0 - 2.0,
                            cy: top.1 - 2.0,
                            r: 8.0,
                            inner: [1.0; 4],
                            outer: t,
                        },
                    );
                    for (dx, dy) in [(-18.0, -6.0), (16.0, -10.0), (-10.0, 12.0)] {
                        let m = (top.0 + dx * 0.5 + 3.0, top.1 + dy * 0.5);
                        sc.c.line(top, m, 1.2, [1.0, 1.0, 1.0, 0.9]);
                        sc.c.line(m, (top.0 + dx, top.1 + dy), 1.2, [1.0, 1.0, 1.0, 0.9]);
                    }
                }
                _ => {
                    // railgun and generic: turret + long barrel
                    sc.c.ellipse(
                        x,
                        y - 4.0,
                        14.0,
                        8.0,
                        Paint::Radial {
                            cx: x - 4.0,
                            cy: y - 8.0,
                            r: 18.0,
                            inner: rgb(0.75, 0.78, 0.86),
                            outer: rgb(0.30, 0.33, 0.40),
                        },
                    );
                    let (dx, dy) = (30.0, -15.0);
                    sc.c.line(
                        (x, y - 8.0),
                        (x + dx, y - 8.0 + dy),
                        4.5,
                        rgb(0.20, 0.22, 0.27),
                    );
                    sc.c.line(
                        (x, y - 10.0),
                        (x + dx, y - 10.0 + dy),
                        1.4,
                        rgb(0.62, 0.66, 0.74),
                    );
                    sc.c.glow(x + dx, y - 8.0 + dy, 7.0, alpha(t, 0.9));
                    sc.c.line(
                        (x - 4.0, y - 6.0),
                        (x + dx * 0.55, y - 6.0 + dy * 0.55),
                        1.2,
                        alpha(t, 0.85),
                    );
                    if h.is_multiple_of(2) && def.id != "railgun" {
                        sc.c.line(
                            (x, y - 4.0),
                            (x + dx * 0.8, y - 4.0 + dy * 0.8),
                            3.0,
                            rgb(0.2, 0.22, 0.27),
                        );
                    }
                }
            }
        }
        BuildingKind::ShieldPylon => {
            sc.slab(s, rgb(0.24, 0.27, 0.34));
            let (x, y) = sc.p(s / 2.0, s / 2.0, 3.0);
            sc.c.ellipse(
                x,
                y,
                34.0,
                17.0,
                Paint::Radial {
                    cx: x,
                    cy: y,
                    r: 34.0,
                    inner: alpha(t, 0.0),
                    outer: alpha(t, 0.55),
                },
            );
            sc.box3(
                s / 2.0 - 0.3,
                s / 2.0 - 0.3,
                s / 2.0 + 0.3,
                s / 2.0 + 0.3,
                3.0,
                12.0,
                steel,
            );
            let c0 = (x, y - 52.0);
            sc.c.glow(c0.0, c0.1 + 8.0, 24.0, alpha(t, 0.45));
            sc.c.fill(
                &[
                    (x, c0.1 - 6.0),
                    (x - 12.0, c0.1 + 14.0),
                    (x, y - 14.0),
                    (x + 12.0, c0.1 + 14.0),
                ],
                Paint::H(mix(t, [1.0; 4], 0.6), shade(t, 0.6)),
            );
            sc.c.line((x, c0.1 - 6.0), (x, y - 14.0), 1.0, [1.0, 1.0, 1.0, 0.7]);
        }
        BuildingKind::Wall => {
            // default (no neighbours): just a post
            wall_pieces(&mut sc, 0);
        }
    }
    sc.c.into_image()
}

fn wall_pieces(sc: &mut Scene, mask: u8) {
    let col = rgb(0.52, 0.55, 0.62);
    let (p0, p1) = (0.32, 0.68);
    // connectors first (behind-to-front order: far ones first)
    if mask & 4 != 0 {
        sc.box3(p0 + 0.05, p1, p1 - 0.05, 1.0, 0.0, 14.0, shade(col, 0.95));
    }
    if mask & 1 != 0 {
        sc.box3(p1, p0 + 0.05, 1.0, p1 - 0.05, 0.0, 14.0, shade(col, 0.95));
    }
    if mask & 8 != 0 {
        sc.box3(p0 + 0.05, 0.0, p1 - 0.05, p0, 0.0, 14.0, shade(col, 0.95));
    }
    if mask & 2 != 0 {
        sc.box3(0.0, p0 + 0.05, p0, p1 - 0.05, 0.0, 14.0, shade(col, 0.95));
    }
    sc.box3(p0, p0, p1, p1, 0.0, 20.0, shade(col, 1.08));
    let t = sc.tint;
    sc.lline((p0, p0, 20.0), (p1, p0, 20.0), 1.4, t);
}

pub fn wall_sprite(def: &BuildingDef, tint: Tint, mask: u8) -> RgbaImage {
    let mut sc = Scene::new(1.0, head_for(def), tint);
    wall_pieces(&mut sc, mask);
    sc.c.into_image()
}

/// Construction scaffolding for a footprint of `s` tiles.
pub fn scaffold_sprite(s: u32, tint: Tint) -> RgbaImage {
    let sf = s as f32;
    let mut sc = Scene::new(sf, 40.0, tint);
    sc.box3(0.0, 0.0, sf, sf, 0.0, 2.0, rgb(0.32, 0.30, 0.28));
    let wood = rgb(0.80, 0.62, 0.30);
    let h = 34.0;
    for (u, v) in [
        (0.1, 0.1),
        (sf - 0.1, 0.1),
        (0.1, sf - 0.1),
        (sf - 0.1, sf - 0.1),
    ] {
        sc.lline(
            (u, v, 2.0),
            (u, v, h),
            2.0,
            shade(wood, if u < 0.5 { 1.0 } else { 0.7 }),
        );
    }
    for z in [h, h * 0.5] {
        sc.lline((0.1, 0.1, z), (sf - 0.1, 0.1, z), 1.6, wood);
        sc.lline((0.1, 0.1, z), (0.1, sf - 0.1, z), 1.6, shade(wood, 1.1));
        sc.lline(
            (sf - 0.1, 0.1, z),
            (sf - 0.1, sf - 0.1, z),
            1.4,
            shade(wood, 0.7),
        );
    }
    sc.lline((0.1, 0.1, 2.0), (sf - 0.1, 0.1, h), 1.2, shade(wood, 0.8));
    sc.lline((0.1, 0.1, h), (0.1, sf - 0.1, 2.0), 1.2, shade(wood, 1.0));
    sc.box3(
        sf * 0.35,
        sf * 0.35,
        sf * 0.35 + 0.35,
        sf * 0.35 + 0.35,
        2.0,
        8.0,
        rgb(0.6, 0.5, 0.4),
    );
    sc.light(0.1, 0.1, h + 2.0, [1.0, 0.75, 0.2, 1.0]);
    sc.c.into_image()
}

/// Burnt rubble left by a destroyed building.
pub fn rubble_sprite(s: u32) -> RgbaImage {
    let sf = s as f32;
    let mut sc = Scene::new(sf, 14.0, Tint::Enemy);
    let (w, h) = (sc.w, sc.h);
    sc.c.fill(
        &[
            sc.p(0.0, 0.0, 0.0),
            sc.p(sf, 0.0, 0.0),
            sc.p(sf, sf, 0.0),
            sc.p(0.0, sf, 0.0),
        ],
        Paint::Solid([0.08, 0.07, 0.07, 0.75]),
    );
    for i in 0..(s * s * 9) {
        let n1 = noise(i as i32, 1, 77);
        let n2 = noise(i as i32, 2, 77);
        let n3 = noise(i as i32, 3, 77);
        let (u, v) = (n1 * sf * 0.9 + 0.05, n2 * sf * 0.9 + 0.05);
        let sz = 0.08 + n3 * 0.18;
        let g = 0.16 + n3 * 0.2;
        sc.box3(
            u,
            v,
            u + sz,
            v + sz,
            0.0,
            2.0 + n3 * 7.0,
            rgb(g + 0.04, g, g - 0.02),
        );
    }
    let _ = (w, h);
    sc.light(sf * 0.4, sf * 0.4, 4.0, [1.0, 0.45, 0.1, 1.0]);
    sc.c.into_image()
}

/// Selection outline diamond for an `s`-tile footprint.
pub fn selection_sprite(s: u32) -> RgbaImage {
    let sf = s as f32;
    let mut sc = Scene::new(sf, 4.0, Tint::Player);
    let col = [1.0, 0.92, 0.35, 1.0];
    let pts = [
        sc.p(0.0, 0.0, 1.0),
        sc.p(sf, 0.0, 1.0),
        sc.p(sf, sf, 1.0),
        sc.p(0.0, sf, 1.0),
    ];
    sc.c.fill(&pts, Paint::Solid(alpha(col, 0.14)));
    for i in 0..4 {
        sc.c.line(pts[i], pts[(i + 1) % 4], 2.2, col);
    }
    sc.c.into_image()
}

// ---------------------------------------------------------------------------
// Ground
// ---------------------------------------------------------------------------

pub const GROUND_VARIANTS: usize = 4;

pub fn ground_tile(variant: usize) -> RgbaImage {
    let tones = [
        rgb(0.13, 0.12, 0.18),
        rgb(0.145, 0.13, 0.20),
        rgb(0.12, 0.14, 0.18),
        rgb(0.15, 0.125, 0.17),
    ];
    let base = tones[variant % tones.len()];
    let mut img = RgbaImage::new(64, 32);
    for y in 0..32 {
        for x in 0..64 {
            let (dx, dy) = (
                (x as f32 + 0.5 - 32.0).abs() / 32.0,
                (y as f32 + 0.5 - 16.0).abs() / 16.0,
            );
            let d = dx + dy;
            if d > 1.0 {
                continue;
            }
            let n = noise(x, y, variant as u32 + 5);
            let mut k = 0.96 + n * 0.08;
            // soft edge highlight on the top-left edges, darker bottom-right
            let (ex, ey) = (x as f32 + 0.5 - 32.0, y as f32 + 0.5 - 16.0);
            if d > 0.93 {
                k *= if ex + ey < 0.0 { 1.14 } else { 0.86 };
            }
            let c = shade(base, k);
            img.put_pixel(
                x as u32,
                y as u32,
                image::Rgba([
                    (c[0] * 255.0) as u8,
                    (c[1] * 255.0) as u8,
                    (c[2] * 255.0) as u8,
                    255,
                ]),
            );
        }
    }
    img
}

// ---------------------------------------------------------------------------
// Units
// ---------------------------------------------------------------------------

pub fn unit_sprite(def: &UnitDef, tint: Tint) -> RgbaImage {
    let mut c = Canvas::new(UNIT_SIZE, UNIT_SIZE);
    let (cx, gy) = (
        UNIT_SIZE as f32 / 2.0,
        UNIT_SIZE as f32 - UNIT_ANCHOR_FROM_BOTTOM,
    );
    let t = tint.color();
    let h = hash(&def.id);
    let tone = 0.85 + (h % 5) as f32 * 0.06;
    let body = mix(rgb(0.50, 0.53, 0.58), t, 0.55);
    let dark = rgb(0.15, 0.16, 0.2);
    let size = 0.8 + (def.housing as f32).sqrt() * 0.12;
    let shadow = [0.0, 0.0, 0.0, 0.35];
    match def.class {
        UnitClass::Infantry => {
            c.ellipse(cx, gy, 6.0 * size, 3.0 * size, Paint::Solid(shadow));
            c.fill(
                &[
                    (cx - 3.5 * size, gy - 1.0),
                    (cx - 3.0 * size, gy - 11.0 * size),
                    (cx + 3.0 * size, gy - 11.0 * size),
                    (cx + 3.5 * size, gy - 1.0),
                ],
                Paint::H(shade(body, 1.2 * tone), shade(body, 0.6)),
            );
            c.circle(cx, gy - 14.0 * size, 3.2 * size, rgb(0.82, 0.78, 0.7));
            c.fill(
                &ellipse_pts(
                    cx,
                    gy - 14.5 * size,
                    3.4 * size,
                    3.0 * size,
                    std::f32::consts::PI,
                    std::f32::consts::TAU,
                    10,
                ),
                Paint::Solid(shade(t, 0.9)),
            );
            c.line(
                (cx + 2.0, gy - 8.0 * size),
                (cx + 9.0 * size, gy - 11.0 * size),
                1.8,
                dark,
            );
            if def.target_pref == openspace_data::TargetPref::Defenses {
                c.circle(
                    cx - 5.0 * size,
                    gy - 7.0 * size,
                    3.0 * size,
                    rgb(0.8, 0.8, 0.85),
                );
            }
        }
        UnitClass::Vehicle | UnitClass::Armor => {
            let big = def.class == UnitClass::Armor;
            let (l, w, z) = if big {
                (15.0, 11.0, 9.0)
            } else {
                (12.0, 8.0, 5.0)
            };
            c.ellipse(cx, gy + 1.0, l + 4.0, 8.0, Paint::Solid(shadow));
            // hull as an iso box in screen space
            let (ax, ay) = (cx, gy + 3.0);
            let (u, v) = ((l * 0.5, -l * 0.25), (-w * 0.5, -w * 0.25));
            let p = |a: f32, b: f32, zz: f32| (ax + u.0 * a + v.0 * b, ay + u.1 * a + v.1 * b - zz);
            c.fill(
                &[
                    p(0.0, 0.0, 0.0),
                    p(0.0, 1.0, 0.0),
                    p(0.0, 1.0, z),
                    p(0.0, 0.0, z),
                ],
                Paint::V(shade(body, 1.0), shade(body, 0.7)),
            );
            c.fill(
                &[
                    p(0.0, 0.0, 0.0),
                    p(1.0, 0.0, 0.0),
                    p(1.0, 0.0, z),
                    p(0.0, 0.0, z),
                ],
                Paint::V(shade(body, 0.62), shade(body, 0.45)),
            );
            c.fill(
                &[
                    p(0.0, 0.0, z),
                    p(1.0, 0.0, z),
                    p(1.0, 1.0, z),
                    p(0.0, 1.0, z),
                ],
                Paint::Solid(shade(body, 1.25 * tone)),
            );
            for (a, b) in [(0.15, 0.0), (0.8, 0.0)] {
                let q = p(a, b, 0.0);
                c.circle(q.0, q.1 - 1.0, if big { 3.2 } else { 2.6 }, dark);
            }
            let top = p(0.5, 0.5, z);
            if big {
                c.ellipse(
                    top.0,
                    top.1 - 2.0,
                    6.0,
                    3.6,
                    Paint::Radial {
                        cx: top.0 - 2.0,
                        cy: top.1 - 4.0,
                        r: 8.0,
                        inner: shade(body, 1.6),
                        outer: shade(body, 0.8),
                    },
                );
                c.line(
                    (top.0, top.1 - 3.0),
                    (top.0 + 15.0, top.1 - 10.0),
                    3.0,
                    dark,
                );
            } else {
                c.line((top.0, top.1 - 2.0), (top.0 + 8.0, top.1 - 6.0), 1.8, dark);
                c.circle(top.0, top.1 - 1.5, 2.2, shade(t, 1.1));
            }
        }
        UnitClass::Mech => {
            c.ellipse(cx, gy + 1.0, 12.0, 6.0, Paint::Solid(shadow));
            for dx in [-6.0f32, 6.0] {
                c.line(
                    (cx + dx, gy - 13.0),
                    (cx + dx * 1.5, gy - 1.0),
                    3.2,
                    shade(body, 0.7),
                );
                c.ellipse(cx + dx * 1.6, gy - 0.5, 3.6, 1.8, Paint::Solid(dark));
            }
            c.fill(
                &[
                    (cx - 9.0, gy - 12.0),
                    (cx - 7.0, gy - 25.0),
                    (cx + 7.0, gy - 25.0),
                    (cx + 9.0, gy - 12.0),
                ],
                Paint::H(shade(body, 1.3), shade(body, 0.6)),
            );
            c.fill(
                &[
                    (cx - 4.0, gy - 25.0),
                    (cx - 3.0, gy - 31.0),
                    (cx + 3.0, gy - 31.0),
                    (cx + 4.0, gy - 25.0),
                ],
                Paint::Solid(shade(body, 1.4)),
            );
            c.line((cx - 2.0, gy - 29.0), (cx + 2.0, gy - 29.0), 1.6, t);
            c.line((cx + 8.0, gy - 21.0), (cx + 17.0, gy - 25.0), 3.4, dark);
            c.line((cx - 8.0, gy - 21.0), (cx - 15.0, gy - 17.0), 3.0, dark);
            c.glow(cx, gy - 18.0, 6.0, alpha(t, 0.8));
        }
        UnitClass::Aircraft => {
            let lift = 17.0;
            c.ellipse(
                cx,
                gy,
                10.0 * size,
                4.5 * size,
                Paint::Solid([0.0, 0.0, 0.0, 0.3]),
            );
            let by = gy - lift;
            let big = def.housing >= 6;
            let wing = if big { 17.0 } else { 12.0 };
            c.fill(
                &[
                    (cx - wing, by + 5.0),
                    (cx, by - 5.0),
                    (cx + wing * 0.8, by - 1.0),
                    (cx + 3.0, by + 6.0),
                ],
                Paint::H(shade(body, 1.3), shade(body, 0.6)),
            );
            c.fill(
                &[
                    (cx - 3.0, by + 6.0),
                    (cx - 8.0, by - 3.0),
                    (cx + 12.0, by - 7.0),
                    (cx + 14.0, by - 4.0),
                ],
                Paint::Solid(shade(body, 0.95)),
            );
            c.ellipse(
                cx + 5.0,
                by - 3.0,
                3.0,
                1.8,
                Paint::Solid(rgb(0.6, 0.9, 1.0)),
            );
            c.line((cx - wing, by + 5.0), (cx - 2.0, by + 2.0), 1.4, t);
            if !big {
                c.line(
                    (cx - 8.0, by - 11.0),
                    (cx + 6.0, by - 13.0),
                    1.0,
                    [0.9, 0.9, 0.95, 0.6],
                );
            } else {
                c.circle(cx - 2.0, by + 6.0, 2.0, dark);
            }
            c.glow(cx - wing + 2.0, by + 5.0, 5.0, alpha(t, 0.8));
        }
    }
    c.into_image()
}

// ---------------------------------------------------------------------------
// Effects, icons
// ---------------------------------------------------------------------------

pub fn explosion_frame(i: usize) -> RgbaImage {
    let mut c = Canvas::new(64, 64);
    let t = (i as f32 + 0.5) / FX_FRAMES as f32;
    let r = 8.0 + t * 22.0;
    let a = 1.0 - t * 0.85;
    c.glow(32.0, 32.0, r * 1.25, [1.0, 0.45, 0.1, 0.55 * a]);
    c.ellipse(
        32.0,
        32.0,
        r,
        r * 0.9,
        Paint::Radial {
            cx: 32.0,
            cy: 32.0,
            r,
            inner: [1.0, 0.95, 0.6, a],
            outer: [1.0, 0.35, 0.05, a * 0.8],
        },
    );
    for k in 0..7 {
        let ang = k as f32 * 0.9 + 0.3;
        let d = r * (0.8 + noise(k, 9, 3) * 0.6);
        c.circle(
            32.0 + ang.cos() * d,
            32.0 + ang.sin() * d * 0.8,
            2.5 * (1.0 - t * 0.6),
            [0.3, 0.25, 0.22, a],
        );
    }
    c.into_image()
}

pub fn shot_sprite() -> RgbaImage {
    let mut c = Canvas::new(16, 16);
    c.glow(8.0, 8.0, 8.0, [1.0, 0.9, 0.4, 0.9]);
    c.circle(8.0, 8.0, 2.2, [1.0, 1.0, 0.9, 1.0]);
    c.into_image()
}

pub fn ring_sprite() -> RgbaImage {
    let mut c = Canvas::new(64, 32);
    c.ellipse(32.0, 16.0, 30.0, 15.0, Paint::Solid([1.0, 0.6, 0.2, 0.8]));
    c.ellipse(32.0, 16.0, 27.0, 13.5, Paint::Solid([0.0; 4]));
    // punch out: draw transparent by rebuilding with ring polygon instead
    let mut c = Canvas::new(64, 32);
    let outer = ellipse_pts(32.0, 16.0, 30.0, 15.0, 0.0, std::f32::consts::TAU, 40);
    c.fill(&outer, Paint::Solid([1.0, 0.6, 0.2, 0.25]));
    for i in 0..40 {
        let (a, b) = (outer[i], outer[i + 1]);
        c.line(a, b, 1.8, [1.0, 0.7, 0.3, 0.95]);
    }
    c.into_image()
}

pub fn icon_sprite(kind: &str) -> RgbaImage {
    let mut c = Canvas::new(16, 16);
    let col = match kind {
        "icon_ferrite" => res_color(ResourceKind::Ferrite),
        "icon_helium3" => res_color(ResourceKind::Helium3),
        "icon_plasma" => res_color(ResourceKind::Plasma),
        _ => rgb(1.0, 0.85, 0.3),
    };
    match kind {
        "icon_ferrite" => c.fill(
            &[(2.0, 12.0), (5.0, 4.0), (13.0, 4.0), (14.0, 12.0)],
            Paint::V(shade(col, 1.3), shade(col, 0.7)),
        ),
        "icon_helium3" => c.ellipse(
            8.0,
            8.0,
            5.5,
            5.5,
            Paint::Radial {
                cx: 6.0,
                cy: 6.0,
                r: 8.0,
                inner: [1.0; 4],
                outer: col,
            },
        ),
        "icon_plasma" => {
            c.glow(8.0, 8.0, 8.0, alpha(col, 0.7));
            c.fill(
                &[(8.0, 1.5), (13.0, 8.0), (8.0, 14.5), (3.0, 8.0)],
                Paint::H(shade(col, 1.4), shade(col, 0.7)),
            );
        }
        _ => {
            c.fill(
                &[(8.0, 1.0), (14.0, 6.0), (8.0, 15.0), (2.0, 6.0)],
                Paint::H([1.0, 0.95, 0.6, 1.0], shade(col, 0.8)),
            );
            c.line((2.0, 6.0), (14.0, 6.0), 0.8, [1.0, 1.0, 1.0, 0.6]);
        }
    }
    c.into_image()
}

pub fn app_icon() -> RgbaImage {
    let mut c = Canvas::new(64, 64);
    c.ellipse(
        32.0,
        32.0,
        30.0,
        30.0,
        Paint::Radial {
            cx: 24.0,
            cy: 20.0,
            r: 44.0,
            inner: rgb(0.16, 0.2, 0.38),
            outer: rgb(0.03, 0.04, 0.09),
        },
    );
    let pts = [(32.0, 10.0), (50.0, 32.0), (32.0, 54.0), (14.0, 32.0)];
    c.fill(&pts, Paint::H(rgb(0.45, 0.9, 1.0), rgb(0.1, 0.4, 0.8)));
    c.fill(
        &[(32.0, 20.0), (42.0, 32.0), (32.0, 44.0), (22.0, 32.0)],
        Paint::Solid(rgb(0.03, 0.05, 0.12)),
    );
    c.glow(32.0, 32.0, 10.0, [1.0, 1.0, 1.0, 0.9]);
    c.into_image()
}

// ---------------------------------------------------------------------------
// Whole set
// ---------------------------------------------------------------------------

/// Highest footprint size used for scaffolds/rubble/selection.
fn max_size(content: &Content) -> u32 {
    content
        .buildings
        .iter()
        .map(|b| b.size as u32)
        .max()
        .unwrap_or(1)
}

/// Every sprite for the given content as `(key, image)` pairs.
pub fn generate_all(content: &Content) -> Vec<(String, RgbaImage)> {
    let mut out: Vec<(String, RgbaImage)> = Vec::new();
    for v in 0..GROUND_VARIANTS {
        out.push((format!("tile_{v}"), ground_tile(v)));
    }
    for tint in Tint::ALL {
        for b in &content.buildings {
            if b.kind == BuildingKind::Wall {
                for mask in 0..16u8 {
                    out.push((wall_key(&b.id, tint, mask), wall_sprite(b, tint, mask)));
                }
            }
            out.push((building_key(&b.id, tint), building_sprite(b, tint)));
        }
        for u in &content.units {
            out.push((unit_key(&u.id, tint), unit_sprite(u, tint)));
        }
    }
    for s in 1..=max_size(content) {
        out.push((format!("scaffold_{s}"), scaffold_sprite(s, Tint::Player)));
        out.push((format!("rubble_{s}"), rubble_sprite(s)));
        out.push((format!("select_{s}"), selection_sprite(s)));
    }
    for i in 0..FX_FRAMES {
        out.push((format!("fx_explosion_{i}"), explosion_frame(i)));
    }
    out.push(("fx_shot".into(), shot_sprite()));
    out.push(("fx_ring".into(), ring_sprite()));
    for k in ["icon_ferrite", "icon_helium3", "icon_plasma", "icon_shard"] {
        out.push((k.into(), icon_sprite(k)));
    }
    out.push(("app_icon".into(), app_icon()));
    out
}

/// Look for `<key>.png` overrides in `dirs` (first hit wins) and replace
/// generated images. A building override without a team suffix also applies to
/// the tinted variants unless a specific file exists.
pub fn apply_overrides(images: &mut [(String, RgbaImage)], dirs: &[std::path::PathBuf]) -> usize {
    let mut n = 0;
    for (key, img) in images.iter_mut() {
        let base = key.trim_end_matches("_enemy").trim_end_matches("_npc");
        for d in dirs {
            let specific = d.join(format!("{key}.png"));
            let generic = d.join(format!("{base}.png"));
            let path = if specific.is_file() {
                Some(specific)
            } else if generic.is_file() {
                Some(generic)
            } else {
                None
            };
            if let Some(p) = path {
                if let Ok(loaded) = image::open(&p) {
                    *img = loaded.to_rgba8();
                    n += 1;
                    break;
                }
            }
        }
    }
    n
}

trait MapA {
    fn map_a(self, a: f32) -> C;
}
impl MapA for C {
    fn map_a(self, a: f32) -> C {
        alpha(self, a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opaque_pixels(img: &RgbaImage) -> usize {
        img.pixels().filter(|p| p.0[3] > 0).count()
    }

    #[test]
    fn every_building_and_unit_has_sprites() {
        let content = Content::builtin();
        let all = generate_all(&content);
        let map: std::collections::HashMap<_, _> =
            all.iter().map(|(k, v)| (k.clone(), v)).collect();
        for b in &content.buildings {
            for t in Tint::ALL {
                let img = map
                    .get(&building_key(&b.id, t))
                    .unwrap_or_else(|| panic!("missing {}", b.id));
                assert!(opaque_pixels(img) > 100, "{} empty", b.id);
                assert_eq!(img.width(), 64 * b.size as u32);
            }
        }
        for u in &content.units {
            for t in Tint::ALL {
                let img = map
                    .get(&unit_key(&u.id, t))
                    .unwrap_or_else(|| panic!("missing {}", u.id));
                assert!(opaque_pixels(img) > 40, "{} empty", u.id);
                assert_eq!((img.width(), img.height()), (UNIT_SIZE, UNIT_SIZE));
            }
        }
        for v in 0..GROUND_VARIANTS {
            assert!(opaque_pixels(map[&format!("tile_{v}")]) > 800);
        }
        for i in 0..FX_FRAMES {
            assert!(opaque_pixels(map[&format!("fx_explosion_{i}")]) > 50);
        }
    }

    #[test]
    fn walls_have_connection_variants() {
        let content = Content::builtin();
        let all = generate_all(&content);
        let wall = content
            .buildings
            .iter()
            .find(|b| b.kind == BuildingKind::Wall)
            .unwrap();
        let a = all
            .iter()
            .find(|(k, _)| *k == wall_key(&wall.id, Tint::Player, 0))
            .unwrap();
        let b = all
            .iter()
            .find(|(k, _)| *k == wall_key(&wall.id, Tint::Player, 15))
            .unwrap();
        assert!(opaque_pixels(&b.1) > opaque_pixels(&a.1));
    }

    #[test]
    fn keys_unique() {
        let all = generate_all(&Content::builtin());
        let set: std::collections::HashSet<_> = all.iter().map(|(k, _)| k.clone()).collect();
        assert_eq!(set.len(), all.len());
    }
}
