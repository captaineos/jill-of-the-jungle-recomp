//! Flag object entity (JN object type 66, DOS name `FLAG`).
//!
//! Measured on the DOS game (Episode 1 board 4, the castle flags): the
//! counter cycles 0..=5, one step per tick, and the flag draws SHA tileset 5
//! tile `counter / 2 + 1` (tiles 1, 1, 2, 2, 3, 3) at the object position.
//! Flags are scenery: not solid, not harmful.

use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// SHA tileset holding the waving flag frames (32 x 16).
const TILESET: u8 = 5;
/// Counter period: 0..=5.
const PERIOD: i32 = 6;

/// A waving flag.
pub struct FlagEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Authored width.
    w: i32,
    /// Authored height.
    h: i32,
    /// Wave phase, `0..PERIOD`.
    counter: i32,
    /// Source record, re-emitted with the live phase.
    origin: JnObject,
}

impl FlagEntity {
    /// Builds a flag from its JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w: i32::from(item.width()).max(1),
            h: i32::from(item.height()).max(1),
            counter: i32::from(item.counter()).rem_euclid(PERIOD),
            origin: item.clone(),
        }
    }

    /// The tile drawn for the current phase.
    fn tile(&self) -> u16 {
        (self.counter / 2 + 1) as u16
    }
}

impl ObjectEntity for FlagEntity {
    /// Advances the wave phase.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        _backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        self.counter = (self.counter + 1) % PERIOD;
    }

    /// Draws the current wave frame.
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

    /// Flags ignore the player.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Flags cannot be hurt.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// The authored box.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Scenery: projectiles pass through.
    fn is_decorative(&self) -> bool {
        true
    }

    /// Writes back the wave phase.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_counter(self.counter as i16);
        Some(obj)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The DOS frame sequence over one period: 1, 1, 2, 2, 3, 3.
    #[test]
    fn flag_waves_through_tiles_one_to_three() {
        let origin = JnObject::spawned(66, 1456, 80, 36, 16);
        let mut flag = FlagEntity { x: 1456, y: 80, w: 36, h: 16, counter: 0, origin };
        let mut tiles = Vec::new();
        for _ in 0..6 {
            tiles.push(flag.tile());
            flag.counter = (flag.counter + 1) % PERIOD;
        }
        assert_eq!(tiles, [1, 1, 2, 2, 3, 3]);
        assert_eq!(flag.counter, 0);
    }
}
