//! Bunny enemy entity (JN object type 8, DOS name `BUNNY`, Episode 2).
//!
//! Behaviour measured on the DOS game by reading its live object table each
//! frame (`work/obj_probe_dos.py`, Episode 2 hub board 0, probe bunny1):
//!
//! - in the air (`state` 1): each tick `y_speed` grows by one, then the bunny
//!   moves by (`x_speed`, `y_speed`); `x_speed` is +-4;
//! - landing snaps it onto the floor top, sets `state` 0, points `x_speed`
//!   (+-1) at Jill and restarts the JN `counter` at 0;
//! - it sits while the counter counts to 16, and on the next tick jumps:
//!   `x_speed` +-4 toward its facing, `y_speed` -10, `state` 1 (no move on
//!   the jump tick), so it keeps hopping toward Jill;
//! - drawn from SHA tileset 58 (8 x 8): facing right tile 0 sitting, 1
//!   rising, 2 falling; facing left tiles 3, 4, 5;
//! - contact costs Jill health (the DOS health bar drops as one hops through
//!   her). Knives were not measured; the port lets them pass.

use jill_core::layout::BLOCK_SIZE_I;
use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use super::enemy_shared::blocked_ahead;
use crate::asset_cache::AssetCache;

/// SHA tileset holding the six bunny frames.
const TILESET: u8 = 58;
/// First left-facing frame.
const LEFT_TILES: u16 = 3;
/// Counter value at which a sitting bunny jumps.
const JUMP_COUNT: i32 = 17;
/// Horizontal speed in the air.
const HOP_SPEED: i32 = 4;
/// Vertical speed of a jump.
const JUMP_SPEED: i32 = -10;

/// A bunny that hops toward Jill.
pub struct BunnyEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Authored width.
    w: i32,
    /// Authored height.
    h: i32,
    /// Horizontal speed (+-1 sitting, +-4 in the air).
    x_speed: i32,
    /// Vertical speed in the air.
    y_speed: i32,
    /// `true` while airborne (DOS `state` 1).
    airborne: bool,
    /// Ticks since landing (DOS `counter`).
    counter: i32,
    /// Jill's last known x.
    player_x: i32,
    /// Set when the bunny touches Jill; taken by the level loop.
    pending_kill: Option<DeathKind>,
    /// Source record, re-emitted with live state.
    origin: JnObject,
}

impl BunnyEntity {
    /// Builds a bunny from its JN record. Authored bunnies sit (state 0,
    /// counter 0) and face left until they first land.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let x = i32::from(item.x());
        Self {
            x,
            y: i32::from(item.y()),
            w: i32::from(item.width()).max(1),
            h: i32::from(item.height()).max(1),
            x_speed: match item.x_speed() {
                0 => -1,
                s => i32::from(s),
            },
            y_speed: i32::from(item.y_speed()),
            airborne: item.state() != 0,
            counter: i32::from(item.counter()),
            player_x: x,
            pending_kill: None,
            origin: item.clone(),
        }
    }

    /// `true` when any cell in pixel row `py` across the bunny's columns
    /// stops a fall.
    fn floor_at(&self, backgrounds: &BackgroundGrid, py: i32) -> bool {
        let row = py.div_euclid(BLOCK_SIZE_I);
        if row < 0 || row as usize >= backgrounds.height {
            return row >= 0;
        }
        let first = self.x.div_euclid(BLOCK_SIZE_I).max(0);
        let last = (self.x + self.w - 1).div_euclid(BLOCK_SIZE_I);
        (first..=last).any(|col| {
            backgrounds
                .get(col as usize, row as usize)
                .is_some_and(|c| c.blocks_vertical(1))
        })
    }

    /// `true` when any cell in pixel row `py` across the bunny's columns is
    /// solid (a ceiling).
    fn ceiling_at(&self, backgrounds: &BackgroundGrid, py: i32) -> bool {
        let row = py.div_euclid(BLOCK_SIZE_I);
        if row < 0 || row as usize >= backgrounds.height {
            return row < 0;
        }
        let first = self.x.div_euclid(BLOCK_SIZE_I).max(0);
        let last = (self.x + self.w - 1).div_euclid(BLOCK_SIZE_I);
        (first..=last).any(|col| {
            backgrounds
                .get(col as usize, row as usize)
                .is_some_and(|c| !c.is_passthrough())
        })
    }

    /// Facing toward Jill: +1 right, -1 left.
    fn toward_player(&self) -> i32 {
        if self.player_x >= self.x { 1 } else { -1 }
    }

    /// Advances one game tick against `backgrounds`.
    fn step(&mut self, backgrounds: &BackgroundGrid) {
        if !self.airborne {
            if !self.floor_at(backgrounds, self.y + self.h) {
                self.airborne = true;
                self.y_speed = 0;
                return;
            }
            self.counter += 1;
            if self.counter >= JUMP_COUNT {
                self.counter = JUMP_COUNT;
                self.airborne = true;
                self.x_speed = HOP_SPEED * self.x_speed.signum();
                self.y_speed = JUMP_SPEED;
            }
            return;
        }
        self.y_speed += 1;
        if !blocked_ahead(backgrounds, self.x, self.y, self.w, self.h, self.x_speed) {
            self.x += self.x_speed;
        }
        if self.y_speed > 0 {
            // Land on the first floor row the bottom edge crosses.
            let bottom = self.y + self.h;
            let first_row = bottom.div_euclid(BLOCK_SIZE_I);
            let last_row = (bottom + self.y_speed - 1).div_euclid(BLOCK_SIZE_I);
            for row in first_row..=last_row {
                let top = row * BLOCK_SIZE_I;
                if top >= bottom && self.floor_at(backgrounds, top) {
                    self.y = top - self.h;
                    self.airborne = false;
                    self.counter = 0;
                    self.x_speed = self.toward_player();
                    return;
                }
            }
            self.y += self.y_speed;
        } else {
            let new_y = self.y + self.y_speed;
            if self.ceiling_at(backgrounds, new_y) {
                self.y = (new_y.div_euclid(BLOCK_SIZE_I) + 1) * BLOCK_SIZE_I;
                self.y_speed = 0;
            } else {
                self.y = new_y;
            }
        }
    }

    /// The frame for the current facing and motion.
    fn tile(&self) -> u16 {
        let base = if self.x_speed < 0 { LEFT_TILES } else { 0 };
        let pose = match (self.airborne, self.y_speed < 0) {
            (false, _) => 0,
            (true, true) => 1,
            (true, false) => 2,
        };
        base + pose
    }
}

