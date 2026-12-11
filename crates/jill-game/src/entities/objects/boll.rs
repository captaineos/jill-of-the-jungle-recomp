//! Boll enemy entity (JN object type 41, DOS name `BOLL`, Episode 2).
//!
//! Behaviour measured on the DOS game by reading its live object table each
//! frame (`work/obj_probe_dos.py`, Episode 2 board 11, probes boll1 and
//! boll2):
//!
//! - authored bolls are 14 x 14; once the level is running
//!   each one is 12 x 12, 14 px higher than authored, with counter 4 (the
//!   tile it draws), so the port applies that change when it first builds one;
//! - every tick `y_speed` grows by one and then the ball moves by it; when
//!   that move would put it into a solid cell it stays put and `y_speed`
//!   flips sign, so it bounces forever to the height it fell from (seen:
//!   y 34 -> 100 -> 34 with `y_speed` 11 then -12, period 24 ticks);
//! - `y_speed` never exceeds 12, and a move that would overshoot the floor
//!   lands the ball on it keeping its speed; it flips only once it cannot
//!   move (Episode 3 probe ep3ball1, a playtester's level 2 save: 980 -> 992 ->
//!   996 at 12, then -12 in place, peak 930; the port used to flip at 992
//!   with -13 and peak 16 px higher, into Jill on the chain);
//! - it never moves sideways;
//! - drawn as SHA tileset 31 tile 4 (the 12 x 12 green ball);
//! - contact costs Jill health: one health step per bounce through her;
//! - knives pass through it (probe knboll1: a knife at y 82 overlapped the
//!   ball at x 1152, y 89 for a whole tick; the ball bounced on, no ball was
//!   removed and the knife flew on to the wall).

use jill_core::layout::BLOCK_SIZE_I;
use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// SHA tileset holding the ball sizes.
const TILESET: u8 = 31;
/// The 12 x 12 green ball (also the DOS live counter).
const TILE: u16 = 4;
/// Live ball size.
const SIZE: i32 = 12;
/// Fastest fall: `y_speed` stops growing at 12 (DOS `ep3ball1`).
const MAX_FALL: i32 = 12;

/// A bouncing ball.
pub struct BollEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Vertical speed.
    y_speed: i32,
    /// Set when the ball touches Jill; taken by the level loop.
    pending_kill: Option<DeathKind>,
    /// Source record, re-emitted with live state.
    origin: JnObject,
}

impl BollEntity {
    /// Builds a boll from its JN record. An authored record (not yet 12 px)
    /// first given its live shape, as DOS does on level start.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let mut origin = item.clone();
        let mut y = i32::from(item.y());
        if i32::from(item.width()) != SIZE {
            y -= i32::from(item.height());
            origin.set_dimensions(SIZE as u16, SIZE as u16);
            origin.set_counter(TILE as i16);
        }
        Self {
            x: i32::from(item.x()),
            y,
            y_speed: i32::from(item.y_speed()),
            pending_kill: None,
            origin,
        }
    }

    /// `true` when a ball at (`x`, `y`) overlaps no solid cell.
    fn clear_at(backgrounds: &BackgroundGrid, x: i32, y: i32) -> bool {
        let (c0, c1) = (x.div_euclid(BLOCK_SIZE_I), (x + SIZE - 1).div_euclid(BLOCK_SIZE_I));
        let (r0, r1) = (y.div_euclid(BLOCK_SIZE_I), (y + SIZE - 1).div_euclid(BLOCK_SIZE_I));
        if c0 < 0 || r0 < 0 || c1 as usize >= backgrounds.width || r1 as usize >= backgrounds.height {
            return false;
        }
        (c0..=c1).all(|c| {
            (r0..=r1).all(|r| {
                backgrounds
                    .get(c as usize, r as usize)
                    .is_none_or(|cell| cell.is_passthrough())
            })
        })
    }

    /// Advances one game tick against `backgrounds`.
    fn step(&mut self, backgrounds: &BackgroundGrid) {
        self.y_speed = (self.y_speed + 1).min(MAX_FALL);
        if Self::clear_at(backgrounds, self.x, self.y + self.y_speed) {
            self.y += self.y_speed;
            return;
        }
        // Too far: close the gap to the surface, keeping the speed; bounce
        // only once already touching it (DOS `ep3ball1`: 992 -> 996 at 12,
        // then -12 without moving).
        let dir = self.y_speed.signum();
        let mut moved = false;
        while dir != 0 && Self::clear_at(backgrounds, self.x, self.y + dir) {
            self.y += dir;
            moved = true;
        }
        if !moved {
            self.y_speed = -self.y_speed;
        }
    }
}

