//! Demon enemy entity (JN object type 7, DOS name `DEMON`, Episode 2).
//!
//! Behaviour measured on the DOS game by reading its live object table each
//! frame (`work/obj_probe_dos.py`, Episode 2 board 9 lava pits, probe
//! demon1):
//!
//! - a flying 32 x 32 demon that drifts by (`x_speed`, `y_speed`) each tick,
//!   both in -2..=2, picking new speeds at irregular moments (about one tick
//!   in twelve on average; the DOS random sequence is not reproduced);
//! - solid cells stop it on each axis separately; passthrough cells (lava,
//!   bridges, shade) do not, so a demon can rise out of its pit and roam;
//!   a demon whose pit is exactly its width only bobs up and down;
//! - the JN `counter` runs 0..=11; the frame is `[0, 1, 2, 3, 2, 1]` indexed
//!   by `counter / 2`, from SHA tileset 43 tiles 0..=3 heading right (or
//!   still) and 4..=7 heading left;
//! - contact costs Jill health (two steps while one flew through her).
//!   Knives were not measured; the port lets them pass.

use jill_core::layout::BLOCK_SIZE_I;
use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use super::enemy_shared::EnemyRng;
use crate::asset_cache::AssetCache;

/// SHA tileset holding the demon frames.
const TILESET: u8 = 43;
/// First left-facing frame.
const LEFT_TILES: u16 = 4;
/// Animation frame for each `counter / 2`.
const FRAMES: [u16; 6] = [0, 1, 2, 3, 2, 1];
/// Counter period.
const PERIOD: i32 = 12;
/// Largest speed on either axis.
const MAX_SPEED: i32 = 2;
/// One in this many ticks picks new speeds.
const CHANGE_ODDS: i32 = 12;

/// A wandering lava demon.
pub struct DemonEntity {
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
    /// Animation counter, 0..=11.
    counter: i32,
    /// Speed changes.
    rng: EnemyRng,
    /// Set when the demon touches Jill; taken by the level loop.
    pending_kill: Option<DeathKind>,
    /// Source record, re-emitted with live state.
    origin: JnObject,
}

impl DemonEntity {
    /// Builds a demon from its JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let (x, y) = (i32::from(item.x()), i32::from(item.y()));
        Self {
            x,
            y,
            w: i32::from(item.width()).max(1),
            h: i32::from(item.height()).max(1),
            x_speed: i32::from(item.x_speed()).clamp(-MAX_SPEED, MAX_SPEED),
            y_speed: i32::from(item.y_speed()).clamp(-MAX_SPEED, MAX_SPEED),
            counter: i32::from(item.counter()).rem_euclid(PERIOD),
            rng: EnemyRng::new(((x as u32) << 16) ^ y as u32 ^ 0x0D3E_0007),
            pending_kill: None,
            origin: item.clone(),
        }
    }

    /// `true` when a box at (`x`, `y`) overlaps no solid cell.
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

    /// New random speeds.
    fn pick_speeds(&mut self) {
        self.x_speed = self.rng.range(-MAX_SPEED, MAX_SPEED + 1);
        self.y_speed = self.rng.range(-MAX_SPEED, MAX_SPEED + 1);
    }

    /// Advances one game tick against `backgrounds`.
    fn step(&mut self, backgrounds: &BackgroundGrid) {
        self.counter = (self.counter + 1) % PERIOD;
        if self.rng.range(0, CHANGE_ODDS) == 0 {
            self.pick_speeds();
        }
        let mut blocked = false;
        if self.x_speed != 0 {
            if self.clear_at(backgrounds, self.x + self.x_speed, self.y) {
                self.x += self.x_speed;
            } else {
                blocked = true;
            }
        }
        if self.y_speed != 0 {
            if self.clear_at(backgrounds, self.x, self.y + self.y_speed) {
                self.y += self.y_speed;
            } else {
                blocked = true;
            }
        }
        if blocked && self.rng.range(0, 2) == 0 {
            self.pick_speeds();
        }
    }

    /// The frame for the current heading and counter.
    fn tile(&self) -> u16 {
        let base = if self.x_speed < 0 { LEFT_TILES } else { 0 };
        base + FRAMES[(self.counter / 2) as usize % FRAMES.len()]
    }
}

impl ObjectEntity for DemonEntity {
    /// Drifts one tick.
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

    /// Touching the demon costs Jill health.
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

    /// Writes back position, speeds and counter.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(self.x_speed as i16, self.y_speed as i16);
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

    /// Board 9's first pit: open columns 17..=20 (x 272..335) above row 18,
    /// rock everywhere else at and below row 15's walls.
    fn pit() -> BackgroundGrid {
        let rows = (0..64)
            .map(|y| {
                (0..128)
                    .map(|x| {
                        let open = y < 18 && (y < 15 || (17..=20).contains(&x));
                        Box::new(Cell(!open)) as Box<dyn BackgroundEntity>
                    })
                    .collect()
            })
            .collect();
        BackgroundGrid::new(rows)
    }

    /// The frame follows the DOS ping-pong over the 12-tick counter, and
    /// the heading picks the group.
    #[test]
    fn demon_animates_like_dos() {
        let mut origin = JnObject::spawned(7, 297, 256, 32, 32);
        origin.set_speed(-1, 0);
        let mut demon = DemonEntity::new(&origin, &AssetCache::synthetic());
        let tiles: Vec<u16> = (0..12)
            .map(|c| {
                demon.counter = c;
                demon.tile()
            })
            .collect();
        assert_eq!(tiles, [4, 4, 5, 5, 6, 6, 7, 7, 6, 6, 5, 5]);
        demon.x_speed = 2;
        demon.counter = 6;
        assert_eq!(demon.tile(), 3);
    }

    /// A pit demon wanders for 2000 ticks without entering rock and keeps
    /// its speeds in range; contact hurts.
    #[test]
    fn demon_wanders_but_never_into_rock() {
        let grid = pit();
        let origin = JnObject::spawned(7, 297, 256, 32, 32);
        let mut demon = DemonEntity::new(&origin, &AssetCache::synthetic());
        for _ in 0..2000 {
            demon.step(&grid);
            assert!(demon.clear_at(&grid, demon.x, demon.y), "in rock at {} {}", demon.x, demon.y);
            assert!((-2..=2).contains(&demon.x_speed) && (-2..=2).contains(&demon.y_speed));
        }
        demon.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
        assert_eq!(demon.take_player_kill(), Some(DeathKind::Enemy));
    }
}
