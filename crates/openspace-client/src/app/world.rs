//! Drawing the iso world through the egui painter.

use super::textures::Textures;
use crate::iso::{self, Camera};
use crate::sprites::{self, Tint};
use bevy_egui::egui::{self, Color32, Painter, Pos2, Rect, Stroke, Vec2};
use openspace_data::{BASE_SIZE, BuildingKind, Content};
use openspace_sim::PlacedBuilding;
use std::collections::HashMap;

pub struct View<'a> {
    pub painter: &'a Painter,
    pub centre: Pos2,
    pub cam: Camera,
    pub tex: &'a Textures,
}

pub fn dim(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

impl<'a> View<'a> {
    pub fn pos(&self, tx: f32, ty: f32) -> Pos2 {
        let (sx, sy) = self
            .cam
            .tile_to_screen((self.centre.x, self.centre.y), (tx, ty));
        Pos2::new(sx, sy)
    }

    pub fn tile_at(&self, p: Pos2) -> (f32, f32) {
        self.cam
            .screen_to_tile((self.centre.x, self.centre.y), (p.x, p.y))
    }

    /// Draw sprite `key` with its bottom-centre at `at`. Returns false if missing.
    pub fn sprite(&self, key: &str, at: Pos2, tint: Color32) -> bool {
        self.sprite_scaled(key, at, 1.0, 0.0, tint)
    }

    /// `lift` is a screen-space offset (px at zoom 1) added above the anchor.
    pub fn sprite_scaled(&self, key: &str, at: Pos2, scale: f32, lift: f32, tint: Color32) -> bool {
        let Some(t) = self.tex.get(key) else {
            return false;
        };
        let z = self.cam.zoom * scale;
        let size = t.size * z;
        let rect = Rect::from_min_size(
            Pos2::new(at.x - size.x / 2.0, at.y - size.y - lift * self.cam.zoom),
            size,
        );
        if !rect.intersects(self.painter.clip_rect()) {
            return true;
        }
        self.painter.image(
            t.handle.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            tint,
        );
        true
    }

    /// Centre-anchored sprite (effects).
    pub fn sprite_centered(&self, key: &str, at: Pos2, scale: f32, tint: Color32) {
        if let Some(t) = self.tex.get(key) {
            let size = t.size * self.cam.zoom * scale;
            let rect = Rect::from_center_size(at, size);
            self.painter.image(
                t.handle.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                tint,
            );
        }
    }

    pub fn ground(&self, size: i32) {
        let clip = self.painter.clip_rect().expand(40.0);
        for sum in (0..(size * 2 - 1)).rev() {
            for x in 0..size {
                let y = sum - x;
                if !(0..size).contains(&y) {
                    continue;
                }
                let at = self.pos(x as f32, y as f32);
                if !clip.contains(at) {
                    continue;
                }
                let v = if (x + y) % 2 == 0 { 0 } else { 1 }
                    + if (x * 7 + y * 13) % 11 == 0 { 2 } else { 0 };
                self.sprite(&format!("tile_{v}"), at, Color32::WHITE);
            }
        }
    }

    /// Filled diamond covering the footprint (x, y, w, h tiles).
    pub fn diamond(&self, x: f32, y: f32, w: f32, h: f32, fill: Color32, stroke: Stroke) {
        let pts = vec![
            self.pos(x, y),
            self.pos(x + w, y),
            self.pos(x + w, y + h),
            self.pos(x, y + h),
        ];
        self.painter
            .add(egui::Shape::convex_polygon(pts, fill, stroke));
    }

    pub fn bar(&self, at: Pos2, width: f32, frac: f32, fill: Color32) {
        let w = width * self.cam.zoom.clamp(0.6, 1.6);
        let r = Rect::from_min_size(Pos2::new(at.x - w / 2.0, at.y), Vec2::new(w, 4.0));
        self.painter
            .rect_filled(r, 1.0, Color32::from_black_alpha(190));
        let mut f = r;
        f.set_width((w * frac.clamp(0.0, 1.0)).max(0.0));
        self.painter.rect_filled(f, 1.0, fill);
    }
}

pub fn hp_color(frac: f32) -> Color32 {
    if frac > 0.6 {
        Color32::from_rgb(80, 220, 120)
    } else if frac > 0.3 {
        Color32::from_rgb(240, 200, 60)
    } else {
        Color32::from_rgb(235, 70, 60)
    }
}

/// Wall connection masks (bit0 +x, bit1 -x, bit2 +y, bit3 -y) per building id.
pub fn wall_masks(content: &Content, buildings: &[PlacedBuilding]) -> HashMap<u32, u8> {
    let walls: std::collections::HashSet<(i16, i16)> = buildings
        .iter()
        .filter(|b| {
            content
                .building(&b.def)
                .is_some_and(|d| d.kind == BuildingKind::Wall)
        })
        .map(|b| (b.x, b.y))
        .collect();
    let mut out = HashMap::new();
    for b in buildings {
        if walls.contains(&(b.x, b.y))
            && content
                .building(&b.def)
                .is_some_and(|d| d.kind == BuildingKind::Wall)
        {
            let mut m = 0u8;
            if walls.contains(&(b.x + 1, b.y)) {
                m |= 1;
            }
            if walls.contains(&(b.x - 1, b.y)) {
                m |= 2;
            }
            if walls.contains(&(b.x, b.y + 1)) {
                m |= 4;
            }
            if walls.contains(&(b.x, b.y - 1)) {
                m |= 8;
            }
            out.insert(b.id, m);
        }
    }
    out
}

/// Sprite key for a placed building.
pub fn building_sprite_key(
    content: &Content,
    b: &PlacedBuilding,
    tint: Tint,
    masks: &HashMap<u32, u8>,
) -> Option<String> {
    let def = content.building(&b.def)?;
    Some(if def.kind == BuildingKind::Wall {
        sprites::wall_key(&def.id, tint, masks.get(&b.id).copied().unwrap_or(0))
    } else {
        sprites::building_key(&def.id, tint)
    })
}

pub fn tint_color(t: Tint) -> Color32 {
    let c = t.color();
    Color32::from_rgb(
        (c[0] * 255.0) as u8,
        (c[1] * 255.0) as u8,
        (c[2] * 255.0) as u8,
    )
}

/// Draw one building (any state).
#[allow(clippy::too_many_arguments)]
pub fn draw_building(
    v: &View,
    content: &Content,
    b: &PlacedBuilding,
    tint: Tint,
    masks: &HashMap<u32, u8>,
    ghost: Option<Color32>,
    selected: bool,
    show_level: bool,
) {
    let Some(def) = content.building(&b.def) else {
        return;
    };
    let at = v.pos(b.x as f32, b.y as f32);
    let col = ghost.unwrap_or(Color32::WHITE);
    if selected {
        v.sprite(&format!("select_{}", def.size), at, Color32::WHITE);
    }
    if b.level == 0 && ghost.is_none() {
        v.sprite(&format!("scaffold_{}", def.size), at, Color32::WHITE);
    } else if let Some(k) = building_sprite_key(content, b, tint, masks) {
        v.sprite(&k, at, col);
    }
    if show_level && b.level > 0 && v.cam.zoom >= 0.45 && def.kind != BuildingKind::Wall {
        let p = Pos2::new(at.x, at.y - 6.0 * v.cam.zoom);
        let r = Rect::from_center_size(p, Vec2::new(22.0, 12.0) * v.cam.zoom.clamp(0.7, 1.3));
        v.painter
            .rect_filled(r, 3.0, Color32::from_black_alpha(170));
        v.painter.text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            format!("{}", b.level),
            egui::FontId::proportional(10.0 * v.cam.zoom.clamp(0.7, 1.3)),
            tint_color(tint),
        );
    }
}

pub fn base_size() -> i32 {
    BASE_SIZE
}

pub fn depth_of(b: &PlacedBuilding, content: &Content) -> f32 {
    let s = content
        .building(&b.def)
        .map(|d| d.size as f32)
        .unwrap_or(1.0);
    // Depth by the far corner so tall sprites sort correctly.
    iso::depth(b.x as f32 + s, b.y as f32 + s)
}
