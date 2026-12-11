//! Big ant enemy entity (JN object type 4, DOS name `BIGANT`, Episode 2).
//!
//! Behaviour measured on the DOS game by reading its live object table each
//! frame (`work/obj_probe_dos.py`, Episode 2 board 13, probe bigant1):
//!
//! - a 24 x 16 floor walker moving `x_speed` (+-2) every tick while its JN
//!   `counter` steps 0..=4;
//! - when a wall is ahead or the floor ends under its next step it reverses
//!   `x_speed` (the counter still steps) and sets `state` 5; while `state` is
//!   above 0 it stands still with the counter frozen and `state` counts down
//!   one a tick, so it pauses six ticks in all, then walks back (seen at
//!   x 1320 against a wall and x 1200 at a floor edge);
//! - drawn from SHA tileset 59: walking left tile `counter`, walking right
//!   tile `10 + counter`; turning it rotates through the front view, tile
//!   `4 + state` when turning left and `10 - state` when turning right;
//! - contact costs Jill health. Knives were not measured; the port lets them
//!   pass.

use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use super::enemy_shared::{blocked_ahead, floor_under_next};
use crate::asset_cache::AssetCache;

/// SHA tileset holding the big ant frames.
const TILESET: u8 = 59;
/// First right-facing walking frame.
const RIGHT_TILES: u16 = 10;
/// Walk cycle length.
const WALK_FRAMES: i32 = 5;
/// `state` set when the ant turns.
const TURN_TICKS: i32 = 5;
/// Speed when the record carries none.
const DEFAULT_SPEED: i32 = 2;

/// A large ant pacing a floor.
pub struct BigAntEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Authored width.
    w: i32,
    /// Authored height.
    h: i32,
    /// Pixels per tick; its sign is the heading.
    x_speed: i32,
    /// Turn pause left (DOS `state`).
    turning: i32,
    /// Walk frame, 0..=4 (DOS `counter`).
    counter: i32,
    /// Set when the ant touches Jill; taken by the level loop.
    pending_kill: Option<DeathKind>,
    /// Source record, re-emitted with live state.
    origin: JnObject,
}

impl BigAntEntity {
    /// Builds a big ant from its JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let speed = i32::from(item.x_speed());
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w: i32::from(item.width()).max(1),
            h: i32::from(item.height()).max(1),
            x_speed: if speed == 0 { DEFAULT_SPEED } else { speed },
            turning: i32::from(item.state()).clamp(0, TURN_TICKS),
            counter: i32::from(item.counter()).rem_euclid(WALK_FRAMES),
            pending_kill: None,
            origin: item.clone(),
        }
    }

    /// Advances one game tick against `backgrounds`.
    fn step(&mut self, backgrounds: &BackgroundGrid) {
        if self.turning > 0 {
            self.turning -= 1;
            return;
        }
        self.counter = (self.counter + 1) % WALK_FRAMES;
        let (x, y, w, h, xd) = (self.x, self.y, self.w, self.h, self.x_speed);
        if blocked_ahead(backgrounds, x, y, w, h, xd) || !floor_under_next(backgrounds, x, y, w, h, xd)
        {
            self.x_speed = -xd;
            self.turning = TURN_TICKS;
        } else {
            self.x += xd;
        }
    }

    /// The frame for the heading, walk counter and turn.
    fn tile(&self) -> u16 {
        let left = self.x_speed < 0;
        if self.turning > 0 {
            let t = self.turning as u16;
            return if left { 4 + t } else { 10 - t };
        }
        let base = if left { 0 } else { RIGHT_TILES };
        base + self.counter as u16
    }
}

impl ObjectEntity for BigAntEntity {
    /// Walks or turns one tick.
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

    /// Touching the ant costs Jill health.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {
        self.pending_kill = Some(DeathKind::Enemy);
    }

    /// Knives are not measured yet (see the module docs).
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// The authored box at the live position.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Kept out of the projectile pass; player contact is unaffected.
    fn is_decorative(&self) -> bool {
        true
    }

    /// Writes back position, heading, turn and counter.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(self.x_speed as i16, obj.y_speed());
        obj.set_state(self.turning as i16);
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
        fn blocks_vertical(&self, _: i32) -> bool {
            self.0
        }
    }

    /// Board 13 around ant 78: floor row 53 for columns 75..=84, a wall in
    /// column 84 on row 52.
    fn corridor() -> BackgroundGrid {
        let rows = (0..64)
            .map(|y| {
                (0..128)
                    .map(|x| {
                        let solid = (y == 53 && (75..=84).contains(&x)) || (y == 52 && x == 84);
                        Box::new(Cell(solid)) as Box<dyn BackgroundEntity>
                    })
                    .collect()
            })
            .collect();
        BackgroundGrid::new(rows)
    }

    /// Reproduces DOS probe bigant1 ticks 59..=66: at x 1320 the wall turns
    /// it (counter 0 -> 1, state 5), it stands for state 4..0 with the
    /// counter frozen, then walks left with the counter running on.
    #[test]
    fn big_ant_turns_at_a_wall_like_dos() {
        let grid = corridor();
        let mut origin = JnObject::spawned(4, 1320, 832, 24, 16);
        origin.set_speed(2, 0);
        let mut ant = BigAntEntity::new(&origin, &AssetCache::synthetic());
        let mut path = Vec::new();
        for _ in 0..8 {
            ant.step(&grid);
            path.push((ant.x, ant.x_speed, ant.turning, ant.counter, ant.tile()));
        }
        assert_eq!(
            path,
            [
                (1320, -2, 5, 1, 9),
                (1320, -2, 4, 1, 8),
                (1320, -2, 3, 1, 7),
                (1320, -2, 2, 1, 6),
                (1320, -2, 1, 1, 5),
                (1320, -2, 0, 1, 1),
                (1318, -2, 0, 2, 2),
                (1316, -2, 0, 3, 3),
            ]
        );
    }

    /// The floor edge at column 74 turns it at x 1200; walking right uses
    /// tiles 10..=14; contact hurts.
    #[test]
    fn big_ant_turns_at_a_floor_edge_and_hurts() {
        let grid = corridor();
        let mut origin = JnObject::spawned(4, 1202, 832, 24, 16);
        origin.set_speed(-2, 0);
        let mut ant = BigAntEntity::new(&origin, &AssetCache::synthetic());
        ant.step(&grid);
        assert_eq!((ant.x, ant.x_speed, ant.turning), (1200, -2, 0));
        ant.step(&grid);
        assert_eq!((ant.x, ant.x_speed, ant.turning, ant.tile()), (1200, 2, 5, 5));
        for _ in 0..6 {
            ant.step(&grid);
        }
        assert_eq!((ant.x, ant.tile()), (1202, 10 + ant.counter as u16));
        ant.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
        assert_eq!(ant.take_player_kill(), Some(DeathKind::Enemy));
    }
}
