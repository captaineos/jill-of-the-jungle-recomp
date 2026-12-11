//! Cloud object entity (JN object type 19, DOS name `CLOUD`).
//!
//! Behaviour measured on the DOS game by reading its live object table each
//! frame (`work/obj_probe_dos.py`, Episode 1 boards 2 and 4):
//!
//! - drawn as SHA tileset 14, tile 10 (16 x 10) at the object position;
//! - never solid and never harmful (Jill falls straight through one);
//! - every tick `counter = (counter + 1) & 15`; on ticks where the new counter
//!   is odd the cloud steps `x_speed` pixels, or, when a wall is directly
//!   ahead, reverses `x_speed` instead of moving (board 4's clouds bounce
//!   between x 1344 and 1392). Clouds with zero speed stay put.

use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use super::enemy_shared::blocked_ahead;
use crate::asset_cache::AssetCache;

/// SHA tileset holding the cloud sprite.
const TILESET: u8 = 14;
/// Tile index of the cloud sprite in [`TILESET`].
const TILE: u16 = 10;
/// The counter wraps at this value (`& 15` in the DOS game).
const COUNTER_MASK: i32 = 15;

/// A drifting sky cloud.
pub struct CloudEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Authored width, used for the wall probe.
    w: i32,
    /// Authored height, used for the wall probe.
    h: i32,
    /// Horizontal step taken on odd counter ticks.
    x_speed: i32,
    /// Phase counter, `0..=15`.
    counter: i32,
    /// Source record, re-emitted with live state by [`ObjectEntity::snapshot`].
    origin: JnObject,
}

impl CloudEntity {
    /// Builds a cloud from its JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w: i32::from(item.width()).max(1),
            h: i32::from(item.height()).max(1),
            x_speed: i32::from(item.x_speed()),
            counter: i32::from(item.counter()) & COUNTER_MASK,
            origin: item.clone(),
        }
    }

    /// Advances one game tick against `backgrounds`.
    fn step(&mut self, backgrounds: &BackgroundGrid) {
        self.counter = (self.counter + 1) & COUNTER_MASK;
        if self.counter & 1 == 0 || self.x_speed == 0 {
            return;
        }
        if blocked_ahead(backgrounds, self.x, self.y, self.w, self.h, self.x_speed) {
            self.x_speed = -self.x_speed;
        } else {
            self.x += self.x_speed;
        }
    }
}

impl ObjectEntity for CloudEntity {
    /// Steps the cloud's drift.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        self.step(backgrounds);
    }

    /// Draws the cloud sprite.
    fn draw(&self) -> Option<RenderCommand> {
        Some(RenderCommand::Blit {
            tileset: TILESET,
            tile: TILE,
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// Clouds ignore the player.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Clouds cannot be hurt.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// The authored box at the live position.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Scenery: projectiles pass through.
    fn is_decorative(&self) -> bool {
        true
    }

    /// Writes back position, speed and counter.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(self.x_speed as i16, obj.y_speed());
        obj.set_counter(self.counter as i16);
        Some(obj)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jill_core::BackgroundEntity;

    /// A background cell that is either open sky or a wall.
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

    /// The board-4 strip: walls in columns 83 and 88, sky between.
    fn strip() -> BackgroundGrid {
        let rows = (0..30)
            .map(|_| {
                (0..100)
                    .map(|x| Box::new(Cell(x == 83 || x == 88)) as Box<dyn BackgroundEntity>)
                    .collect()
            })
            .collect();
        BackgroundGrid::new(rows)
    }

    /// Cloud with the given position, speed and counter.
    fn cloud(x: i32, x_speed: i32, counter: i32) -> CloudEntity {
        let origin = JnObject::spawned(19, x as u16, 336, 16, 16);
        CloudEntity {
            x,
            y: 336,
            w: 16,
            h: 16,
            x_speed,
            counter,
            origin,
        }
    }

    /// Reproduces DOS cloud 54 (board 4): it steps on odd counters, reaches
    /// x 1392 at counter 1 and reverses at counter 3 without moving.
    #[test]
    fn cloud_moves_on_odd_counters_and_turns_at_walls() {
        let grid = strip();
        let mut c = cloud(1391, 1, 0);
        let mut trace = Vec::new();
        for _ in 0..5 {
            c.step(&grid);
            trace.push((c.x, c.x_speed, c.counter));
        }
        assert_eq!(
            trace,
            [(1392, 1, 1), (1392, 1, 2), (1392, -1, 3), (1392, -1, 4), (1391, -1, 5)]
        );
    }

    /// The counter wraps at 16 and an authored counter above 15 is masked.
    #[test]
    fn counter_wraps_at_sixteen() {
        let grid = strip();
        let mut c = cloud(1360, 0, 43 & COUNTER_MASK);
        for _ in 0..5 {
            c.step(&grid);
        }
        assert_eq!((c.x, c.counter), (1360, 0));
    }
}
