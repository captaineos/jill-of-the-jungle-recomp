//! Jellyfish enemy entity (JN object type 59, DOS name `JELLYFISH`).
//!
//! Measured on the DOS game (`work/obj_probe_dos.py`, Episode 1 board 9 as
//! stage 11, jellyfish 98):
//!
//! - drifts with `x_speed` and `y_speed` that change by a pixel or two every
//!   tick (seen between -5 and +6), wandering about a 100 px area of water;
//! - its `counter` cycles 0..=9;
//! - drawn from SHA tileset 51, tiles 9..=14 (16 x 24).
//!
//! The DOS speed rule looked random, so this port uses a seeded random walk
//! with the same ranges, kept inside water. Contact damage and knife
//! behaviour were not observed (the probed jellyfish never reached Jill);
//! the port treats contact as harmful, like the fish, and lets knives pass.

use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use super::enemy_shared::{EnemyRng, WaterMap};
use crate::asset_cache::AssetCache;

/// SHA tileset holding the water creatures.
const TILESET: u8 = 51;
/// First jellyfish frame.
const FIRST_TILE: u16 = 9;
/// Jellyfish frames.
const FRAMES: i32 = 6;
/// Counter period (0..=9 in DOS).
const PERIOD: i32 = 10;
/// Lower speed limit seen in DOS.
const MIN_SPEED: i32 = -5;
/// Upper speed limit seen in DOS.
const MAX_SPEED: i32 = 6;

/// A drifting jellyfish.
pub struct JellyfishEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Authored width.
    w: i32,
    /// Authored height.
    h: i32,
    /// Horizontal drift.
    x_speed: i32,
    /// Vertical drift.
    y_speed: i32,
    /// Phase counter, `0..PERIOD`.
    counter: i32,
    /// Drift randomness, seeded from the spawn position.
    rng: EnemyRng,
    /// Which map codes are water.
    water: WaterMap,
    /// Set when the jellyfish touches Jill; taken by the level loop.
    pending_kill: Option<DeathKind>,
    /// Source record, re-emitted with live state.
    origin: JnObject,
}

impl JellyfishEntity {
    /// Builds a jellyfish from its JN record.
    pub fn new(item: &JnObject, cache: &AssetCache) -> Self {
        Self::with_water(item, WaterMap::from_cache(cache))
    }

    /// Builds a jellyfish with an explicit water map.
    fn with_water(item: &JnObject, water: WaterMap) -> Self {
        let (x, y) = (i32::from(item.x()), i32::from(item.y()));
        Self {
            x,
            y,
            w: i32::from(item.width()).max(1),
            h: i32::from(item.height()).max(1),
            x_speed: i32::from(item.x_speed()).clamp(MIN_SPEED, MAX_SPEED),
            y_speed: i32::from(item.y_speed()).clamp(MIN_SPEED, MAX_SPEED),
            counter: i32::from(item.counter()).rem_euclid(PERIOD),
            rng: EnemyRng::new(((x as u32) << 16) ^ y as u32),
            water,
            pending_kill: None,
            origin: item.clone(),
        }
    }

    /// Advances one tick.
    fn step(&mut self, backgrounds: &BackgroundGrid) {
        self.counter = (self.counter + 1) % PERIOD;
        self.x_speed = (self.x_speed + self.rng.range(-2, 3)).clamp(MIN_SPEED, MAX_SPEED);
        self.y_speed = (self.y_speed + self.rng.range(-2, 3)).clamp(MIN_SPEED, MAX_SPEED);
        let next_x = self.x + self.x_speed;
        if self.water.box_in_water(backgrounds, next_x, self.y, self.w, self.h) {
            self.x = next_x;
        } else {
            self.x_speed = (-self.x_speed).clamp(MIN_SPEED, MAX_SPEED);
        }
        let next_y = self.y + self.y_speed;
        if self.water.box_in_water(backgrounds, self.x, next_y, self.w, self.h) {
            self.y = next_y;
        } else {
            self.y_speed = (-self.y_speed).clamp(MIN_SPEED, MAX_SPEED);
        }
    }

    /// The frame for the current phase.
    fn tile(&self) -> u16 {
        FIRST_TILE + (self.counter % FRAMES) as u16
    }
}

impl ObjectEntity for JellyfishEntity {
    /// Drifts.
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

    /// Touching the jellyfish costs Jill health (assumed, see module docs).
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {
        self.pending_kill = Some(DeathKind::Enemy);
    }

    /// Knives do not hurt the jellyfish (unverified).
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
    use crate::entities::objects::badfish::tests::{WATER, pool};

    /// Over many ticks the jellyfish stays in the water, keeps its speeds in
    /// the DOS range and cycles its counter through 0..=9.
    #[test]
    fn jellyfish_drifts_within_the_water() {
        let grid = pool();
        let origin = JnObject::spawned(59, 1500, 420, 16, 24);
        let mut jelly = JellyfishEntity::with_water(&origin, WaterMap::from_codes([WATER]));
        let mut moved = false;
        for _ in 0..500 {
            jelly.step(&grid);
            moved |= jelly.x != 1500;
            assert!(jelly.water.box_in_water(&grid, jelly.x, jelly.y, 16, 24));
            assert!((MIN_SPEED..=MAX_SPEED).contains(&jelly.x_speed));
            assert!((0..PERIOD).contains(&jelly.counter));
            assert!((9..=14).contains(&jelly.tile()));
        }
        assert!(moved);
    }
}