impl ObjectEntity for BollEntity {
    /// Bounces one tick.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        self.step(backgrounds);
    }

    /// Draws the ball.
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

    /// Touching the ball costs Jill health.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {
        self.pending_kill = Some(DeathKind::Enemy);
    }

    /// Knives are not measured yet (see the module docs).
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// The live 12 x 12 box.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, SIZE, SIZE)
    }

    /// Kept out of the projectile pass; player contact is unaffected.
    fn is_decorative(&self) -> bool {
        true
    }

    /// Writes back position and speed.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(obj.x_speed(), self.y_speed as i16);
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

    /// Board 11's upper corridor: a solid floor row 7 (top y 112).
    fn corridor() -> BackgroundGrid {
        let rows = (0..64)
            .map(|y| {
                (0..128)
                    .map(|_| Box::new(Cell(y == 7)) as Box<dyn BackgroundEntity>)
                    .collect()
            })
            .collect();
        BackgroundGrid::new(rows)
    }

    /// Reproduces DOS probe `ep3ball1` (a playtester's Episode 3 level 2 save):
    /// the ball at y 950 falling at 8 over the floor at y 1008 lands at 996
    /// still at 12, turns to -12 in place and peaks at 930. The port flipped
    /// at 992 with -13 and peaked at 914.
    #[test]
    fn boll_lands_on_the_floor_and_caps_its_speed_like_dos() {
        let rows = (0..64)
            .map(|y| {
                (0..128)
                    .map(|_| Box::new(Cell(y == 63)) as Box<dyn BackgroundEntity>)
                    .collect()
            })
            .collect();
        let grid = BackgroundGrid::new(rows);
        let mut origin = JnObject::spawned(41, 544, 950, 12, 12);
        origin.set_speed(0, 8);
        let mut boll = BollEntity::new(&origin, &AssetCache::synthetic());
        boll.y = 950;
        boll.y_speed = 8;
        let mut track = Vec::new();
        for _ in 0..19 {
            boll.step(&grid);
            track.push((boll.y, boll.y_speed));
        }
        assert_eq!(
            track,
            [
                (959, 9), (969, 10), (980, 11), (992, 12), (996, 12), (996, -12),
                (985, -11), (975, -10), (966, -9), (958, -8), (951, -7), (945, -6),
                (940, -5), (936, -4), (933, -3), (931, -2), (930, -1), (930, 0),
                (931, 1),
            ]
        );
    }

    /// Reproduces DOS probe boll1 (boll 21, authored at y 48): it starts
    /// live at y 34, falls to y 100 with `y_speed` 11, flips to -12 without
    /// moving, and is back at y 34 24 ticks after the bounce.
    #[test]
    fn boll_bounces_like_dos() {
        let grid = corridor();
        let origin = JnObject::spawned(41, 1152, 48, 14, 14);
        let mut boll = BollEntity::new(&origin, &AssetCache::synthetic());
        assert_eq!((boll.y, boll.bounding_box().w), (34, 12));
        let mut ys = Vec::new();
        for _ in 0..12 {
            boll.step(&grid);
            ys.push(boll.y);
        }
        assert_eq!(ys, [35, 37, 40, 44, 49, 55, 62, 70, 79, 89, 100, 100]);
        assert_eq!(boll.y_speed, -12);
        for _ in 0..12 {
            boll.step(&grid);
        }
        assert_eq!((boll.y, boll.y_speed), (34, 0));
        let snap = boll.snapshot().expect("snapshot");
        assert_eq!((snap.width(), snap.counter()), (12, 4));
    }

    /// A restored (already live) boll keeps its position; contact hurts.
    #[test]
    fn restored_boll_keeps_its_place_and_hurts() {
        let mut origin = JnObject::spawned(41, 1152, 70, 12, 12);
        origin.set_counter(4);
        origin.set_speed(0, 8);
        let mut boll = BollEntity::new(&origin, &AssetCache::synthetic());
        assert_eq!((boll.y, boll.y_speed), (70, 8));
        boll.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
        assert_eq!(boll.take_player_kill(), Some(DeathKind::Enemy));
    }
}
