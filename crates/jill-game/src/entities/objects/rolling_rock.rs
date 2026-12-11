//! Rolling rock hazard entity (JN object type 35).
//!
//! Mirrors `org.jill.game.entities.obj.RollingRockManager` from the Java
//! reference and DOS playback: a rock rolls along the floor, reverses at
//! walls and keeps its horizontal velocity when rolling off a ledge.
//! An authored rock that starts suspended drops straight down first.
//!
//! Tile / tileset identity comes from `object_conf.json`: `tileSet = 14`,
//! `tile = 24`, `numberTileSet = 4`, `counterFall = 0`, `counterMoveMax = 3`,
//! `counterMoveValue = 1`, `xSpeedFall = 4`.
//!
use jill_core::layout::BLOCK_SIZE_I;
use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use super::enemy_shared::{slide_x, slide_y};
use super::player::has_floor_below;
use crate::asset_cache::AssetCache;

/// SHA tileset that owns the rolling-rock frames.
///
/// REVERSE-ENGINEERED: `RollingRockManager.tileSet = 14` in
/// `object_conf.json`. Tileset 14 is multi-purpose (45 tiles total, shared
/// with falling spikes, keys, etc.); rolling rock uses tiles 24-27. Not
/// derivable from SHA structure; future engine config file should expose
/// this.
const TILESET_INDEX: u8 = 14;

/// Base tile index for the four rolling-rock animation frames.
///
/// REVERSE-ENGINEERED: `RollingRockManager.tile = 24` in `object_conf.json`.
const TILE_BASE: u16 = 24;

/// Number of distinct frames in the animation.
///
/// REVERSE-ENGINEERED: `RollingRockManager.numberTileSet = 4` in
/// `object_conf.json`. Verified at construction by
/// [`AssetCache::assert_tile_subset`].
const NUMBER_TILE_SET: u16 = 4;

/// Per-tick horizontal motion in pixels.
///
/// REVERSE-ENGINEERED: `RollingRockManager.xSpeedFall = 4` in
/// `object_conf.json`.
const X_SPEED_FALL: i32 = 4;
const FALL_ACCELERATION: i32 = 2;
const MAX_FALL_SPEED: i32 = 12;

/// Rolling rock entity.
pub struct RollingRockEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Bounding box width in pixels.
    w: i32,
    /// Bounding box height in pixels.
    h: i32,
    /// Current horizontal velocity in pixels per tick.
    x_speed: i32,
    /// Vertical speed retained when saving during a fall.
    y_speed: i32,
    /// The frame advances with the roll and holds while airborne.
    counter: i32,
    /// Pending player-kill classification armed in [`Self::on_touch`] and
    /// drained by the level loop via [`ObjectEntity::take_player_kill`].
    pending_kill: Option<DeathKind>,
    /// The JN object record this entity was built from, re-emitted by
    /// [`ObjectEntity::snapshot`] with the live position and roll direction
    /// written back.
    origin: JnObject,
}

impl RollingRockEntity {
    /// Builds a rolling rock from a JN object record.
    pub fn new(item: &JnObject, cache: &AssetCache) -> Self {
        cache.assert_tile_subset(
            TILESET_INDEX,
            TILE_BASE + NUMBER_TILE_SET,
            "RollingRockEntity NUMBER_TILE_SET",
        );
        let w = i32::from(item.width()).max(BLOCK_SIZE_I);
        let h = i32::from(item.height()).max(BLOCK_SIZE_I);
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w,
            h,
            x_speed: i32::from(item.x_speed()),
            y_speed: i32::from(item.y_speed()).clamp(0, MAX_FALL_SPEED),
            counter: i32::from(item.counter()).rem_euclid(i32::from(NUMBER_TILE_SET)),
            pending_kill: None,
            origin: item.clone(),
        }
    }
}

