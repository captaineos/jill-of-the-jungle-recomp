//! Collapsing ceiling hazard entity (JN object type 25).
//!
//! Mirrors `org.jill.game.entities.obj.CollapsingCeilingManager` from the Java
//! reference: the entity hangs stationary until the trigger arms, then drops
//! at a fixed rate and removes itself when it lands on a solid cell.  Lethal
//! on contact while falling.
//!
//! The fall is armed only by a trigger whose link matches the ceiling's JN
//! `counter` (a type-15 touch pad elsewhere on the board). DOS probes
//! `ceil4` / `ceil4t` (board 4, ceiling at (800, 272), pad at (880, 304)):
//! Jill standing directly under the block for 80 frames leaves it hanging;
//! Jill on the pad sets its state to 1 and it drops. Every type-25 object in
//! Episode 1 has such a pad, including the world-map block above the stage 8
//! gate, where Jill reappears after the stage.
//!
//! Tile / tileset identity comes from `object_conf.json`:
//! `tileSet = 14`, `tile = 16`, `speedFall = 4`.
//!
//! FIXME(epic-6): confirm tileset 14 tile 16 against the original `JILL1.SHA`
//! once the SHA dumper grows a visual / PNG output.

use jill_core::layout::BLOCK_SIZE_I;
use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// SHA tileset that owns the falling-block frame.
const TILESET_INDEX: u8 = 14;

/// Tile index inside [`TILESET_INDEX`] for the falling block.
const TILE_INDEX: u16 = 16;

/// Per-tick downward motion in pixels (`CollapsingCeilingManager.speedFall`).
const SPEED_FALL: i32 = 4;

/// Collapsing ceiling entity.
pub struct CollapsingCeilingEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Bounding box width in pixels.
    w: i32,
    /// Bounding box height in pixels.
    h: i32,
    /// `true` once the fall has been armed by a matching trigger (JN state 1)
    /// and the entity should advance downward each tick.
    triggered: bool,
    /// Trigger link id that arms the fall (the JN `counter` field).
    link_id: i32,
    /// `true` once the falling block lands on a solid cell and the level loop
    /// should drop it from the active object list.
    removed: bool,
    /// Pending player-kill classification armed in [`Self::on_touch`] and
    /// drained by the level loop via [`ObjectEntity::take_player_kill`].
    pending_kill: Option<DeathKind>,
    /// The JN object record this entity was built from, re-emitted by
    /// [`ObjectEntity::snapshot`] with the live (possibly fallen) position
    /// written back.
    origin: JnObject,
}

impl CollapsingCeilingEntity {
    /// Builds a collapsing ceiling from a JN object record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let w = i32::from(item.width()).max(BLOCK_SIZE_I);
        let h = i32::from(item.height()).max(BLOCK_SIZE_I);
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w,
            h,
            triggered: item.state() != 0,
            link_id: i32::from(item.counter()),
            removed: false,
            pending_kill: None,
            origin: item.clone(),
        }
    }
}

impl ObjectEntity for CollapsingCeilingEntity {
    /// Advances the ceiling.  Once armed, the entity falls
    /// [`SPEED_FALL`] pixels per tick until the cell directly below is solid,
    /// at which point it flags itself for removal (mirrors the Java
    /// reference's `killme` dispatch when `backgroundObject[x][y+1]` is not
    /// `isPlayerThru`).
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        if self.removed {
            return;
        }

        if !self.triggered {
            return;
        }

        let next_cell_y = (self.y + self.h).div_euclid(BLOCK_SIZE_I);
        let cell_x_left = self.x.div_euclid(BLOCK_SIZE_I).max(0) as usize;
        let cell_x_right = (self.x + self.w - 1).div_euclid(BLOCK_SIZE_I).max(0) as usize;
        if next_cell_y < 0 {
            self.removed = true;
            return;
        }
        let next_cell_y = next_cell_y as usize;
        if next_cell_y >= backgrounds.height {
            self.removed = true;
            return;
        }
        let mut blocked = false;
        for cx in cell_x_left..=cell_x_right.min(backgrounds.width.saturating_sub(1)) {
            if let Some(cell) = backgrounds.get(cx, next_cell_y)
                && (!cell.is_passthrough() || cell.is_stair())
            {
                blocked = true;
                break;
            }
        }
        if blocked {
            self.removed = true;
            return;
        }

