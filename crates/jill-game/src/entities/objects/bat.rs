//! Bat enemy entity (JN object type 43, DOS name `BAT`, Episode 2).
//!
//! Behaviour measured on the DOS game by reading its live object table each
//! frame (`work/obj_probe_dos.py`, Episode 2 board 17, probes bat1 and bat2):
//!
//! - authored bats hang from the ceiling (`state` 0, speeds 0). A hanging
//!   bat wakes at random (seen after 31, 78 and 13 ticks) and flies off
//!   with `y_speed` +2 and its old heading (`x_speed` -4 when it had none);
//! - flying (`state` 1) it moves by (`x_speed` +-4, `y_speed` +-2) each tick;
//!   a solid cell ahead flips `x_speed` instead of moving; a solid cell
//!   below flips both speeds; a solid cell above flips `x_speed` and makes it
//!   hang there (`state` 0) until it wakes again;
//! - after moving it also turns at random on either axis (about one tick in
//!   sixteen sideways, one in twelve vertically; the DOS random sequence is
//!   not reproduced);
//! - the JN `counter` runs 0..=7 in both states; flying frames are SHA
//!   tileset 35 tiles 1..=3 heading right and 4..=6 heading left, picked by
//!   `[0, 0, 1, 1, 2, 2, 1, 1][counter]`; hanging is tile 0 drawn 6 px right
//!   and 2 px down of the object;
//! - contact costs Jill health (repeated passes killed her in probe bat2);
//! - one knife kills a flying bat (probe knbat1: the knife thrown left from
//!   Jill at x 1136 met it at x 1068; it was gone that tick, two debris
//!   objects fell from its spot and the score went 0 -> 4). The port adds
//!   the 4 points and shows its usual death burst. A hanging bat was not
//!   shot; the port treats it the same.

use jill_core::layout::BLOCK_SIZE_I;
use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload, MessageType,
    ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use jill_data::jn::JnObject;

use super::enemy_shared::EnemyRng;
use crate::asset_cache::AssetCache;

/// SHA tileset holding the bat frames.
const TILESET: u8 = 35;
/// The hanging frame.
const HANG_TILE: u16 = 0;
/// First right-facing flying frame.
const RIGHT_TILES: u16 = 1;
/// First left-facing flying frame.
const LEFT_TILES: u16 = 4;
/// Flying frame offset for each counter value.
const FRAMES: [u16; 8] = [0, 0, 1, 1, 2, 2, 1, 1];
/// Counter period.
const PERIOD: i32 = 8;
/// Sideways flying speed.
const X_SPEED: i32 = 4;
/// Vertical flying speed.
const Y_SPEED: i32 = 2;
/// Where the hanging frame sits inside the object box.
const HANG_OFFSET: (i32, i32) = (6, 2);
/// One in this many hanging ticks wakes the bat.
const WAKE_ODDS: i32 = 40;
/// One in this many flying ticks turns it sideways.
const X_TURN_ODDS: i32 = 16;
/// One in this many flying ticks turns it vertically.
const Y_TURN_ODDS: i32 = 12;
/// Points for a knife kill (DOS probe knbat1).
const SCORE_VALUE: i32 = 4;

/// A cave bat.
pub struct BatEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Authored width.
    w: i32,
    /// Authored height.
    h: i32,
    /// Horizontal speed.
    x_speed: i32,
    /// Vertical speed.
    y_speed: i32,
    /// `true` while flying (DOS `state` 1).
    flying: bool,
    /// Animation counter, 0..=7.
    counter: i32,
    /// Wake-ups and turns.
    rng: EnemyRng,
    /// Set when the bat touches Jill; taken by the level loop.
    pending_kill: Option<DeathKind>,
    /// Killed by a knife.
    dead: bool,
    /// The kill's points have been sent.
    scored: bool,
    /// Source record, re-emitted with live state.
    origin: JnObject,
}

