//! Inchworm enemy entity (JN object type 9, DOS name `INCHWORM`, episodes
//! 2 and 3).
//!
//! Behaviour measured on the DOS game by reading its live object table each
//! frame (`work/obj_probe_dos.py`, Episode 2 board 1, probes worm1-worm5):
//!
//! - the JN `counter` counts 0..=3, one step per tick; on the tick it wraps
//!   to 0 the worm takes one inch: `state_count` toggles 0/1 and `x` moves by
//!   `x_speed` (authored +-2), i.e. 2 px every four ticks;
//! - when a wall is directly ahead or the floor ends under the next column,
//!   that inch reverses `x_speed` instead of moving (the pose still toggles);
//!   seen at x 704 (floor edge) and x 624 (wall) on board 1;
//! - drawn from SHA tileset 22 (16 x 8): tile `state_count` heading right,
//!   tile `3 + state_count` heading left (tile 2 is a 2 x 2 placeholder);
//! - contact costs Jill health (the DOS health bar drops one step);
//! - a knife thrown standing flies over it (y 626..636 against the worm's
//!   648..655) and Jill cannot throw while ducking, so knives never meet it;
//!   the port lets them pass.
//! - like every enemy it only moves near the view (worms far from Jill held
//!   still in the probe), which the level loop already provides.

use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use super::enemy_shared::{blocked_ahead, floor_under_next};
use crate::asset_cache::AssetCache;

/// SHA tileset holding the inchworm frames.
const TILESET: u8 = 22;
/// First left-facing frame.
const LEFT_TILES: u16 = 3;
/// Ticks per inch (the counter period).
const INCH_TICKS: i32 = 4;
/// Speed when the record carries none.
const DEFAULT_SPEED: i32 = -2;

/// A slow floor-crawling worm.
pub struct InchwormEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Authored width.
    w: i32,
    /// Authored height.
    h: i32,
    /// Pixels per inch; its sign is the heading.
    x_speed: i32,
    /// Tick counter, 0..=3 (the DOS `counter`).
    counter: i32,
    /// Pose, 0 or 1 (the DOS `state_count`).
    pose: i32,
    /// Set when the worm touches Jill; taken by the level loop.
    pending_kill: Option<DeathKind>,
    /// Source record, re-emitted with live state.
    origin: JnObject,
}

impl InchwormEntity {
    /// Builds an inchworm from its JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let speed = i32::from(item.x_speed());
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w: i32::from(item.width()).max(1),
            h: i32::from(item.height()).max(1),
            x_speed: if speed == 0 { DEFAULT_SPEED } else { speed },
            counter: i32::from(item.counter()).rem_euclid(INCH_TICKS),
            pose: i32::from(item.state_count() & 1),
            pending_kill: None,
            origin: item.clone(),
        }
    }

    /// Advances one game tick against `backgrounds`.
    fn step(&mut self, backgrounds: &BackgroundGrid) {
        self.counter = (self.counter + 1) % INCH_TICKS;
        if self.counter != 0 {
            return;
        }
        self.pose ^= 1;
        let (x, y, w, h, xd) = (self.x, self.y, self.w, self.h, self.x_speed);
        if blocked_ahead(backgrounds, x, y, w, h, xd) || !floor_under_next(backgrounds, x, y, w, h, xd)
        {
            self.x_speed = -xd;
        } else {
            self.x += xd;
        }
    }

    /// The frame for the current heading and pose.
    fn tile(&self) -> u16 {
        let base = if self.x_speed < 0 { LEFT_TILES } else { 0 };
        base + self.pose as u16
    }
}

impl ObjectEntity for InchwormEntity {
    /// Crawls one tick.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        self.step(backgrounds);
    }

    /// Draws the current frame.
    fn draw(&self) -> Option<RenderCommand> {
        Some(RenderCommand::Blit {
            tileset: TILESET,
            tile: self.tile(),
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// Touching the worm costs Jill health.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {
        self.pending_kill = Some(DeathKind::Enemy);
    }

    /// Knives never reach it in DOS (see the module docs).
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// The authored box at the live position.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Kept out of the projectile pass; player contact is unaffected.
    fn is_decorative(&self) -> bool {
        true
    }

    /// Writes back position, heading, pose and counter.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(self.x_speed as i16, obj.y_speed());
        obj.set_state_count(self.pose as u16);
        obj.set_counter(self.counter as i16);
        Some(obj)
    }

    /// Hands a pending contact hit to the level loop.
    fn take_player_kill(&mut self) -> Option<DeathKind> {
        self.pending_kill.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jill_core::BackgroundEntity;

    /// A background cell: solid or open.
    struct Cell(bool);
    impl BackgroundEntity for Cell {
        fn draw(&self, _: i32, _: i32) -> Option<RenderCommand> {
            None
        }
        fn update(&mut self, _: i32, _: i32, _: &mut MessageDispatcher) {}
        fn on_player_touch(&mut self, _: &mut dyn ObjectEntity, _: &mut MessageDispatcher) {}
        fn is_passthrough(&self) -> bool {
            !self.0
        }
        fn is_climbable(&self) -> bool {
            false
        }
        fn is_stair(&self) -> bool {
            false
        }
    }

    /// Board 1 around worm 38: floor on row 41 for columns 41..=44
    /// (x 656..719), open elsewhere.
    fn ledge() -> BackgroundGrid {
        let rows = (0..64)
            .map(|y| {
                (0..128)
                    .map(|x| Box::new(Cell(y == 41 && (41..=44).contains(&x))) as Box<dyn BackgroundEntity>)
                    .collect()
            })
            .collect();
        BackgroundGrid::new(rows)
    }

    /// Reproduces DOS probe worm1 (worm 38): one 2 px inch every four ticks
    /// with the pose toggling, then at x 704 the floor ends and that inch
    /// turns the worm instead of moving it.
    #[test]
    fn inchworm_inches_and_turns_at_the_floor_edge_like_dos() {
        let grid = ledge();
        let mut origin = JnObject::spawned(9, 700, 648, 16, 8);
        origin.set_speed(2, 0);
        let mut worm = InchwormEntity::new(&origin, &AssetCache::synthetic());
        let mut inches = Vec::new();
        for _ in 0..16 {
            worm.step(&grid);
            if worm.counter == 0 {
                inches.push((worm.x, worm.x_speed, worm.pose, worm.tile()));
            }
        }
        assert_eq!(inches, [(702, 2, 1, 1), (704, 2, 0, 0), (704, -2, 1, 4), (702, -2, 0, 3)]);
    }

    /// Touching costs health; knives are ignored.
    #[test]
    fn inchworm_hurts_on_touch_and_ignores_knives() {
        let origin = JnObject::spawned(9, 1040, 648, 16, 8);
        let mut worm = InchwormEntity::new(&origin, &AssetCache::synthetic());
        worm.on_kill(1, DeathKind::Enemy);
        assert!(!worm.is_dead());
        worm.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
        assert_eq!(worm.take_player_kill(), Some(DeathKind::Enemy));
        assert_eq!(worm.take_player_kill(), None);
    }
}
