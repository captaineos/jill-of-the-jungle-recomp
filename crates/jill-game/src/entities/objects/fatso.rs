//! Fatso enemy entity (JN object type 17, DOS name `FATSO`, Episode 3).
//!
//! Behaviour measured on the DOS game by reading its live object table each
//! frame (`work/obj_probe_dos.py`, Episode 3 board 7, probe fatso1):
//!
//! - a 20 x 28 floor walker whose JN `counter` steps 0..=15 every tick; on
//!   the ticks the counter becomes even it steps `x_speed` (authored +2), so
//!   it covers 2 px every two ticks;
//! - on such a step a wall ahead or a floor edge under the next step flips
//!   `x_speed` instead of moving (seen at x 428 and x 368 on board 7);
//! - now and then it turns round or changes pace between 2 and 4 on a step
//!   (seen once each in 300 ticks; the DOS random sequence is not
//!   reproduced, the port uses one chance in 40 for each);
//! - drawn from SHA tileset 44: tile `[0, 1, 2, 1][counter / 4]` heading
//!   left, plus 3 heading right;
//! - contact costs Jill health;
//! - one knife kills it (probe knfat1: the knife from Jill at x 372 met it
//!   at x 414; it became `KILLME` and was gone the next tick, a `SCORE`
//!   popup with state 12 rose from its spot and the score went 0 -> 12).
//!   The port adds the 12 points and shows its usual death burst rather
//!   than the popup.

use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload, MessageType,
    ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use jill_data::jn::JnObject;

use jill_core::layout::BLOCK_SIZE_I;

use super::enemy_shared::EnemyRng;
use crate::asset_cache::AssetCache;

/// SHA tileset holding the fatso frames.
const TILESET: u8 = 44;
/// First right-facing frame.
const RIGHT_TILES: u16 = 3;
/// Frame for each quarter of the counter.
const FRAMES: [u16; 4] = [0, 1, 2, 1];
/// Counter period.
const PERIOD: i32 = 16;
/// Walking pace.
const SLOW: i32 = 2;
/// Hurried pace.
const FAST: i32 = 4;
/// One step in this many turns it round, and (separately) changes pace.
const WHIM_ODDS: i32 = 40;
/// Points for a kill (DOS score 0 -> 12, probe knfat1).
const SCORE_VALUE: i32 = 12;

/// A heavy walker that paces a floor.
pub struct FatsoEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Authored width.
    w: i32,
    /// Authored height.
    h: i32,
    /// Pixels per step; its sign is the heading.
    x_speed: i32,
    /// Tick counter, 0..=15 (the DOS `counter`).
    counter: i32,
    /// Turns and pace changes.
    rng: EnemyRng,
    /// Set when it touches Jill; taken by the level loop.
    pending_kill: Option<DeathKind>,
    /// Killed by a knife.
    dead: bool,
    /// The kill's points have been sent.
    scored: bool,
    /// Source record, re-emitted with live state.
    origin: JnObject,
}

impl FatsoEntity {
    /// Builds a fatso from its JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let (x, y) = (i32::from(item.x()), i32::from(item.y()));
        let speed = i32::from(item.x_speed());
        Self {
            x,
            y,
            w: i32::from(item.width()).max(1),
            h: i32::from(item.height()).max(1),
            x_speed: if speed == 0 { SLOW } else { speed },
            counter: i32::from(item.counter()).rem_euclid(PERIOD),
            rng: EnemyRng::new(((x as u32) << 16) ^ y as u32 ^ 0x0FA7_0017),
            pending_kill: None,
            dead: false,
            scored: false,
            origin: item.clone(),
        }
    }

    /// `true` when the step to `x + x_speed` is open: the leading column of
    /// the new box has no solid cell beside the body and a floor beneath it
    /// (DOS turned at x 426 when walking right at pace 4, where the step
    /// would have left the leading edge over the gap).
    fn can_step(&self, backgrounds: &BackgroundGrid) -> bool {
        let next = self.x + self.x_speed;
        let lead = if self.x_speed > 0 { next + self.w - 1 } else { next };
        let col = lead.div_euclid(BLOCK_SIZE_I);
        if col < 0 || col as usize >= backgrounds.width {
            return false;
        }
        let rows = self.y.div_euclid(BLOCK_SIZE_I)..=(self.y + self.h - 1).div_euclid(BLOCK_SIZE_I);
        let wall = rows.into_iter().any(|r| {
            r >= 0
                && backgrounds
                    .get(col as usize, r as usize)
                    .is_some_and(|c| !c.is_passthrough())
        });
        let floor_row = (self.y + self.h).div_euclid(BLOCK_SIZE_I);
        let floor = floor_row >= 0
            && backgrounds
                .get(col as usize, floor_row as usize)
                .is_some_and(|c| c.blocks_vertical(1));
        !wall && floor
    }

    /// One tick without the random whims.
    fn walk(&mut self, backgrounds: &BackgroundGrid) {
        if self.can_step(backgrounds) {
            self.x += self.x_speed;
        } else {
            self.x_speed = -self.x_speed;
        }
    }

    /// Advances one game tick against `backgrounds`.
    fn step(&mut self, backgrounds: &BackgroundGrid, whims: bool) {
        self.counter = (self.counter + 1) % PERIOD;
        if self.counter % 2 != 0 {
            return;
        }
        if whims {
            if self.rng.range(0, WHIM_ODDS) == 0 {
                self.x_speed = -self.x_speed;
            }
            if self.rng.range(0, WHIM_ODDS) == 0 {
                let pace = if self.x_speed.abs() == SLOW { FAST } else { SLOW };
                self.x_speed = pace * self.x_speed.signum();
            }
        }
        self.walk(backgrounds);
    }

    /// The frame for the heading and counter.
    fn tile(&self) -> u16 {
        let base = if self.x_speed < 0 { 0 } else { RIGHT_TILES };
        base + FRAMES[(self.counter / 4) as usize]
    }
}

