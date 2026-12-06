//! Integer helpers.

/// Integer square root (floor), deterministic on all platforms.
pub fn isqrt(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let mut x = n;
    let mut y = x.div_ceil(2);
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

pub fn dist2(ax: i32, ay: i32, bx: i32, by: i32) -> i64 {
    let dx = (ax - bx) as i64;
    let dy = (ay - by) as i64;
    dx * dx + dy * dy
}

pub fn dist(ax: i32, ay: i32, bx: i32, by: i32) -> i64 {
    isqrt(dist2(ax, ay, bx, by) as u64) as i64
}

/// Distance from a point to an axis-aligned rectangle [x0,x1]x[y0,y1] (0 if inside).
pub fn dist_to_rect(px: i32, py: i32, x0: i32, y0: i32, x1: i32, y1: i32) -> i64 {
    let cx = px.clamp(x0, x1);
    let cy = py.clamp(y0, y1);
    dist(px, py, cx, cy)
}

/// Step from (x,y) towards (tx,ty) by at most `step`. Returns new position.
pub fn step_towards(x: i32, y: i32, tx: i32, ty: i32, step: i32) -> (i32, i32) {
    let d = dist(x, y, tx, ty);
    if d <= step as i64 || d == 0 {
        return (tx, ty);
    }
    let nx = x as i64 + (tx - x) as i64 * step as i64 / d;
    let ny = y as i64 + (ty - y) as i64 * step as i64 / d;
    (nx as i32, ny as i32)
}

/// Small deterministic PRNG (xorshift64*).
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }
    /// Uniform in [0, n).
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next_u64() % n }
    }
    /// Uniform in [lo, hi].
    pub fn range_i32(&mut self, lo: i32, hi: i32) -> i32 {
        if hi <= lo {
            return lo;
        }
        lo + self.below((hi - lo + 1) as u64) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sqrt() {
        for n in 0..10_000u64 {
            let r = isqrt(n);
            assert!(r * r <= n && (r + 1) * (r + 1) > n);
        }
        assert_eq!(isqrt(u32::MAX as u64 * 4), 131071);
    }
    #[test]
    fn stepping() {
        assert_eq!(step_towards(0, 0, 1000, 0, 100), (100, 0));
        assert_eq!(step_towards(0, 0, 50, 0, 100), (50, 0));
    }
}