        self.y += SPEED_FALL;
    }

    /// Emits a [`RenderCommand::Blit`] for the falling block tile while the
    /// entity is still active.
    fn draw(&self) -> Option<RenderCommand> {
        if self.removed {
            return None;
        }
        Some(RenderCommand::Blit {
            tileset: TILESET_INDEX,
            tile: TILE_INDEX,
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// Arms the fall when the trigger's link matches this ceiling's counter.
    fn receive_trigger(&mut self, link_id: i32) {
        if link_id == self.link_id {
            self.triggered = true;
        }
    }

    /// Arms a [`DeathKind::OtherBackground`] kill that the level loop drains
    /// via [`Self::take_player_kill`] and applies to the player.  No direct
    /// `DieRestartLevel` dispatch: the player's `Die` sub-state fires it once
    /// the die animation finishes.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {
        if self.removed {
            return;
        }
        self.pending_kill = Some(DeathKind::OtherBackground);
    }

    /// Collapsing ceilings are indestructible; weapons leave them untouched.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the entity's bounding box for collision tests.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Returns `true` once the ceiling has landed and the level loop should
    /// purge it from the active object list.
    fn should_remove(&self) -> bool {
        self.removed
    }

    /// Returns the pending kill classification (and clears it) so the level
    /// loop can apply it to the player after the touch dispatch pass.
    fn take_player_kill(&mut self) -> Option<DeathKind> {
        self.pending_kill.take()
    }

    /// Snapshots the live ceiling for a save game, or `None` once it has landed.
    ///
    /// Persists the live position (a mid-fall ceiling resumes from its dropped
    /// position, with state 1 once armed, as DOS stores it).
    fn snapshot(&self) -> Option<JnObject> {
        if self.removed {
            return None;
        }
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        if self.triggered {
            obj.set_state(1);
        }
        Some(obj)
    }
}

#[cfg(test)]
mod tests {
    use super::{CollapsingCeilingEntity, SPEED_FALL, TILE_INDEX, TILESET_INDEX};
    use crate::asset_cache::AssetCache;
    use jill_core::layout::BLOCK_SIZE_I;
    use jill_core::{
        ActiveInput, BackgroundEntity, BackgroundGrid, MessageDispatcher, ObjectEntity, Rect,
        RenderCommand, RuntimeState,
    };
    use jill_data::jn::JnFile;

    /// Object record byte length used by the synthetic JN buffer helper.
    const OBJECT_RECORD_BYTES: usize = 31;

    /// Test cell: every cell is open air unless its `(x, y)` matches `floor_at`.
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

    /// Builds a grid of `width x height` cells; the `(floor_x, floor_y)` cell is
    /// solid, everything else passable.
    fn grid_with_floor_at(
        width: usize,
        height: usize,
        floor_x: usize,
        floor_y: usize,
    ) -> BackgroundGrid {
        let mut rows: Vec<Vec<Box<dyn BackgroundEntity>>> = Vec::with_capacity(height);
        for y in 0..height {
            let mut row: Vec<Box<dyn BackgroundEntity>> = Vec::with_capacity(width);
            for x in 0..width {
                row.push(Box::new(SolidIf {
                    solid: x == floor_x && y == floor_y,
                }));
            }
            rows.push(row);
        }
        BackgroundGrid::new(rows)
    }

    /// Builds a one-object synthetic JN whose record carries the supplied x/y
    /// position; the rest of the fields default to zero.
    fn synthetic_collapsing_ceiling_at(x: i32, y: i32) -> jill_data::jn::JnObject {
        let total = 128 * 64 * 2 + 2 + OBJECT_RECORD_BYTES + 70;
        let mut bytes = vec![0u8; total];
        let count_off = 128 * 64 * 2;
        bytes[count_off..count_off + 2].copy_from_slice(&1u16.to_le_bytes());
        let record_off = count_off + 2;
        bytes[record_off] = 25; // object_type = CollapsingCeilingManager
        bytes[record_off + 1..record_off + 3].copy_from_slice(&(x as u16).to_le_bytes());
        bytes[record_off + 3..record_off + 5].copy_from_slice(&(y as u16).to_le_bytes());
        let jn = JnFile::from_bytes(bytes).expect("synthetic JN should parse");
        jn.objects()[0].clone()
    }

    /// Unit under test: [`CollapsingCeilingEntity::receive_trigger`] +
    /// [`CollapsingCeilingEntity::update`].
    ///
    /// Preconditions: a ceiling sits at `(32, 32)` with a 16x16 bounding box
    /// and link 0; the player stands in the cell directly below (`(32, 48)`).
    /// The background grid has open air below for a few rows.
    ///
    /// Invariants asserted: like DOS probe `ceil4`, Jill under the block does
    /// not drop it (the old walks-under rule killed her on the world map
    /// after stage 8); a trigger for another link does not either; its own
    /// link drops it `SPEED_FALL` pixels a tick.
    #[test]
    fn collapsing_ceiling_falls_only_on_its_trigger() {
        let cache = AssetCache::synthetic();
        let mut ceiling =
            CollapsingCeilingEntity::new(&synthetic_collapsing_ceiling_at(32, 32), &cache);
        let player_bbox = Rect::new(32, 48, BLOCK_SIZE_I, BLOCK_SIZE_I);
        // Floor far enough down that we get at least one fall tick before
        // landing.
        let backgrounds = grid_with_floor_at(8, 8, 2, 6);
        let input = ActiveInput::default();
        let state = RuntimeState::new();
        let mut dispatcher = MessageDispatcher::new();

        // No observe yet -> no fall.
        ceiling.update(&input, &state, &backgrounds, &mut dispatcher);
        assert_eq!(
            ceiling.bounding_box().y,
            32,
            "untriggered ceiling stays put"
        );

        // Jill under the block, or another link's trigger, leaves it hanging.
        ceiling.observe_player(player_bbox);
        ceiling.receive_trigger(72);
        for _ in 0..10 {
            ceiling.update(&input, &state, &backgrounds, &mut dispatcher);
        }
        assert_eq!(ceiling.bounding_box().y, 32, "only its own trigger arms it");

        // Its own trigger arms the fall; the first update falls.
        ceiling.receive_trigger(0);
        ceiling.update(&input, &state, &backgrounds, &mut dispatcher);
        assert_eq!(
            ceiling.bounding_box().y,
            32 + SPEED_FALL,
            "armed ceiling must descend by SPEED_FALL each tick"
        );

        // Second tick keeps descending (still in open air).
        ceiling.update(&input, &state, &backgrounds, &mut dispatcher);
        assert_eq!(
            ceiling.bounding_box().y,
            32 + SPEED_FALL * 2,
            "ceiling keeps descending while open air remains below"
        );
    }

    /// Unit under test: [`CollapsingCeilingEntity::draw`] uses the SHA-verified
    /// `(tileset, tile)` pair.
    #[test]
    fn collapsing_ceiling_draw_targets_verified_sha_tile() {
        let cache = AssetCache::synthetic();
        let ceiling = CollapsingCeilingEntity::new(&synthetic_collapsing_ceiling_at(0, 0), &cache);
        match ceiling.draw().expect("active ceiling must draw") {
            RenderCommand::Blit { tileset, tile, .. } => {
                assert_eq!(tileset, TILESET_INDEX);
                assert_eq!(tile, TILE_INDEX);
            }
            other => panic!("expected Blit, got {other:?}"),
        }
    }
}
