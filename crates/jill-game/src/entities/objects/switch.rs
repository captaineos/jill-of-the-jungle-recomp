//! Switch entity (JN object type 32).
//!
//! Rust translation of `SwitchManager` from the Java reference
//! (`open-jill-object-background`).
//!
//! Behaviour measured on the DOS game (Episode 1 board 6, probes sw1-sw5):
//! touching a switch shows "PRESS UP/DOWN TO TOGGLE SWITCH"; while touching
//! it, Down pulls the lever down (state 1, tile 1) and Up pushes it up
//! (state 0, tile 0). Only an actual change dispatches a
//! [`MessageType::Trigger`] carrying the link identifier (the JN `counter`),
//! which toggles linked objects such as knights and toggle walls. Pressing
//! toward the position the lever is already in does nothing.

use jill_core::layout::BLOCK_SIZE_I;
use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, InputCommand, MessageDispatcher, MessagePayload,
    MessageType, ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use jill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// SHA tileset holding the two switch frames (16 x 16).
const SWITCH_TILESET: u8 = 60;
/// Status-bar prompt shown when Jill touches a switch (DOS text).
const PROMPT: &str = "PRESS UP/DOWN TO TOGGLE SWITCH";

/// Switch entity.
pub struct SwitchEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Bounding box width in pixels.
    w: i32,
    /// Bounding box height in pixels.
    h: i32,
    /// Link identifier used to target the matching [`BridgerEntity`](super::BridgerEntity).
    ///
    /// Copied from the JN `counter` field; receivers compare this value
    /// against their own `counter` to decide whether the trigger applies.
    link_id: i32,
    /// Lever frame: tile 0 (lever up) for authored state 0, tile 1 (lever
    /// down) otherwise, as the DOS game draws them on board 6.
    tile: u16,
    /// Set by `on_touch`; read and cleared by the next `update`.
    touched: bool,
    /// Whether Jill was touching on the previous tick (prompt edge).
    was_touching: bool,
    /// Up or Down held on the previous tick (key edge).
    key_held: bool,
    /// The JN object record this entity was built from, re-emitted by
    /// [`ObjectEntity::snapshot`] with the live position written back.  The
    /// authored `counter` (link id) is preserved untouched.
    origin: JnObject,
}

impl SwitchEntity {
    /// Builds a switch entity from a JN object record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let w = i32::from(item.width()).max(BLOCK_SIZE_I);
        let h = i32::from(item.height()).max(BLOCK_SIZE_I);
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w,
            h,
            link_id: i32::from(item.counter()),
            tile: u16::from(item.state() != 0),
            touched: false,
            was_touching: false,
            key_held: false,
            origin: item.clone(),
        }
    }

    /// Returns the link identifier this switch broadcasts.
    pub fn link_id(&self) -> i32 {
        self.link_id
    }
}

impl ObjectEntity for SwitchEntity {
    /// While Jill touches the switch, a fresh Up or Down press moves the
    /// lever and, when it moved, fires the link.
    fn update(
        &mut self,
        input: &ActiveInput,
        _state: &RuntimeState,
        _backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        let touching = std::mem::take(&mut self.touched);
        self.was_touching = touching;
        let up = input.contains(&InputCommand::Up);
        let down = input.contains(&InputCommand::Duck);
        let fresh = (up || down) && !self.key_held;
        self.key_held = up || down;
        if !touching || !fresh {
            return;
        }
        let wanted = u16::from(down);
        if wanted != self.tile {
            self.tile = wanted;
            dispatcher.send(MessageType::Trigger, MessagePayload::Count(self.link_id));
        }
    }