impl ObjectEntity for RollingRockEntity {
    /// Advances the roll and falls whenever the entire footprint is unsupported.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        let grounded = has_floor_below(backgrounds, self.x, self.y, self.w, self.h);
        if grounded && self.x_speed == 0 {
            self.x_speed = X_SPEED_FALL;
            if self.y_speed > 0 {
                self.y_speed = 0;
                self.counter = i32::from(NUMBER_TILE_SET) - 1;
                return;
            }
        }

        let x_speed = self.x_speed;
        if x_speed != 0 && slide_x(backgrounds, &mut self.x, self.y, self.w, self.h, x_speed) == 0 {
            // DOS (`a2-boulder1`, board 10): a grounded rock reverses at a
            // wall, but one that is blocked while airborne loses its
            // horizontal speed and drops straight down.
            self.x_speed = if grounded { -x_speed } else { 0 };
        }
        if grounded {
            self.y_speed = 0;
            self.counter = (self.counter + x_speed.signum()).rem_euclid(i32::from(NUMBER_TILE_SET));
        } else {
            self.y_speed = (self.y_speed + FALL_ACCELERATION).min(MAX_FALL_SPEED);
            slide_y(
                backgrounds,
                self.x,
                &mut self.y,
                self.w,
                self.h,
                self.y_speed,
            );
        }
    }

    /// Emits a [`RenderCommand::Blit`] for the current animation frame.
    fn draw(&self) -> Option<RenderCommand> {
        let frame = self.counter.clamp(0, (NUMBER_TILE_SET as i32) - 1) as u16;
        Some(RenderCommand::Blit {
            tileset: TILESET_INDEX,
            tile: TILE_BASE + frame,
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// Arms a [`DeathKind::OtherBackground`] kill that the level loop drains
    /// via [`Self::take_player_kill`] and applies to the player.  No direct
    /// `DieRestartLevel` dispatch: the player's `Die` sub-state fires it once
    /// the die animation finishes.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {
        self.pending_kill = Some(DeathKind::OtherBackground);
    }

    /// Rolling rocks are indestructible; weapons leave them untouched.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the entity's bounding box for collision tests.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Returns the pending kill classification (and clears it) so the level
    /// loop can apply it to the player after the touch dispatch pass.
    fn take_player_kill(&mut self) -> Option<DeathKind> {
        self.pending_kill.take()
    }

    /// Snapshots the live rolling rock for a save game (always persisted).
    ///
    /// Preserves position, both velocity components and the rolling frame.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(self.x_speed as i16, self.y_speed as i16);
        obj.set_counter(self.counter as i16);
        Some(obj)
    }
}

#[cfg(test)]
mod tests {
    use super::{RollingRockEntity, TILE_BASE, TILESET_INDEX, X_SPEED_FALL};
    use crate::asset_cache::AssetCache;
    use jill_core::{
        ActiveInput, BackgroundEntity, BackgroundGrid, MessageDispatcher, ObjectEntity,
        RenderCommand, RuntimeState,
    };
    use jill_data::jn::JnFile;

    const OBJECT_RECORD_BYTES: usize = 31;

    struct SolidIf {
        solid: bool,
    }

    impl BackgroundEntity for SolidIf {
        fn draw(&self, _x: i32, _y: i32) -> Option<RenderCommand> {
            None
        }
        fn update(&mut self, _cx: i32, _cy: i32, _dispatcher: &mut MessageDispatcher) {}
        fn on_player_touch(
            &mut self,
            _player: &mut dyn ObjectEntity,
            _dispatcher: &mut MessageDispatcher,
        ) {
        }
        fn is_passthrough(&self) -> bool {
            !self.solid
        }
        fn is_climbable(&self) -> bool {
            false
        }
        fn is_stair(&self) -> bool {
            false
        }
    }