impl BatEntity {
    /// Builds a bat from its JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let (x, y) = (i32::from(item.x()), i32::from(item.y()));
        Self {
            x,
            y,
            w: i32::from(item.width()).max(1),
            h: i32::from(item.height()).max(1),
            x_speed: i32::from(item.x_speed()),
            y_speed: i32::from(item.y_speed()),
            flying: item.state() != 0,
            counter: i32::from(item.counter()).rem_euclid(PERIOD),
            rng: EnemyRng::new(((x as u32) << 16) ^ y as u32 ^ 0x0BA7_0043),
            pending_kill: None,
            dead: false,
            scored: false,
            origin: item.clone(),
        }
    }

    /// `true` when the bat's box at (`x`, `y`) overlaps no solid cell.
    fn clear_at(&self, backgrounds: &BackgroundGrid, x: i32, y: i32) -> bool {
        let (c0, c1) = (x.div_euclid(BLOCK_SIZE_I), (x + self.w - 1).div_euclid(BLOCK_SIZE_I));
        let (r0, r1) = (y.div_euclid(BLOCK_SIZE_I), (y + self.h - 1).div_euclid(BLOCK_SIZE_I));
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

    /// Lets go of the ceiling.
    fn wake(&mut self) {
        self.flying = true;
        if self.x_speed == 0 {
            self.x_speed = -X_SPEED;
        }
        self.y_speed = Y_SPEED;
    }

    /// One tick of flight against the walls, without random turns.
    /// Returns `false` when the bat has just hung up.
    fn fly(&mut self, backgrounds: &BackgroundGrid) -> bool {
        if self.clear_at(backgrounds, self.x + self.x_speed, self.y) {
            self.x += self.x_speed;
        } else {
            self.x_speed = -self.x_speed;
        }
        if self.clear_at(backgrounds, self.x, self.y + self.y_speed) {
            self.y += self.y_speed;
            return true;
        }
        self.x_speed = -self.x_speed;
        if self.y_speed < 0 {
            self.flying = false;
            return false;
        }
        self.y_speed = -self.y_speed;
        true
    }

    /// Advances one game tick against `backgrounds`.
    fn step(&mut self, backgrounds: &BackgroundGrid) {
        self.counter = (self.counter + 1) % PERIOD;
        if !self.flying {
            if self.rng.range(0, WAKE_ODDS) == 0 {
                self.wake();
            }
            return;
        }
        if self.fly(backgrounds) {
            if self.rng.range(0, X_TURN_ODDS) == 0 {
                self.x_speed = -self.x_speed;
            }
            if self.rng.range(0, Y_TURN_ODDS) == 0 {
                self.y_speed = -self.y_speed;
            }
        }
    }

    /// The frame and its draw position.
    fn frame(&self) -> (u16, i32, i32) {
        if !self.flying {
            return (HANG_TILE, self.x + HANG_OFFSET.0, self.y + HANG_OFFSET.1);
        }
        let base = if self.x_speed < 0 { LEFT_TILES } else { RIGHT_TILES };
        (base + FRAMES[self.counter as usize], self.x, self.y)
    }
}

