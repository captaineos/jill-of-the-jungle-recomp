//! Fish enemy entity (JN object type 60, DOS name `BADFISH`).
//!
//! Measured on the DOS game (`work/obj_probe_dos.py`, Episode 1 board 9 as
//! stage 11, fish 85 and 86):
//!
//! - swims 4 px per tick horizontally and bobs 2 px per tick vertically,
//!   within about 16 px below its authored height;
//! - turns round where the water ends (fish 85 reversed at x 1408);
//! - drawn from SHA tileset 51: tiles 15..=17 facing left, 18..=20 facing
//!   right, cycling as it swims;
//! - touching it costs Jill health (the DOS panel flashed red on contact).
//!
//! Not yet measured: what makes a fish pause (DOS fish sometimes held
//! `x_speed` 0 for a few ticks) and whether knives can kill one; this port
//! keeps fish swimming and lets knives pass through.

use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use super::enemy_shared::WaterMap;
use crate::asset_cache::AssetCache;

/// SHA tileset holding the water creatures.
const TILESET: u8 = 51;
/// First left-facing swim frame.
const TILE_LEFT: u16 = 15;
/// First right-facing swim frame.
const TILE_RIGHT: u16 = 18;
/// Swim frames per direction.
const FRAMES: i32 = 3;
/// Horizontal swim speed.
const SWIM_SPEED: i32 = 4;
/// Vertical bob speed.
const BOB_SPEED: i32 = 2;
/// Depth of the bob band below the authored y.
const BOB_DEPTH: i32 = 16;

/// A swimming fish.
pub struct BadFishEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Authored width.
    w: i32,
    /// Authored height.
    h: i32,
    /// Authored y: the top of the bob band.
    home_y: i32,
    /// Horizontal speed; its sign is the heading.
    x_speed: i32,
    /// Vertical bob speed.
    y_speed: i32,
    /// Tick counter driving the swim animation.
    counter: i32,
    /// Which map codes are water.
    water: WaterMap,
    /// Set when the fish touches Jill; taken by the level loop.
    pending_kill: Option<DeathKind>,
    /// Source record, re-emitted with live state.
    origin: JnObject,
}

impl BadFishEntity {
    /// Builds a fish from its JN record.
    pub fn new(item: &JnObject, cache: &AssetCache) -> Self {
        Self::with_water(item, WaterMap::from_cache(cache))
    }

    /// Builds a fish with an explicit water map.
    fn with_water(item: &JnObject, water: WaterMap) -> Self {
        let xd = i32::from(item.x_speed());
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w: i32::from(item.width()).max(1),
            h: i32::from(item.height()).max(1),
            home_y: i32::from(item.y()),
            x_speed: if xd > 0 { SWIM_SPEED } else { -SWIM_SPEED },
            y_speed: BOB_SPEED,
            counter: i32::from(item.counter()).max(0),
            water,
            pending_kill: None,
            origin: item.clone(),
        }
    }

    /// Advances one tick.
    fn step(&mut self, backgrounds: &BackgroundGrid) {
        self.counter = self.counter.wrapping_add(1) & 0x7fff;
        let next_x = self.x + self.x_speed;
        if self.water.box_in_water(backgrounds, next_x, self.y, self.w, self.h) {
            self.x = next_x;
        } else {
            self.x_speed = -self.x_speed;
        }
        let next_y = self.y + self.y_speed;
        let in_band = (self.home_y..=self.home_y + BOB_DEPTH).contains(&next_y);
        if in_band && self.water.box_in_water(backgrounds, self.x, next_y, self.w, self.h) {
            self.y = next_y;
        } else {
            self.y_speed = -self.y_speed;
        }
    }

    /// The frame for the heading and swim phase.
    fn tile(&self) -> u16 {
        let base = if self.x_speed < 0 { TILE_LEFT } else { TILE_RIGHT };
        base + (self.counter % FRAMES) as u16
    }
}

impl ObjectEntity for BadFishEntity {
    /// Swims.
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

    /// Touching the fish costs Jill health.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {
        self.pending_kill = Some(DeathKind::Enemy);
    }

    /// Knives do not hurt the fish (unverified in DOS, see the module docs).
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
pub(crate) mod tests {
    use super::*;
    use jill_core::BackgroundEntity;

    /// Water map code used by the test pool.
    pub(crate) const WATER: u16 = 7;

    /// A background cell with an optional map code; never solid.
    struct Cell(Option<u16>);
    impl BackgroundEntity for Cell {
        fn draw(&self, _: i32, _: i32) -> Option<RenderCommand> {
            None
        }
        fn update(&mut self, _: i32, _: i32, _: &mut MessageDispatcher) {}
        fn on_player_touch(&mut self, _: &mut dyn ObjectEntity, _: &mut MessageDispatcher) {}
        fn is_passthrough(&self) -> bool {
            true
        }
        fn is_climbable(&self) -> bool {
            false
        }
        fn is_stair(&self) -> bool {
            false
        }
        fn dma_map_code(&self) -> Option<u16> {
            self.0
        }
    }

    /// Water in columns 88..=99, rows 23..=30 (x 1408..1600, y 368..496);
    /// air elsewhere.
    pub(crate) fn pool() -> BackgroundGrid {
        let rows = (0..40)
            .map(|y| {
                (0..128)
                    .map(|x| {
                        let wet = (88..=99).contains(&x) && (23..=30).contains(&y);
                        Box::new(Cell(wet.then_some(WATER))) as Box<dyn BackgroundEntity>
                    })
                    .collect()
            })
            .collect();
        BackgroundGrid::new(rows)
    }

    /// The fish swims left at 4 px a tick, bobs within its band and turns
    /// where the water ends, as DOS fish 85 did at x 1408.
    #[test]
    fn fish_swims_bobs_and_turns_at_the_water_edge() {
        let grid = pool();
        let origin = JnObject::spawned(60, 1424, 400, 28, 16);
        let mut fish = BadFishEntity::with_water(&origin, WaterMap::from_codes([WATER]));
        let mut ys = Vec::new();
        for _ in 0..5 {
            fish.step(&grid);
            ys.push(fish.y);
        }
        assert_eq!(fish.x, 1408);
        assert!(fish.x_speed > 0, "fish must have turned at the water edge");
        assert!(fish.tile() >= TILE_RIGHT);
        assert!(ys.iter().all(|y| (400..=416).contains(y)));
    }

    /// Contact hurts once per touch.
    #[test]
    fn fish_hurts_on_touch() {
        let origin = JnObject::spawned(60, 1500, 400, 28, 16);
        let mut fish = BadFishEntity::with_water(&origin, WaterMap::from_codes([WATER]));
        fish.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
        assert_eq!(fish.take_player_kill(), Some(DeathKind::Enemy));
        assert_eq!(fish.take_player_kill(), None);
    }
}
