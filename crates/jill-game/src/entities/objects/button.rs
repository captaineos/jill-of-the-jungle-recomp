//! Button entity (JN object type 52, DOS name `BUTTON`, Episode 2).
//!
//! Behaviour measured on the DOS game by reading its live object table and
//! map each frame (`work/obj_probe_dos.py`, Episode 2 board 17 probe btn1,
//! board 15 probe btn2):
//!
//! - a wall lamp Jill presses by walking into it; it is not solid;
//! - a press flips `state` (1 <-> 0) and fires its link (the JN `counter`)
//!   like a switch, so linked bridgers build or remove their gates and
//!   bridges at once (board 15: walking right along five buttons flipped
//!   each one and its gate in turn);
//! - while Jill touches it `sub_state` is held at 3; after she leaves it
//!   counts down one per tick, and a new press only happens once it is 0,
//!   so standing on a button presses it once;
//! - drawn from SHA tileset 49: tiles 0 (lit) and 1 (pushed in) face left
//!   (`x_speed` -1), tiles 2 and 3 face right (`x_speed` +1); `state` 1 is
//!   lit, `state` 0 pushed in.

use jill_core::layout::BLOCK_SIZE_I;
use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload, MessageType,
    ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use jill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// SHA tileset holding the button frames.
const TILESET: u8 = 49;
/// First right-facing frame.
const RIGHT_TILES: u16 = 2;
/// `sub_state` while touched; a press needs it back at 0.
const REARM: u16 = 3;

/// A wall button that fires its link when Jill walks into it.
pub struct ButtonEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Box width.
    w: i32,
    /// Box height.
    h: i32,
    /// `true` when lit (DOS `state` 1).
    lit: bool,
    /// Re-arm countdown (DOS `sub_state`).
    rearm: u16,
    /// Jill touched it last tick.
    touched: bool,
    /// Trigger link id (the JN `counter`).
    link_id: i32,
    /// Source record, re-emitted with live state.
    origin: JnObject,
}

impl ButtonEntity {
    /// Builds a button from its JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w: i32::from(item.width()).max(BLOCK_SIZE_I),
            h: i32::from(item.height()).max(BLOCK_SIZE_I),
            lit: item.state() != 0,
            rearm: item.sub_state().min(REARM),
            touched: false,
            link_id: i32::from(item.counter()),
            origin: item.clone(),
        }
    }

    /// The frame for the facing and state.
    fn tile(&self) -> u16 {
        let base = if self.origin.x_speed() > 0 { RIGHT_TILES } else { 0 };
        base + u16::from(!self.lit)
    }
}

impl ObjectEntity for ButtonEntity {
    /// Counts the re-arm down once Jill has left.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        _backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        if !std::mem::take(&mut self.touched) {
            self.rearm = self.rearm.saturating_sub(1);
        }
    }

    /// Draws the lamp.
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

    /// A fresh touch flips the lamp and fires the link.
    fn on_touch(&mut self, _state: &RuntimeState, dispatcher: &mut MessageDispatcher) {
        self.touched = true;
        if self.rearm == 0 {
            self.lit = !self.lit;
            dispatcher.send(MessageType::Trigger, MessagePayload::Count(self.link_id));
        }
        self.rearm = REARM;
    }

    /// Buttons are not destroyed by weapons.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// The authored box.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Kept out of the projectile pass.
    fn is_decorative(&self) -> bool {
        true
    }

    /// Writes back the state and re-arm count.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_state(i16::from(self.lit));
        obj.set_sub_state(self.rearm);
        Some(obj)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jill_core::MessageHandler;
    use std::sync::{Arc, Mutex};

    /// Records fired link ids.
    struct Recorder(Arc<Mutex<Vec<i32>>>);
    impl MessageHandler for Recorder {
        fn handle(&mut self, _: MessageType, payload: &MessagePayload) {
            if let MessagePayload::Count(id) = *payload {
                self.0.lock().unwrap().push(id);
            }
        }
    }

    /// Reproduces DOS probe btn2 (board 15 button 23, lit, facing left):
    /// walking into it pushes it in and fires link 10 once while Jill stays
    /// on it; after she leaves the re-arm runs 3, 2, 1, 0 and the next touch
    /// lights it again and fires again.
    #[test]
    fn button_flips_and_fires_once_per_press_like_dos() {
        let mut origin = JnObject::spawned(52, 288, 544, 16, 16);
        origin.set_speed(-1, 0);
        origin.set_state(1);
        origin.set_counter(10);
        let mut button = ButtonEntity::new(&origin, &AssetCache::synthetic());
        let fired = Arc::new(Mutex::new(Vec::new()));
        let mut dispatcher = MessageDispatcher::new();
        dispatcher.subscribe(MessageType::Trigger, Box::new(Recorder(Arc::clone(&fired))));
        let (state, grid) = (RuntimeState::new(), BackgroundGrid::new(Vec::new()));
        let mut tick = |b: &mut ButtonEntity, touch: bool| {
            b.update(&ActiveInput::default(), &state, &grid, &mut dispatcher);
            if touch {
                b.on_touch(&state, &mut dispatcher);
            }
            b.rearm
        };
        assert_eq!(button.tile(), 0);
        let held: Vec<u16> = (0..4).map(|_| tick(&mut button, true)).collect();
        assert_eq!(held, [3, 3, 3, 3]);
        assert_eq!(button.tile(), 1);
        let left: Vec<u16> = (0..4).map(|_| tick(&mut button, false)).collect();
        assert_eq!(left, [3, 2, 1, 0]);
        tick(&mut button, true);
        assert_eq!(button.tile(), 0);
        assert_eq!(*fired.lock().unwrap(), [10, 10]);
        let snap = button.snapshot().expect("snapshot");
        assert_eq!((snap.state(), snap.sub_state()), (1, 3));
    }

    /// Right-facing buttons use tiles 2 and 3; a record still re-arming
    /// cannot fire.
    #[test]
    fn right_facing_and_rearming_buttons() {
        let mut origin = JnObject::spawned(52, 928, 240, 16, 16);
        origin.set_speed(1, 0);
        origin.set_sub_state(3);
        let mut button = ButtonEntity::new(&origin, &AssetCache::synthetic());
        assert_eq!(button.tile(), 3);
        button.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
        assert_eq!(button.tile(), 3);
    }
}