    /// Builds a grid where row `floor_row` is entirely solid and everything
    /// else is open air.  Use this to give the rock something to roll on.
    fn grid_with_floor_row(width: usize, height: usize, floor_row: usize) -> BackgroundGrid {
        let mut rows: Vec<Vec<Box<dyn BackgroundEntity>>> = Vec::with_capacity(height);
        for y in 0..height {
            let mut row: Vec<Box<dyn BackgroundEntity>> = Vec::with_capacity(width);
            for _ in 0..width {
                row.push(Box::new(SolidIf {
                    solid: y == floor_row,
                }));
            }
            rows.push(row);
        }
        BackgroundGrid::new(rows)
    }

    /// Replaces cell `(x, y)` with a wall (or removes the floor) for the
    /// reverse-direction test.
    fn set_solid(grid: &mut BackgroundGrid, x: usize, y: usize, solid: bool) {
        grid.cells[y][x] = Box::new(SolidIf { solid });
    }

    fn synthetic_rock_at(x: i32, y: i32) -> jill_data::jn::JnObject {
        let total = 128 * 64 * 2 + 2 + OBJECT_RECORD_BYTES + 70;
        let mut bytes = vec![0u8; total];
        let count_off = 128 * 64 * 2;
        bytes[count_off..count_off + 2].copy_from_slice(&1u16.to_le_bytes());
        let record_off = count_off + 2;
        bytes[record_off] = 35; // object_type = RollingRockManager
        bytes[record_off + 1..record_off + 3].copy_from_slice(&(x as u16).to_le_bytes());
        bytes[record_off + 3..record_off + 5].copy_from_slice(&(y as u16).to_le_bytes());
        let jn = JnFile::from_bytes(bytes).expect("synthetic JN should parse");
        jn.objects()[0].clone()
    }

    #[test]
    fn falling_rock_restores_momentum_and_lands_flush_on_the_floor() {
        let cache = AssetCache::synthetic();
        let mut rock = RollingRockEntity::new(&synthetic_rock_at(32, 16), &cache);
        let backgrounds = grid_with_floor_row(8, 8, 5);
        let input = ActiveInput::default();
        let state = RuntimeState::new();
        let mut dispatcher = MessageDispatcher::new();
        for _ in 0..3 {
            rock.update(&input, &state, &backgrounds, &mut dispatcher);
        }
        let saved = rock.snapshot().unwrap();
        assert!(saved.y() > 16 && saved.y_speed() > 0);
        let mut restored = RollingRockEntity::new(&saved, &cache);
        for _ in 0..12 {
            rock.update(&input, &state, &backgrounds, &mut dispatcher);
            restored.update(&input, &state, &backgrounds, &mut dispatcher);
            assert_eq!(rock.bounding_box(), restored.bounding_box());
        }
        assert_eq!(restored.bounding_box().y, 64);
        assert_eq!(restored.snapshot().unwrap().y_speed(), 0);
    }

    /// Unit under test: [`RollingRockEntity::update`] reverses direction when
    /// the next column is a wall.
    ///
    /// Preconditions: a rock at world `(32, 32)` sits on a solid floor row at
    /// `y = 48`; the column at `x = 48` (one cell to the right of the rock)
    /// is solid from `y = 32` upward, simulating a wall.
    ///
    /// Invariants asserted: after one tick the rock has not moved (blocked
    /// from advancing) but its `x_speed` has flipped sign, so the following
    /// tick rolls it left.
    #[test]
    fn rolling_rock_reverses_at_wall() {
        let cache = AssetCache::synthetic();
        let mut rock = RollingRockEntity::new(&synthetic_rock_at(32, 32), &cache);
        let mut backgrounds = grid_with_floor_row(8, 6, 3);
        // Place a wall one column to the right of the rock.
        set_solid(&mut backgrounds, 3, 2, true);
        let input = ActiveInput::default();
        let state = RuntimeState::new();
        let mut dispatcher = MessageDispatcher::new();

        rock.update(&input, &state, &backgrounds, &mut dispatcher);
        assert_eq!(rock.bounding_box().x, 32, "rock stays put on blocked tick");

        // Removing the wall lets the rock move left now that its direction
        // has flipped.
        set_solid(&mut backgrounds, 3, 2, false);
        rock.update(&input, &state, &backgrounds, &mut dispatcher);
        assert_eq!(
            rock.bounding_box().x,
            32 - X_SPEED_FALL,
            "after reverse, rock rolls left by X_SPEED_FALL"
        );
    }

