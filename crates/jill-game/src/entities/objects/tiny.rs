//! Overworld Jill entity (JN object type 23, DOS name `TINY`, Episode 3).
//!
//! Episode 3's `MAP.JN3` is a top-down overworld with no type 0 player; its
//! only player is this small walking Jill. Measured on the DOS game by
//! reading its live object table while holding the arrow keys
//! (`work/obj_probe_dos.py`, map restore at stage -1, probe tiny1):
//!
//! - a 4 x 10 box that moves 2 px a tick in the held direction, with
//!   `x_speed` / `y_speed` set to the last heading (+-1);
//! - a step into a solid cell is refused (it stopped at x 220 against the
//!   forest to its right and at y 246 against the forest below);
//! - its animation count (the JN `counter`) steps 0..=3 every tick while an
//!   arrow is held, moving or not, and holds when no arrow is pressed;
//! - drawn from SHA tileset 16 (4 x 8 frames): right 0..=2, down 3..=5,
//!   up 6..=8, left 9..=11, the middle frame of each group standing (the
//!   restored map shows tile 4); the walking order inside a group was not
//!   pinned down, the port cycles 0, 1, 2, 1;
//! - map checkpoints (type 12) take it into their level on touch, through
//!   the usual player-touch pass.

use jill_core::layout::BLOCK_SIZE_I;
use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, InputCommand, MessageDispatcher, ObjectEntity, Rect,
    RenderCommand, RuntimeState,
};
use jill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// SHA tileset holding the overworld Jill frames.
const TILESET: u8 = 16;
/// Pixels moved per tick.
const SPEED: i32 = 2;
/// Animation count period.
const PERIOD: i32 = 4;
/// Frame inside a heading group for each animation count.
const WALK: [u16; 4] = [0, 1, 2, 1];
/// Box size when the record carries none.
const DEFAULT_SIZE: (i32, i32) = (4, 10);

/// The small Jill walking the Episode 3 overworld.
pub struct TinyEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Box width.
    w: i32,
    /// Box height.
    h: i32,
    /// Last heading, x part (-1, 0 or 1).
    x_dir: i32,
    /// Last heading, y part (-1, 0 or 1).
    y_dir: i32,
    /// Animation count, 0..=3.
    counter: i32,
    /// An arrow was held on the last tick.
    walking: bool,
    /// Source record, re-emitted with live state.
    origin: JnObject,
}

impl TinyEntity {
    /// Builds the overworld Jill from its JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let w = i32::from(item.width());
        let h = i32::from(item.height());
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w: if w > 0 { w } else { DEFAULT_SIZE.0 },
            h: if h > 0 { h } else { DEFAULT_SIZE.1 },
            x_dir: i32::from(item.x_speed()).signum(),
            y_dir: i32::from(item.y_speed()).signum(),
            counter: i32::from(item.counter()).rem_euclid(PERIOD),
            walking: false,
            origin: item.clone(),
        }
    }

    /// `true` when the box at `(x, y)` overlaps no solid cell.
    fn open_at(&self, backgrounds: &BackgroundGrid, x: i32, y: i32) -> bool {
        let (c0, c1) = (x.div_euclid(BLOCK_SIZE_I), (x + self.w - 1).div_euclid(BLOCK_SIZE_I));
        let (r0, r1) = (y.div_euclid(BLOCK_SIZE_I), (y + self.h - 1).div_euclid(BLOCK_SIZE_I));
        if c0 < 0 || r0 < 0 || c1 as usize >= backgrounds.width || r1 as usize >= backgrounds.height {
            return false;
        }
        (r0..=r1).all(|r| {
            (c0..=c1).all(|c| {
                backgrounds
                    .get(c as usize, r as usize)
                    .is_none_or(|cell| cell.is_passthrough())
            })
        })
    }

    /// Moves one tick for the held arrows `(dx, dy)`.
    fn step(&mut self, backgrounds: &BackgroundGrid, dx: i32, dy: i32) {
        self.walking = dx != 0 || dy != 0;
        if !self.walking {
            return;
        }
        self.counter = (self.counter + 1) % PERIOD;
        (self.x_dir, self.y_dir) = (dx, dy);
        if dx != 0 && self.open_at(backgrounds, self.x + dx * SPEED, self.y) {
            self.x += dx * SPEED;
        }
        if dy != 0 && self.open_at(backgrounds, self.x, self.y + dy * SPEED) {
            self.y += dy * SPEED;
        }
    }

    /// The frame for the heading and animation.
    fn tile(&self) -> u16 {
        let group = match (self.x_dir, self.y_dir) {
            (1, _) => 0,
            (-1, _) => 9,
            (_, -1) => 6,
            _ => 3,
        };
        let frame = if self.walking { WALK[self.counter as usize] } else { 1 };
        group + frame
    }
}

impl ObjectEntity for TinyEntity {
    /// Walks with the arrow keys.
    fn update(
        &mut self,
        input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        let held = |command: InputCommand| i32::from(input.contains(&command));
        let dx = held(InputCommand::MoveRight) - held(InputCommand::MoveLeft);
        let dy = held(InputCommand::Duck) - held(InputCommand::Up);
        self.step(backgrounds, dx, dy);
    }

    /// Draws the current frame at the record position.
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

    /// The player is not touched by itself.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Nothing on the overworld can hurt it.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// The live box.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Always updated so the camera can follow it.
    fn always_active(&self) -> bool {
        true
    }

    /// Writes back position, heading and animation count.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(self.x_dir as i16, self.y_dir as i16);
        obj.set_counter(self.counter as i16);
        Some(obj)
    }

    /// This is the overworld player.
    fn is_player(&self) -> bool {
        true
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
        fn blocks_vertical(&self, _: i32) -> bool {
            self.0
        }
    }

    /// The forest around the MAP.JN3 start: solid column 14 and row 16.
    fn clearing() -> BackgroundGrid {
        let rows = (0..64)
            .map(|y| {
                (0..128)
                    .map(|x| Box::new(Cell(x == 14 || y == 16)) as Box<dyn BackgroundEntity>)
                    .collect()
            })
            .collect();
        BackgroundGrid::new(rows)
    }

    /// Reproduces DOS probe tiny1: from (208, 240) right stops at x 220,
    /// down then stops at y 246, left walks on; the count runs only while an
    /// arrow is held.
    #[test]
    fn tiny_walks_and_stops_at_the_forest_like_dos() {
        let grid = clearing();
        let mut tiny = TinyEntity::new(&JnObject::spawned(23, 208, 240, 4, 10), &AssetCache::synthetic());
        assert!(tiny.is_player());
        assert_eq!(tiny.tile(), 4);
        for _ in 0..10 {
            tiny.step(&grid, 1, 0);
        }
        assert_eq!((tiny.x, tiny.y, tiny.x_dir), (220, 240, 1));
        assert!((0..=2).contains(&tiny.tile()));
        for _ in 0..10 {
            tiny.step(&grid, 0, 1);
        }
        assert_eq!((tiny.x, tiny.y, tiny.y_dir), (220, 246, 1));
        let held = tiny.counter;
        tiny.step(&grid, 0, 0);
        assert_eq!((tiny.counter, tiny.tile()), (held, 4));
        for _ in 0..3 {
            tiny.step(&grid, -1, 0);
        }
        assert_eq!(tiny.x, 214);
        assert!((9..=11).contains(&tiny.tile()));
        tiny.step(&grid, 0, -1);
        assert!((6..=8).contains(&tiny.tile()));
        let snap = tiny.snapshot().expect("snapshot");
        assert_eq!((snap.x(), snap.y(), snap.y_speed()), (214, 244, -1));
    }
}
