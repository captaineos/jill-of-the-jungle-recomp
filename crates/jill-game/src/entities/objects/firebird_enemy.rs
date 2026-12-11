//! Firebird enemy entity (JN object type 30).
//!
//! Mirrors `org.jill.game.entities.obj.FirebirdManager`: flying enemy that
//! moves purely horizontally; reverses when hitting a wall or after cycling
//! through its full animation sequence; kills player on contact.
//!
//! Tileset/tile from `object_conf.json`: `tileSet = 11`, `tile = 0`,
//! `baseTileNumber = 4`, `turnTileNumber = 1`.
//! Right-facing: tiles 0-3.  Left-facing: tiles 4-7.
//! SHA header[11] confirms: 12 tiles, 16×16 px each.

use jill_core::layout::ZAPHOLD_AFTER_TOUCH;
use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload, MessageType,
    ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use jill_data::jn::JnObject;

use crate::asset_cache::AssetCache;
use crate::entities::objects::enemy_shared::{slide_x, sprite_dims};

/// SHA tileset that owns the firebird enemy frames.
///
/// REVERSE-ENGINEERED: `FirebirdManager.tileSet = 11` in `object_conf.json`.
/// Tileset 11 carries 12 tiles total; firebird animates 4 frames per
/// direction (right 0-3, left 4-7). Future engine config file should expose
/// this.
const TILESET_INDEX: u8 = 11;
/// First tile for right-facing frames (tiles 0-3).
///
/// REVERSE-ENGINEERED: `FirebirdManager.tile = 0` in `object_conf.json`.
const TILE_BASE_RIGHT: u16 = 0;
/// First tile for left-facing frames (tiles 4-7, = `baseTileNumber` offset).
///
/// REVERSE-ENGINEERED: `FirebirdManager.baseTileNumber = 4` in
/// `object_conf.json`.
const TILE_BASE_LEFT: u16 = 4;
/// Number of animation frames cycled per direction.
///
/// REVERSE-ENGINEERED. Verified at construction by
/// [`AssetCache::assert_tile_subset`].
const NUMBER_TILE_SET: u16 = 4;
/// Score awarded when the firebird is killed.
///
/// REVERSE-ENGINEERED.
const SCORE_VALUE: i32 = 300;
/// Default horizontal speed when the JN record's `x_speed` is zero.
///
/// REVERSE-ENGINEERED.
const DEFAULT_X_SPEED: i32 = 4;

pub struct FirebirdEnemyEntity {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    x_speed: i32,
    counter: i32,
    dead: bool,
    score_dispatched: bool,
    zaphold: i32,
    pending_kill: Option<DeathKind>,
    /// The JN object record this entity was built from, re-emitted by
    /// [`ObjectEntity::snapshot`] with the live state written back.
    origin: JnObject,
}

impl FirebirdEnemyEntity {
    pub fn new(item: &JnObject, cache: &AssetCache) -> Self {
        cache.assert_tile_subset(
            TILESET_INDEX,
            TILE_BASE_LEFT + NUMBER_TILE_SET,
            "FirebirdEnemyEntity NUMBER_TILE_SET",
        );
        let (w, h) = sprite_dims(cache, TILESET_INDEX);
        let xd = i32::from(item.x_speed());
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w,
            h,
            x_speed: if xd != 0 { xd } else { DEFAULT_X_SPEED },
            counter: i32::from(item.counter()),
            dead: false,
            score_dispatched: false,
            zaphold: i32::from(item.zap_hold()),
            pending_kill: None,
            origin: item.clone(),
        }
    }
}

impl ObjectEntity for FirebirdEnemyEntity {
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        if self.dead {
            if !self.score_dispatched {
                self.score_dispatched = true;
                dispatcher.send(
                    MessageType::InventoryPoint,
                    MessagePayload::Count(SCORE_VALUE),
                );
            }
            return;
        }
        if self.zaphold > 0 {
            self.zaphold -= 1;
        }

        // Fly horizontally; when the full step is blocked, turn where it
        // stands (DOS probe `bd2-3-1296-656`: a speed-3 bird holds at 1391
        // and flies back rather than sliding flush to 1392 as the Java
        // `moveObjectRight` did). Stairs are not walls for the firebird.
        let mut next = self.x;
        let moved = slide_x(backgrounds, &mut next, self.y, self.w, self.h, self.x_speed);
        if moved == self.x_speed {
            self.x = next;
        } else {
            self.x_speed = -self.x_speed;
        }