impl ObjectEntity for FatsoEntity {
    /// Walks one tick, or sends the kill's points once dead.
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
        self.step(backgrounds, true);
    }

    /// Draws the current frame; nothing once dead.
    fn draw(&self) -> Option<RenderCommand> {
        if self.dead {
            return None;
        }
        Some(RenderCommand::Blit {
            tileset: TILESET,
            tile: self.tile(),
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// Touching it costs Jill health while it lives.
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

    /// Writes back position, speed and counter; nothing once dead.
    fn snapshot(&self) -> Option<JnObject> {
        if self.dead {
            return None;
        }
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(self.x_speed as i16, obj.y_speed());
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

    /// Board 7 around fatso 55: floor on row 43 for columns 23..=27.
    fn ledge() -> BackgroundGrid {
        let rows = (0..64)
            .map(|y| {
                (0..128)
                    .map(|x| Box::new(Cell(y == 43 && (23..=27).contains(&x))) as Box<dyn BackgroundEntity>)
                    .collect()
            })
            .collect();
        BackgroundGrid::new(rows)
    }

    /// Reproduces DOS probe fatso1 (fatso 55): from (400, counter 0) it
    /// steps 2 px on every even counter, and at x 428 the floor edge turns
    /// it on counter 14 without moving.
    #[test]
    fn fatso_paces_and_turns_at_the_edge_like_dos() {
        let grid = ledge();
        let mut origin = JnObject::spawned(17, 400, 660, 20, 28);
        origin.set_speed(2, 0);
        let mut fatso = FatsoEntity::new(&origin, &AssetCache::synthetic());
        let mut seen = Vec::new();
        for _ in 0..16 {
            fatso.step(&grid, false);
            seen.push(fatso.x);
        }
        assert_eq!(seen, [400, 402, 402, 404, 404, 406, 406, 408, 408, 410, 410, 412, 412, 414, 414, 416]);
        for _ in 0..12 {
            fatso.step(&grid, false);
        }
        assert_eq!((fatso.x, fatso.x_speed, fatso.counter), (428, 2, 12));
        fatso.step(&grid, false);
        fatso.step(&grid, false);
        assert_eq!((fatso.x, fatso.x_speed, fatso.counter), (428, -2, 14));
    }

    /// Frames follow the counter quarters and the heading; whims never take
    /// it off its floor; contact hurts.
    #[test]
    fn fatso_frames_whims_and_contact() {
        let grid = ledge();
        let mut origin = JnObject::spawned(17, 400, 660, 20, 28);
        origin.set_speed(-2, 0);
        let mut fatso = FatsoEntity::new(&origin, &AssetCache::synthetic());
        let tiles: Vec<u16> = [0, 5, 10, 15]
            .iter()
            .map(|&c| {
                fatso.counter = c;
                fatso.tile()
            })
            .collect();
        assert_eq!(tiles, [0, 1, 2, 1]);
        fatso.x_speed = 4;
        fatso.counter = 9;
        assert_eq!(fatso.tile(), 5);
        for _ in 0..3000 {
            fatso.step(&grid, true);
            assert!((368..=428).contains(&fatso.x), "off the ledge at {}", fatso.x);
            assert!(matches!(fatso.x_speed.abs(), SLOW | FAST));
        }
        fatso.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
        assert_eq!(fatso.take_player_kill(), Some(DeathKind::Enemy));
    }

    /// Like DOS probe knfat1: one knife kills it, 12 points are sent once,
    /// then it is removed, drawn and saved no more, and no longer hurts.
    #[test]
    fn one_knife_kills_fatso_for_twelve_points() {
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
        let (grid, state) = (ledge(), RuntimeState::new());
        let mut fatso = FatsoEntity::new(&JnObject::spawned(17, 400, 660, 20, 28), &AssetCache::synthetic());
        assert!(!fatso.is_decorative() && !fatso.is_dead());
        fatso.on_kill(1, DeathKind::Enemy);
        assert!(fatso.is_dead() && !fatso.should_remove());
        for _ in 0..3 {
            fatso.update(&ActiveInput::default(), &state, &grid, &mut dispatcher);
        }
        assert_eq!(*points.lock().unwrap(), [SCORE_VALUE]);
        assert!(fatso.should_remove() && fatso.draw().is_none() && fatso.snapshot().is_none());
        fatso.on_touch(&state, &mut dispatcher);
        assert_eq!(fatso.take_player_kill(), None);
    }
}