    /// Unit under test: a rock boxed in by walls whose floor vanishes
    /// (Episode 2 board 10, switch #21; DOS probe `a2-boulder1`).
    ///
    /// Invariants asserted: it drops straight down (x fixed) with its fall
    /// speed capped at 12 px a tick, lands, and then rolls. The old port
    /// reversed off the wall while falling and drifted past the hole.
    #[test]
    fn boxed_rock_drops_straight_when_its_floor_goes() {
        let cache = AssetCache::synthetic();
        let mut rock = RollingRockEntity::new(&synthetic_rock_at(32, 16), &cache);
        rock.x_speed = -4;
        let mut backgrounds = grid_with_floor_row(8, 12, 10);
        set_solid(&mut backgrounds, 1, 1, true);
        set_solid(&mut backgrounds, 3, 1, true);
        let input = ActiveInput::default();
        let state = RuntimeState::new();
        let mut dispatcher = MessageDispatcher::new();
        let mut ys = Vec::new();
        let mut y = 16;
        for _ in 0..16 {
            if y == 144 {
                break;
            }
            rock.update(&input, &state, &backgrounds, &mut dispatcher);
            assert_eq!(rock.bounding_box().x, 32, "rock should fall straight: {ys:?}");
            ys.push(rock.bounding_box().y - y);
            y = rock.bounding_box().y;
        }
        assert_eq!(y, 144, "rock should land on the floor: {ys:?}");
        assert_eq!(ys.iter().max(), Some(&12), "fall speed caps at 12: {ys:?}");
    }

    /// Replays the Stage 5 boulder's two drops measured in DOSBox.
    #[test]
    fn rolling_rock_carries_momentum_off_the_stage_five_ledge() {
        let cache = AssetCache::synthetic();
        let mut rock = RollingRockEntity::new(&synthetic_rock_at(1088, 464), &cache);
        let mut backgrounds = grid_with_floor_row(80, 40, 33);
        for x in 68..71 {
            set_solid(&mut backgrounds, x, 31, true);
        }
        let input = ActiveInput::default();
        let state = RuntimeState::new();
        let mut dispatcher = MessageDispatcher::new();

        let expected = [
            (1088, 466),
            (1088, 470),
            (1088, 476),
            (1088, 480),
            (1088, 480),
        ]
        .into_iter()
        .chain((1092..=1136).step_by(4).map(|x| (x, 480)))
        .chain([
            (1140, 482),
            (1144, 486),
            (1148, 492),
            (1152, 500),
            (1156, 510),
            (1160, 512),
        ]);
        for (x, y) in expected {
            rock.update(&input, &state, &backgrounds, &mut dispatcher);
            assert_eq!((rock.bounding_box().x, rock.bounding_box().y), (x, y));
            rock = RollingRockEntity::new(&rock.snapshot().unwrap(), &cache);
        }
    }

    /// Unit under test: [`RollingRockEntity::draw`] selects a tile in the
    /// SHA-verified animation range.
    #[test]
    fn rolling_rock_draw_targets_verified_sha_range() {
        let cache = AssetCache::synthetic();
        let rock = RollingRockEntity::new(&synthetic_rock_at(0, 0), &cache);
        match rock.draw().expect("rock must draw") {
            RenderCommand::Blit { tileset, tile, .. } => {
                assert_eq!(tileset, TILESET_INDEX);
                assert!(
                    (TILE_BASE..TILE_BASE + 4).contains(&tile),
                    "rolling rock tile must fall in {TILE_BASE}..{}",
                    TILE_BASE + 4
                );
            }
            other => panic!("expected Blit, got {other:?}"),
        }
    }
}