impl ObjectEntity for BunnyEntity {
    /// Sits or hops one tick.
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

    /// Touching the bunny costs Jill health.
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

    /// Remembers where Jill is, to hop toward her.
    fn observe_player(&mut self, player_bbox: Rect) {
        self.player_x = player_bbox.x;
    }

    /// Writes back position, speeds, state and counter.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(self.x_speed as i16, self.y_speed as i16);
        obj.set_state(i16::from(self.airborne));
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

    /// Hub board 0 near bunny 38: a solid floor row 52 (top y 832).
    fn floor() -> BackgroundGrid {
        let rows = (0..64)
            .map(|y| {
                (0..128)
                    .map(|_| Box::new(Cell(y == 52)) as Box<dyn BackgroundEntity>)
                    .collect()
            })
            .collect();
        BackgroundGrid::new(rows)
    }

    /// Reproduces DOS probe bunny1 (bunny 38): falling at (572, 817) with
    /// speeds (-4, 3) it moves to (568, 821), lands at (564, 824) facing
    /// Jill (left, x 416), sits 17 ticks and jumps with (-4, -10) without
    /// moving, then rises to (560, 815).
    #[test]
    fn bunny_lands_sits_and_hops_toward_jill_like_dos() {
        let grid = floor();
        let mut origin = JnObject::spawned(8, 572, 817, 8, 8);
        origin.set_speed(-4, 3);
        origin.set_state(1);
        origin.set_counter(17);
        let mut bunny = BunnyEntity::new(&origin, &AssetCache::synthetic());
        bunny.observe_player(Rect::new(416, 896, 16, 32));
        assert_eq!(bunny.tile(), 5);
        bunny.step(&grid);
        assert_eq!((bunny.x, bunny.y, bunny.y_speed), (568, 821, 4));
        bunny.step(&grid);
        assert_eq!((bunny.x, bunny.y, bunny.airborne, bunny.x_speed), (564, 824, false, -1));
        assert_eq!(bunny.tile(), 3);
        for _ in 0..16 {
            bunny.step(&grid);
        }
        assert!(!bunny.airborne);
        bunny.step(&grid);
        assert_eq!((bunny.x, bunny.y, bunny.x_speed, bunny.y_speed), (564, 824, -4, -10));
        bunny.step(&grid);
        assert_eq!((bunny.x, bunny.y, bunny.tile()), (560, 815, 4));
    }

    /// Jill on the other side turns it round on landing.
    #[test]
    fn bunny_faces_jill_when_it_lands() {
        let grid = floor();
        let mut origin = JnObject::spawned(8, 372, 820, 8, 8);
        origin.set_speed(-4, 5);
        origin.set_state(1);
        let mut bunny = BunnyEntity::new(&origin, &AssetCache::synthetic());
        bunny.observe_player(Rect::new(416, 800, 16, 32));
        bunny.step(&grid);
        assert_eq!((bunny.y, bunny.airborne, bunny.x_speed, bunny.tile()), (824, false, 1, 0));
        bunny.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
        assert_eq!(bunny.take_player_kill(), Some(DeathKind::Enemy));
    }
}
