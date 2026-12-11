//! Prince figure entity (JN object type 13, DOS name `PAUL`, Episode 3).
//!
//! Measured on the DOS game by reading its live object table and matching
//! the drawn sprites (`work/obj_probe_dos.py`, Episode 3 board 2 probe
//! paul1, board 14 probe paul2):
//!
//! - a still figure of the prince: in 200 ticks no field of any `PAUL`
//!   record changed, on either board;
//! - drawn from SHA tileset 57 at the record position, tile `state`
//!   (board 2 object 25: state 6 -> tile 6; board 14 object 140: state 7 ->
//!   tile 7, inside its 24 x 32 box);
//! - records whose `state` is past the tileset's 11 frames (12, 13, 14 on
//!   board 2) draw nothing there;
//! - touching it does nothing.

use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// SHA tileset holding the prince frames.
const TILESET: u8 = 57;
/// Frames in that tileset; later `state` values draw nothing.
const FRAMES: i16 = 11;

/// A still prince figure.
pub struct PaulEntity {
    /// Frame to draw, if any.
    tile: Option<u16>,
    /// Source record, re-emitted unchanged.
    origin: JnObject,
}

impl PaulEntity {
    /// Builds a figure from its JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let state = item.state();
        Self {
            tile: (0..FRAMES).contains(&state).then_some(state as u16),
            origin: item.clone(),
        }
    }
}

impl ObjectEntity for PaulEntity {
    /// The figure never changes.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        _backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
    }

    /// Draws the frame chosen by `state`.
    fn draw(&self) -> Option<RenderCommand> {
        self.tile.map(|tile| RenderCommand::Blit {
            tileset: TILESET,
            tile,
            x: i32::from(self.origin.x()),
            y: i32::from(self.origin.y()),
            opaque: false,
            clip: None,
        })
    }

    /// Touching the figure does nothing.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Weapons do not affect it.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// The authored box.
    fn bounding_box(&self) -> Rect {
        Rect::new(
            i32::from(self.origin.x()),
            i32::from(self.origin.y()),
            i32::from(self.origin.width()),
            i32::from(self.origin.height()),
        )
    }

    /// Scenery: kept out of the projectile pass.
    fn is_decorative(&self) -> bool {
        true
    }

    /// The record is never changed.
    fn snapshot(&self) -> Option<JnObject> {
        Some(self.origin.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Board 14 object 140 (state 7) draws tile 7 at its record; board 2
    /// object 24 (state 13) draws nothing; neither changes its record.
    #[test]
    fn paul_draws_its_state_frame_or_nothing() {
        let mut shown = JnObject::spawned(13, 736, 144, 24, 32);
        shown.set_state(7);
        let paul = PaulEntity::new(&shown, &AssetCache::synthetic());
        assert!(matches!(
            paul.draw(),
            Some(RenderCommand::Blit { tileset: 57, tile: 7, x: 736, y: 144, .. })
        ));
        assert_eq!(paul.snapshot().map(|o| o.state()), Some(7));
        let mut hidden = JnObject::spawned(13, 416, 96, 16, 32);
        hidden.set_state(13);
        assert!(PaulEntity::new(&hidden, &AssetCache::synthetic()).draw().is_none());
    }
}