        self.counter += 1;
        if self.counter >= NUMBER_TILE_SET as i32 {
            self.counter = 0;
        }
    }

    fn draw(&self) -> Option<RenderCommand> {
        if self.dead {
            return None;
        }
        let frame = (self.counter as u16).min(NUMBER_TILE_SET - 1);
        let base = if self.x_speed < 0 {
            TILE_BASE_LEFT
        } else {
            TILE_BASE_RIGHT
        };
        Some(RenderCommand::Blit {
            tileset: TILESET_INDEX,
            tile: base + frame,
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    fn on_touch(&mut self, _state: &RuntimeState, dispatcher: &mut MessageDispatcher) {
        if self.dead || self.zaphold > 0 {
            return;
        }
        self.zaphold = ZAPHOLD_AFTER_TOUCH as i32;
        self.pending_kill = Some(DeathKind::Enemy);
        // The Java reference `FirebirdManager.touchPlayer` extends
        // `AbstractFireHitPlayerObject.msgTouch`, which calls `killMe()`
        // on the firebird and then `BulletObjectFactory.explode(this,
        // nbColoredBullet, dispatcher)` so the firebird vanishes and
        // scatters a burst of colored particles from the impact point.
        // The Rust port mirrors both halves: `self.dead = true` removes
        // the firebird and a fixed 8-direction spread of
        // `ScatterParticleEntity` spawns gives the visual burst.
        self.dead = true;
        crate::entities::objects::scatter_particle::spawn_burst_at(
            self.x + self.w / 2,
            self.y + self.h / 2,
            dispatcher,
        );
    }

    /// Killable: a thrown knife or blade hits (and kills) this object.
    fn is_weapon_target(&self) -> bool {
        true
    }

    fn on_kill(&mut self, damage: i32, _death_kind: DeathKind) {
        if self.dead || damage < 1 {
            return;
        }
        self.dead = true;
    }

    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    fn is_dead(&self) -> bool {
        self.dead
    }

    /// Snapshots the live firebird enemy for a save game, or `None` once dead.
    ///
    /// Persists position, flight direction, the animation `counter`, and
    /// `zap_hold`.
    fn snapshot(&self) -> Option<JnObject> {
        if self.dead {
            return None;
        }
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        // `new()` collapses an authored x_speed of 0 to the flight default, so
        // a live speed equal to that default emits the authored value.
        let xs = if self.x_speed == DEFAULT_X_SPEED && obj.x_speed() == 0 {
            0
        } else {
            self.x_speed as i16
        };
        obj.set_speed(xs, obj.y_speed());
        obj.set_counter(self.counter as i16);
        obj.set_zap_hold(self.zaphold as u16);
        Some(obj)
    }

    fn take_player_kill(&mut self) -> Option<DeathKind> {
        self.pending_kill.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jill_core::{BackgroundEntity, MessageDispatcher};

    /// Test cell: solid when `true`, air otherwise.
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

    /// Unit under test: the firebird's turn at a wall.
    ///
    /// Invariant asserted: like DOS (probe `bd2-3-1296-656`: a speed-3
    /// firebird reaches x = 1391, holds there for the turn and flies back to
    /// 1388, never sliding to 1392 flush with the wall), a firebird whose
    /// full step is blocked turns where it stands. Column 5 (x = 80) is a
    /// wall; flying right at speed 3 from x = 53 the bird visits 56, 59,
    /// 62, turns at 62 (65 would overlap the wall; the old slide moved it
    /// on to 64) and comes back to 59.
    #[test]
    fn firebird_turns_where_its_full_step_is_blocked_like_dos() {
        let mut rows: Vec<Vec<Box<dyn BackgroundEntity>>> = Vec::new();
        for _ in 0..4 {
            let mut row: Vec<Box<dyn BackgroundEntity>> = Vec::new();
            for x in 0..8 {
                row.push(Box::new(Cell(x == 5)) as Box<dyn BackgroundEntity>);
            }
            rows.push(row);
        }
        let grid = BackgroundGrid::new(rows);
        let cache = AssetCache::synthetic();
        let mut item = JnObject::spawned(30, 53, 16, 16, 16);
        item.set_speed(3, 0);
        let mut bird = FirebirdEnemyEntity::new(&item, &cache);
        bird.w = 16;
        bird.h = 16;
        let mut xs = Vec::new();
        for _ in 0..7 {
            bird.update(
                &ActiveInput::default(),
                &RuntimeState::new(),
                &grid,
                &mut MessageDispatcher::new(),
            );
            xs.push(bird.x);
        }
        assert_eq!(xs, vec![56, 59, 62, 62, 59, 56, 53]);
    }
}
