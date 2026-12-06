//! Base layouts and placement rules.

use openspace_data::{BASE_SIZE, BuildingKind, Content, TILE};
use serde::{Deserialize, Serialize};

/// A building placed on a base grid. `level` 0 means "under initial construction".
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PlacedBuilding {
    pub id: u32,
    pub def: String,
    pub level: u8,
    pub x: i16,
    pub y: i16,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BaseLayout {
    pub buildings: Vec<PlacedBuilding>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlacementError {
    UnknownBuilding,
    OutOfBounds,
    Overlaps(u32),
    LimitReached,
    CoreLevelTooLow(u8),
    MaxLevel,
    NotFound,
}

impl std::fmt::Display for PlacementError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlacementError::UnknownBuilding => write!(f, "unknown building"),
            PlacementError::OutOfBounds => write!(f, "out of bounds"),
            PlacementError::Overlaps(id) => write!(f, "overlaps building #{id}"),
            PlacementError::LimitReached => write!(f, "building limit reached for this Core level"),
            PlacementError::CoreLevelTooLow(l) => write!(f, "requires Command Core level {l}"),
            PlacementError::MaxLevel => write!(f, "already at max level"),
            PlacementError::NotFound => write!(f, "building not found"),
        }
    }
}

impl std::error::Error for PlacementError {}

impl BaseLayout {
    pub fn get(&self, id: u32) -> Option<&PlacedBuilding> {
        self.buildings.iter().find(|b| b.id == id)
    }
    pub fn get_mut(&mut self, id: u32) -> Option<&mut PlacedBuilding> {
        self.buildings.iter_mut().find(|b| b.id == id)
    }
    pub fn next_id(&self) -> u32 {
        self.buildings.iter().map(|b| b.id).max().unwrap_or(0) + 1
    }
    pub fn count_of(&self, def: &str) -> u16 {
        self.buildings.iter().filter(|b| b.def == def).count() as u16
    }
    pub fn core_level(&self, content: &Content) -> u8 {
        let core = content.core();
        self.buildings
            .iter()
            .filter(|b| b.def == core.id)
            .map(|b| b.level)
            .max()
            .unwrap_or(0)
    }

    /// Check that a building of `def` can stand at (x, y) without overlapping
    /// anything (ignoring building `ignore`).
    pub fn check_spot(
        &self,
        content: &Content,
        def: &str,
        x: i16,
        y: i16,
        ignore: Option<u32>,
    ) -> Result<(), PlacementError> {
        let d = content
            .building(def)
            .ok_or(PlacementError::UnknownBuilding)?;
        let s = d.size as i16;
        if x < 0 || y < 0 || x + s > BASE_SIZE as i16 || y + s > BASE_SIZE as i16 {
            return Err(PlacementError::OutOfBounds);
        }
        for b in &self.buildings {
            if Some(b.id) == ignore {
                continue;
            }
            let Some(bd) = content.building(&b.def) else {
                continue;
            };
            let bs = bd.size as i16;
            if x < b.x + bs && b.x < x + s && y < b.y + bs && b.y < y + s {
                return Err(PlacementError::Overlaps(b.id));
            }
        }
        Ok(())
    }

    /// Full validation for placing a brand new building.
    pub fn check_new(
        &self,
        content: &Content,
        def: &str,
        x: i16,
        y: i16,
    ) -> Result<(), PlacementError> {
        let d = content
            .building(def)
            .ok_or(PlacementError::UnknownBuilding)?;
        let core = self.core_level(content);
        if d.kind != BuildingKind::Core {
            let need = d.core_required_for(1);
            if core < need {
                return Err(PlacementError::CoreLevelTooLow(need));
            }
        }
        if self.count_of(def) >= d.max_count_at_core(core.max(1)) {
            return Err(PlacementError::LimitReached);
        }
        self.check_spot(content, def, x, y, None)
    }