impl ObjectEntity for BatEntity {
    /// Hangs or flies one tick, or sends the kill's points once dead.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        if self.dead {
            if !self.scored {
                self.scored = true;
                dispatcher.send(MessageType::InventoryPoint, MessagePayload::Count(SCORE_VALUE));
            }
            return;
        }
        self.step(backgrounds);
    }

    /// Draws the current frame; nothing once dead.
    fn draw(&self) -> Option<RenderCommand> {
        if self.dead {
            return None;
        }
        let (tile, x, y) = self.frame();
        Some(RenderCommand::Blit {
            tileset: TILESET,
            tile,
            x,
            y,
            opaque: false,
            clip: None,
        })
    }

    /// Touching the bat costs Jill health while it lives.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {
        if !self.dead {
            self.pending_kill = Some(DeathKind::Enemy);
        }
    }

    /// Killable: a thrown knife or blade hits (and kills) this object.
    fn is_weapon_target(&self) -> bool {
        true
    }

    /// One knife hit kills it.
    fn on_kill(&mut self, damage: i32, _death_kind: DeathKind) {
        if damage > 0 {
            self.dead = true;
        }
    }

    /// `true` once a knife has killed it.
    fn is_dead(&self) -> bool {
        self.dead
    }

    /// Removed once the kill's points are sent.
    fn should_remove(&self) -> bool {
        self.dead && self.scored
    }

    /// The authored box at the live position.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Writes back position, speeds, state and counter; nothing once dead.
    fn snapshot(&self) -> Option<JnObject> {
        if self.dead {
            return None;
        }
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(self.x_speed as i16, self.y_speed as i16);
        obj.set_state(i16::from(self.flying));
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

    /// Board 17's bat corridor: ceiling row 40, floor row 45, rock in
    /// column 65 from row 43 and in column 72 for rows 41..=42.
    fn corridor() -> BackgroundGrid {
        let rows = (0..64)
            .map(|y| {
                (0..128)
                    .map(|x| {
                        let solid = y <= 40
                            || y >= 45
                            || (x <= 65 && y >= 43)
                            || (x >= 72 && (41..=42).contains(&y));
                        Box::new(Cell(solid)) as Box<dyn BackgroundEntity>
                    })
                    .collect()
            })
            .collect();
        BackgroundGrid::new(rows)
    }

    /// Bat at `(x, y)` flying with the given speeds.
    fn flying_bat(x: u16, y: u16, xd: i16, yd: i16) -> BatEntity {
        let mut origin = JnObject::spawned(43, x, y, 26, 32);
        origin.set_speed(xd, yd);
        origin.set_state(1);
        BatEntity::new(&origin, &AssetCache::synthetic())
    }

    /// Reproduces DOS probe bat1 (bat 117) ticks 0..=8: the wall at
    /// x 1052 flips only `x_speed`; the floor flips both speeds.
    #[test]
    fn bat_bounces_off_wall_and_floor_like_dos() {
        let grid = corridor();
        let mut bat = flying_bat(1072, 672, -4, 2);
        let mut path = Vec::new();
        for _ in 0..9 {
            bat.fly(&grid);
            path.push((bat.x, bat.y, bat.x_speed, bat.y_speed));
        }
        assert_eq!(
            path,
            [
                (1068, 674, -4, 2),
                (1064, 676, -4, 2),
                (1060, 678, -4, 2),
                (1056, 680, -4, 2),
                (1056, 682, 4, 2),
                (1060, 684, 4, 2),
                (1064, 686, 4, 2),
                (1068, 688, 4, 2),
                (1072, 688, -4, -2),
            ]
        );
    }

    /// Reproduces probe bat1 ticks 69..=70: rising into the ceiling at
    /// y 656 it moves sideways, turns, and hangs there with tile 0.
    #[test]
    fn bat_hangs_when_it_meets_the_ceiling() {
        let grid = corridor();
        let mut bat = flying_bat(1120, 656, -4, -2);
        assert!(!bat.fly(&grid));
        assert_eq!((bat.x, bat.y, bat.x_speed, bat.flying), (1116, 656, 4, false));
        assert_eq!(bat.frame(), (0, 1122, 658));
        bat.wake();
        assert_eq!((bat.x_speed, bat.y_speed, bat.flying), (4, 2, true));
    }

    /// Flying frames follow the counter and heading; a hanging bat wakes
    /// eventually and never flies into rock; contact hurts.
    #[test]
    fn bat_animates_wakes_and_stays_out_of_rock() {
        let mut bat = flying_bat(1072, 672, -4, 2);
        let tiles: Vec<u16> = (0..8)
            .map(|c| {
                bat.counter = c;
                bat.frame().0
            })
            .collect();
        assert_eq!(tiles, [4, 4, 5, 5, 6, 6, 5, 5]);
        bat.x_speed = 4;
        bat.counter = 4;
        assert_eq!(bat.frame().0, 3);

        let grid = corridor();
        let origin = JnObject::spawned(43, 1104, 656, 26, 32);
        let mut bat = BatEntity::new(&origin, &AssetCache::synthetic());
        let mut woke = false;
        for _ in 0..3000 {
            bat.step(&grid);
            woke |= bat.flying;
            assert!(bat.clear_at(&grid, bat.x, bat.y), "in rock at {} {}", bat.x, bat.y);
        }
        assert!(woke);
        bat.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
        assert_eq!(bat.take_player_kill(), Some(DeathKind::Enemy));
    }

    /// Like DOS probe knbat1: one knife kills it, 4 points are sent once,
    /// then it is removed, drawn and saved no more, and no longer hurts.
    #[test]
    fn one_knife_kills_a_bat_for_four_points() {
        use jill_core::MessageHandler;
        use std::sync::{Arc, Mutex};
        /// Records point messages.
        struct Points(Arc<Mutex<Vec<i32>>>);
        impl MessageHandler for Points {
            fn handle(&mut self, _: MessageType, payload: &MessagePayload) {
                if let MessagePayload::Count(n) = *payload {
                    self.0.lock().unwrap().push(n);
                }
            }
        }
        let points = Arc::new(Mutex::new(Vec::new()));
        let mut dispatcher = MessageDispatcher::new();
        dispatcher.subscribe(MessageType::InventoryPoint, Box::new(Points(Arc::clone(&points))));
        let (grid, state) = (corridor(), RuntimeState::new());
        let mut bat = flying_bat(1068, 686, -4, -2);
        assert!(!bat.is_decorative() && !bat.is_dead());
        bat.on_kill(1, DeathKind::Enemy);
        assert!(bat.is_dead() && !bat.should_remove());
        for _ in 0..3 {
            bat.update(&ActiveInput::default(), &state, &grid, &mut dispatcher);
        }
        assert_eq!(*points.lock().unwrap(), [SCORE_VALUE]);
        assert!(bat.should_remove() && bat.draw().is_none() && bat.snapshot().is_none());
        bat.on_touch(&state, &mut dispatcher);
        assert_eq!(bat.take_player_kill(), None);
    }
}