    /// Draws the lever box: SHA tileset 60, matched pixel-exact against the
    /// DOS game's board-6 switches (tile 0 lever up, tile 1 lever down).
    fn draw(&self) -> Option<RenderCommand> {
        Some(RenderCommand::Blit {
            tileset: SWITCH_TILESET,
            tile: self.tile,
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// Dispatches a `Trigger` message carrying the link identifier.
    fn on_touch(&mut self, _state: &RuntimeState, dispatcher: &mut MessageDispatcher) {
        if !self.was_touching {
            dispatcher.send(MessageType::StatusBarText, MessagePayload::Text(PROMPT.into()));
        }
        self.touched = true;
    }

    /// Switches are not destroyed by weapons.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the switch's bounding box for collision detection.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Snapshots the switch for a save game (always persisted, position +
    /// authored link id via the origin).
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_state(self.tile as i16);
        Some(obj)
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use jill_core::{MessageDispatcher, MessageHandler, MessagePayload, MessageType};
    use jill_data::jn::JnFile;
    use std::sync::{Arc, Mutex};

    /// Bytes needed for one JN object record.
    const OBJECT_RECORD_BYTES: usize = 31;

    /// Builds a synthetic JN object record with `object_type = 32` and the
    /// supplied `counter` value (used as the link identifier).
    fn synthetic_switch(counter: i16) -> jill_data::jn::JnObject {
        let total = 128 * 64 * 2 + 2 + OBJECT_RECORD_BYTES + 70;
        let mut bytes = vec![0u8; total];
        let count_off = 128 * 64 * 2;
        bytes[count_off..count_off + 2].copy_from_slice(&1u16.to_le_bytes());
        let record_off = count_off + 2;
        bytes[record_off] = 32;
        let counter_off = record_off + 19;
        bytes[counter_off..counter_off + 2].copy_from_slice(&counter.to_le_bytes());
        let jn = JnFile::from_bytes(bytes).expect("synthetic JN should parse");
        jn.objects()[0].clone()
    }

    /// Records each delivered message into a shared buffer.
    struct Recorder(Arc<Mutex<Vec<(MessageType, MessagePayload)>>>);

    impl MessageHandler for Recorder {
        fn handle(&mut self, msg_type: MessageType, payload: &MessagePayload) {
            self.0.lock().unwrap().push((msg_type, payload.clone()));
        }
    }

    /// Reproduces DOS probes sw1/sw4: touching shows the prompt once and
    /// fires nothing; Up on a raised lever does nothing; Down pulls it and
    /// fires the link once (holding Down does not repeat); Up pushes it back
    /// and fires again; keys without contact are ignored.
    #[test]
    fn up_and_down_toggle_the_switch_while_touched() {
        let cache = crate::asset_cache::AssetCache::synthetic();
        let mut switch = SwitchEntity::new(&synthetic_switch(7), &cache);
        let buf: Arc<Mutex<Vec<(MessageType, MessagePayload)>>> = Arc::new(Mutex::new(Vec::new()));
        let mut dispatcher = MessageDispatcher::new();
        dispatcher.subscribe(MessageType::Trigger, Box::new(Recorder(Arc::clone(&buf))));
        dispatcher.subscribe(MessageType::StatusBarText, Box::new(Recorder(Arc::clone(&buf))));
        let state = RuntimeState::new();
        let grid = BackgroundGrid::new(Vec::new());
        let keys = |cmd: Option<InputCommand>| -> ActiveInput { cmd.into_iter().collect() };
        // One tick: update with `input`, then (optionally) the touch pass.
        let mut tick = |switch: &mut SwitchEntity, input: Option<InputCommand>, touch: bool| {
            switch.update(&keys(input), &state, &grid, &mut dispatcher);
            if touch {
                switch.on_touch(&state, &mut dispatcher);
            }
        };
        tick(&mut switch, None, true);
        tick(&mut switch, None, true);
        tick(&mut switch, Some(InputCommand::Up), true);
        tick(&mut switch, None, true);
        tick(&mut switch, Some(InputCommand::Duck), true);
        tick(&mut switch, Some(InputCommand::Duck), true);
        assert_eq!(switch.tile, 1);
        tick(&mut switch, None, true);
        tick(&mut switch, Some(InputCommand::Up), true);
        assert_eq!(switch.tile, 0);
        tick(&mut switch, None, false);
        tick(&mut switch, None, false);
        tick(&mut switch, Some(InputCommand::Duck), false);
        assert_eq!(switch.tile, 0);
        let received = buf.lock().unwrap();
        assert_eq!(
            *received,
            [
                (MessageType::StatusBarText, MessagePayload::Text(PROMPT.into())),
                (MessageType::Trigger, MessagePayload::Count(7)),
                (MessageType::Trigger, MessagePayload::Count(7)),
            ]
        );
    }

    /// The lever frame follows the authored state, as in DOS.
    #[test]
    fn draws_the_lever_for_its_state() {
        let cache = crate::asset_cache::AssetCache::synthetic();
        let mut item = synthetic_switch(200);
        let tile = |item: &jill_data::jn::JnObject| match SwitchEntity::new(item, &cache).draw() {
            Some(RenderCommand::Blit { tileset: 60, tile, .. }) => tile,
            other => panic!("unexpected draw {other:?}"),
        };
        assert_eq!(tile(&item), 0);
        item.set_state(1);
        assert_eq!(tile(&item), 1);
    }
}