    /// Validation for upgrading building `id` to the next level.
    pub fn check_upgrade(&self, content: &Content, id: u32) -> Result<u8, PlacementError> {
        let b = self.get(id).ok_or(PlacementError::NotFound)?;
        let d = content
            .building(&b.def)
            .ok_or(PlacementError::UnknownBuilding)?;
        let target = b.level + 1;
        if target > d.max_level {
            return Err(PlacementError::MaxLevel);
        }
        if d.kind != BuildingKind::Core {
            let need = d.core_required_for(target);
            if self.core_level(content) < need {
                return Err(PlacementError::CoreLevelTooLow(need));
            }
        }
        Ok(target)
    }

    /// Building footprints in milli-tiles: (id, x0, y0, x1, y1).
    pub fn rects<'a>(
        &'a self,
        content: &'a Content,
    ) -> impl Iterator<Item = (u32, i32, i32, i32, i32)> + 'a {
        self.buildings.iter().filter_map(move |b| {
            let d = content.building(&b.def)?;
            let x0 = b.x as i32 * TILE;
            let y0 = b.y as i32 * TILE;
            let s = d.size as i32 * TILE;
            Some((b.id, x0, y0, x0 + s, y0 + s))
        })
    }
}

/// True if an attacker may deploy at milli-tile point (px, py), given the
/// footprints of the (still standing) buildings.
pub fn can_deploy_at(
    px: i32,
    py: i32,
    clearance_tiles: u32,
    rects: impl Iterator<Item = (i32, i32, i32, i32)>,
) -> bool {
    let max = BASE_SIZE * TILE;
    if px < 0 || py < 0 || px > max || py > max {
        return false;
    }
    let clear = clearance_tiles as i64 * TILE as i64;
    for (x0, y0, x1, y1) in rects {
        if crate::math::dist_to_rect(px, py, x0, y0, x1, y1) < clear {
            return false;
        }
    }
    true
}

/// The layout every new player starts with.
pub fn starter_layout(content: &Content) -> BaseLayout {
    let mut l = BaseLayout::default();
    let core = content.core().id.clone();
    let mut add = |def: &str, x: i16, y: i16| {
        if content.building(def).is_some() {
            let id = l.next_id();
            l.buildings.push(PlacedBuilding {
                id,
                def: def.to_string(),
                level: 1,
                x,
                y,
            });
        }
    };
    add(&core, 18, 18);
    add("drone_bay", 23, 18);
    add("ferrite_drill", 14, 18);
    add("helium_siphon", 14, 21);
    add("ferrite_silo", 18, 23);
    add("helium_tank", 21, 23);
    add("assault_foundry", 24, 22);
    add("railgun", 20, 15);
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_valid() {
        let c = Content::builtin();
        let l = starter_layout(&c);
        for b in &l.buildings {
            l.check_spot(&c, &b.def, b.x, b.y, Some(b.id)).unwrap();
        }
        assert_eq!(l.core_level(&c), 1);
    }

    #[test]
    fn overlap_detected() {
        let c = Content::builtin();
        let l = starter_layout(&c);
        assert!(matches!(
            l.check_new(&c, "railgun", 18, 18),
            Err(PlacementError::Overlaps(_))
        ));
        assert!(matches!(
            l.check_new(&c, "railgun", 39, 39),
            Err(PlacementError::OutOfBounds)
        ));
        assert!(l.check_new(&c, "railgun", 2, 2).is_ok());
        assert!(matches!(
            l.check_new(&c, "missile_silo", 2, 2),
            Err(PlacementError::CoreLevelTooLow(_))
        ));
    }

    #[test]
    fn deploy_zone() {
        let c = Content::builtin();
        let l = starter_layout(&c);
        let rects: Vec<_> = l.rects(&c).map(|(_, a, b, cc, d)| (a, b, cc, d)).collect();
        assert!(can_deploy_at(500, 500, 3, rects.iter().copied()));
        assert!(!can_deploy_at(19_000, 19_000, 3, rects.iter().copied()));
    }
}
