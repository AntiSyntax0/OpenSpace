//! Client-side economy helpers: resource extrapolation and server clock.

use openspace_data::{ResourceKind, Resources};

/// Resources `elapsed_secs` after the snapshot: stored + production, capped at
/// capacity. Resources already above capacity (loot) are never reduced.
pub fn extrapolate(
    stored: &Resources,
    capacity: &Resources,
    per_hour: &Resources,
    elapsed_secs: f64,
) -> Resources {
    let mut out = *stored;
    let elapsed = elapsed_secs.max(0.0);
    for k in ResourceKind::ALL {
        let cur = stored.get(k);
        let cap = capacity.get(k);
        if cur >= cap {
            continue;
        }
        let add = (per_hour.get(k) as f64 * elapsed / 3600.0).floor() as u64;
        *out.get_mut(k) = cur.saturating_add(add).min(cap);
    }
    out
}

/// Maps local monotonic time to server unix time using the last snapshot.
#[derive(Clone, Copy, Debug)]
pub struct ServerClock {
    pub server_time: i64,
    pub at: std::time::Instant,
}

impl ServerClock {
    pub fn new(server_time: i64) -> Self {
        Self {
            server_time,
            at: std::time::Instant::now(),
        }
    }
    pub fn elapsed(&self) -> f64 {
        self.at.elapsed().as_secs_f64()
    }
    pub fn now(&self) -> i64 {
        self.server_time + self.elapsed() as i64
    }
}

/// "1h 02m", "3m 05s", "12s".
pub fn fmt_duration(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 86_400 {
        format!("{}d {:02}h", s / 86_400, (s % 86_400) / 3600)
    } else if s >= 3600 {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

/// Compact number: 1.2k, 3.4M.
pub fn fmt_num(n: u64) -> String {
    if n >= 10_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 10_000 {
        format!("{:.1}k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openspace_data::Content;
    use openspace_sim::econ::{accrue, base_stats};
    use openspace_sim::layout::starter_layout;

    #[test]
    fn extrapolation_matches_server_accrue() {
        let c = Content::builtin();
        let l = starter_layout(&c);
        let st = base_stats(&c, &l);
        let stored = Resources::new(100, 50, 0);
        for secs in [0u64, 1, 59, 600, 3600, 100_000_000] {
            let a = accrue(stored, &st, secs);
            let b = extrapolate(&stored, &st.capacity, &st.production_per_hour, secs as f64);
            assert!(b.ferrite.abs_diff(a.ferrite) <= 1, "{secs}: {a:?} vs {b:?}");
            assert!(b.helium3.abs_diff(a.helium3) <= 1);
        }
    }

    #[test]
    fn caps_and_keeps_overflow() {
        let cap = Resources::new(1000, 1000, 1000);
        let prod = Resources::new(3600, 0, 0);
        assert_eq!(
            extrapolate(&Resources::new(990, 0, 0), &cap, &prod, 100.0).ferrite,
            1000
        );
        assert_eq!(
            extrapolate(&Resources::new(2000, 0, 0), &cap, &prod, 100.0).ferrite,
            2000
        );
        assert_eq!(
            extrapolate(&Resources::new(0, 0, 0), &cap, &prod, 10.5).ferrite,
            10
        );
    }

    #[test]
    fn formatting() {
        assert_eq!(fmt_duration(65), "1m 05s");
        assert_eq!(fmt_duration(3720), "1h 02m");
        assert_eq!(fmt_duration(-4), "0s");
        assert_eq!(fmt_num(12_345), "12.3k");
        assert_eq!(fmt_num(999), "999");
    }
}
