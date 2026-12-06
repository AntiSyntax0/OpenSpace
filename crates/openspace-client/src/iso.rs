//! Isometric projection helpers (pure math, no GPU).
//!
//! Tile `(x, y)` maps to world coordinates `((x - y) * 32, (x + y) * 16)` with
//! the world Y axis pointing up: `+x` runs up-right, `+y` runs up-left, and the
//! tile origin `(x, y)` is the *bottom* vertex of the tile diamond. This is the
//! same convention the sprite generator uses (a sprite's bottom-centre is its
//! footprint origin, the footprint extends up the screen). Tiles are 64x32 px
//! diamonds. Larger `x + y` is further away (higher on screen), so depth
//! sorting draws by descending `x + y`.

pub const TILE_W: f32 = 64.0;
pub const TILE_H: f32 = 32.0;

/// Tile (fractional) coordinates -> world coordinates (y up).
pub fn tile_to_world(x: f32, y: f32) -> (f32, f32) {
    ((x - y) * TILE_W / 2.0, (x + y) * TILE_H / 2.0)
}

/// World coordinates (y up) -> fractional tile coordinates.
pub fn world_to_tile(wx: f32, wy: f32) -> (f32, f32) {
    let a = wx / (TILE_W / 2.0); // x - y
    let b = wy / (TILE_H / 2.0); // x + y
    ((a + b) / 2.0, (b - a) / 2.0)
}

/// Sort key: draw items with a larger key first.
pub fn depth(x: f32, y: f32) -> f32 {
    x + y
}

/// 2D camera over the iso world. `x`/`y` is the world point at the screen centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

impl Camera {
    pub const MIN_ZOOM: f32 = 0.3;
    pub const MAX_ZOOM: f32 = 3.0;

    /// Camera centred on the middle of a `size`-tile base.
    pub fn centered_on_base(size: f32) -> Self {
        let (x, y) = tile_to_world(size / 2.0, size / 2.0);
        Camera { x, y, zoom: 1.0 }
    }

    /// World (y up) -> screen (y down) relative to the viewport centre.
    pub fn world_to_screen(&self, centre: (f32, f32), w: (f32, f32)) -> (f32, f32) {
        (
            centre.0 + (w.0 - self.x) * self.zoom,
            centre.1 - (w.1 - self.y) * self.zoom,
        )
    }

    pub fn screen_to_world(&self, centre: (f32, f32), s: (f32, f32)) -> (f32, f32) {
        (
            self.x + (s.0 - centre.0) / self.zoom,
            self.y - (s.1 - centre.1) / self.zoom,
        )
    }

    pub fn tile_to_screen(&self, centre: (f32, f32), t: (f32, f32)) -> (f32, f32) {
        self.world_to_screen(centre, tile_to_world(t.0, t.1))
    }

    /// Screen position -> fractional tile coordinates (picking).
    pub fn screen_to_tile(&self, centre: (f32, f32), s: (f32, f32)) -> (f32, f32) {
        let w = self.screen_to_world(centre, s);
        world_to_tile(w.0, w.1)
    }

    pub fn zoom_by(&mut self, factor: f32) {
        self.zoom = (self.zoom * factor).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
    }

    /// Keep the camera within the base diamond (plus a margin).
    pub fn clamp_to_base(&mut self, size: f32) {
        let (lo_x, hi_x) = (-size * TILE_W / 2.0 - 200.0, size * TILE_W / 2.0 + 200.0);
        let (lo_y, hi_y) = (-200.0, size * TILE_H + 200.0);
        self.x = self.x.clamp(lo_x, hi_x);
        self.y = self.y.clamp(lo_y, hi_y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_roundtrip() {
        for x in [0.0f32, 1.0, 5.5, 20.25, 39.9] {
            for y in [0.0f32, 3.0, 7.75, 40.0] {
                let (wx, wy) = tile_to_world(x, y);
                let (tx, ty) = world_to_tile(wx, wy);
                assert!(
                    (tx - x).abs() < 1e-3 && (ty - y).abs() < 1e-3,
                    "{x},{y} -> {tx},{ty}"
                );
            }
        }
        assert_eq!(tile_to_world(1.0, 0.0), (32.0, 16.0));
        assert_eq!(tile_to_world(0.0, 1.0), (-32.0, 16.0));
    }

    #[test]
    fn screen_picking_roundtrip() {
        let cam = Camera {
            x: 120.0,
            y: -300.0,
            zoom: 1.7,
        };
        let centre = (640.0, 400.0);
        for (x, y) in [(3.2f32, 8.1f32), (19.5, 19.5), (30.0, 2.0)] {
            let s = cam.tile_to_screen(centre, (x, y));
            let (tx, ty) = cam.screen_to_tile(centre, s);
            assert!((tx - x).abs() < 1e-3 && (ty - y).abs() < 1e-3);
        }
    }

    #[test]
    fn depth_orders_far_first() {
        assert!(depth(10.0, 10.0) > depth(2.0, 3.0));
    }

    #[test]
    fn zoom_clamps() {
        let mut c = Camera::centered_on_base(40.0);
        c.zoom_by(100.0);
        assert_eq!(c.zoom, Camera::MAX_ZOOM);
        c.zoom_by(0.0001);
        assert_eq!(c.zoom, Camera::MIN_ZOOM);
    }
}
