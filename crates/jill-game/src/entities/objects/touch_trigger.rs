//! Touch trigger entity (JN object type 15).
//!
//! Mirrors `org.jill.game.entities.obj.TouchTriggerManager` from the Java
//! reference: when the player overlaps the trigger the entity dispatches a
//! [`MessageType::Trigger`] message carrying the trigger's `counter` field as
//! its link id.  Receivers (e.g. `BridgerEntity`) inspect
//! the link id to decide whether the trigger targets them.
//!
//! Measured on DOS (`work/obj_probe_dos.py`):
//! - a trigger whose `state` is 0 fires once, on the first touch, and is
//!   removed from the object list at once (Episode 3 board 1, probe trg4:
//!   the corridor triggers vanish one by one as Jill reaches them, and each
//!   opens the next gate column; probes jj3 / jj3b from a playtester's save: she
//!   walks through and back with no gate returning);
//! - a trigger authored with a non-zero `state` never fires and stays
//!   (Episode 2 board 3, probe trg2: Jill stands on the state-1 trigger at
//!   (1136, 912) and its gate never changes; Episode 2 board 11 has four
//!   such triggers).
//!
//! The Java reference re-fired on every touched tick, which toggled the
//! Episode 3 corridor gates around Jill and trapped her mid-air.

use jill_core::layout::BLOCK_SIZE_I;
use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload, MessageType,
    ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use jill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// Touch trigger entity.
pub struct TouchTriggerEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Bounding box width in pixels.
    w: i32,
    /// Bounding box height in pixels.
    h: i32,
    /// Link identifier copied from the JN `counter` field; receivers compare
    /// this against their own `counter` to decide whether the trigger targets
    /// them.
    counter: i16,
    /// The JN object record this entity was built from, re-emitted by
    /// [`ObjectEntity::snapshot`] with the live position written back.  The
    /// authored `counter` (link id) is preserved untouched.
    origin: JnObject,
    /// Whether the trigger can fire: its authored `state` is 0.
    armed: bool,
    /// Set once the trigger has fired; a fired trigger is removed unless a
    /// still-shut door re-arms it.
    fired: bool,
    /// Re-armed by a still-shut door: fire again once the player has stepped
    /// off (DOS keeps a locked door's trigger, probe `lockdoor8`).
    rearm: bool,
    /// The player touched the trigger during the last touch pass.
    touching: bool,
}

impl TouchTriggerEntity {
    /// Builds a touch trigger from a JN object record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let w = i32::from(item.width()).max(BLOCK_SIZE_I);
        let h = i32::from(item.height()).max(BLOCK_SIZE_I);
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w,
            h,
            origin: item.clone(),
            counter: item.counter(),
            armed: item.state() == 0,
            fired: false,
            rearm: false,
            touching: false,
        }
    }

    /// Returns the JN `counter` value used as the trigger's link identifier.
    pub fn counter(&self) -> i16 {
        self.counter
    }
}

impl ObjectEntity for TouchTriggerEntity {
    /// A re-armed trigger becomes live again once the player is off it.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        _backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        if self.rearm && !self.touching {
            self.rearm = false;
            self.fired = false;
        }
        self.touching = false;
    }

    /// Triggers render no sprite.
    fn draw(&self) -> Option<RenderCommand> {
        None
    }

    /// Dispatches a [`MessageType::Trigger`] message carrying the trigger's
    /// link id, the first time only.
    fn on_touch(&mut self, _state: &RuntimeState, dispatcher: &mut MessageDispatcher) {
        self.touching = true;
        if !self.armed || self.fired {
            return;
        }
        self.fired = true;
        dispatcher.send(
            MessageType::Trigger,
            MessagePayload::Count(i32::from(self.counter)),
        );
    }

    /// Touch triggers are not damaged by weapons.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// A fired trigger leaves the board, as in DOS.
    fn should_remove(&self) -> bool {
        self.fired && !self.rearm
    }

    /// Kept for another try when its door is still locked.
    fn rearm_trigger(&mut self, link_id: i32) {
        if self.fired && link_id == i32::from(self.counter) {
            self.rearm = true;
        }
    }


    /// Returns the trigger's bounding box for collision tests.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Snapshots the trigger for a save game (always persisted, position +
    /// authored link id via the origin).
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        Some(obj)
    }
}

#[cfg(test)]
mod tests {
    use super::TouchTriggerEntity;
    use crate::asset_cache::AssetCache;
    use jill_core::{
        MessageDispatcher, MessageHandler, MessagePayload, MessageType, ObjectEntity, RuntimeState,
    };
    use jill_data::jn::JnFile;
    use std::sync::{Arc, Mutex};

    /// Object record byte length used by the synthetic JN buffer helpers.
    const OBJECT_RECORD_BYTES: usize = 31;

    /// Shared recording buffer used by `RecordingHandler` in unit tests.
    type RecordingBuffer = Arc<Mutex<Vec<(MessageType, MessagePayload)>>>;

    /// Test helper: records every delivered message into a shared buffer.
    struct RecordingHandler(RecordingBuffer);

    impl MessageHandler for RecordingHandler {
        /// Appends `(msg_type, payload)` to the recording buffer.
        fn handle(&mut self, msg_type: MessageType, payload: &MessagePayload) {
            self.0.lock().unwrap().push((msg_type, payload.clone()));
        }
    }

    /// Builds a one-object JN file whose record has `object_type = 15` and
    /// the supplied `counter`, returning the inner `JnObject` clone.
    fn synthetic_trigger_object(counter: i16) -> jill_data::jn::JnObject {
        let total = 128 * 64 * 2 + 2 + OBJECT_RECORD_BYTES + 70;
        let mut bytes = vec![0u8; total];
        let count_off = 128 * 64 * 2;
        bytes[count_off..count_off + 2].copy_from_slice(&1u16.to_le_bytes());
        let record_off = count_off + 2;
        bytes[record_off] = 15;
        let counter_off = record_off + 19;
        bytes[counter_off..counter_off + 2].copy_from_slice(&counter.to_le_bytes());
        let jn = JnFile::from_bytes(bytes).expect("synthetic JN should parse");
        jn.objects()[0].clone()
    }

    /// Unit under test: [`TouchTriggerEntity::on_touch`].
    ///
    /// Invariants asserted: dispatches a [`MessageType::Trigger`] message
    /// carrying the trigger's `counter` as a [`MessagePayload::Count`] link
    /// id once and is then removed; a trigger authored with a non-zero
    /// `state` never fires (DOS probes trg4 and trg2).
    #[test]
    fn on_touch_fires_once_with_counter_link_id() {
        let cache = AssetCache::synthetic();
        let mut trigger = TouchTriggerEntity::new(&synthetic_trigger_object(7), &cache);
        let buf: RecordingBuffer = Arc::new(Mutex::new(Vec::new()));
        let mut dispatcher = MessageDispatcher::new();
        dispatcher.subscribe(
            MessageType::Trigger,
            Box::new(RecordingHandler(Arc::clone(&buf))),
        );

        let state = RuntimeState::new();
        trigger.on_touch(&state, &mut dispatcher);
        trigger.on_touch(&state, &mut dispatcher);

        {
            let received = buf.lock().unwrap();
            assert_eq!(received.len(), 1, "a trigger fires once");
            assert_eq!(
                received[0],
                (MessageType::Trigger, MessagePayload::Count(7))
            );
        }
        assert!(trigger.should_remove(), "a fired trigger leaves the board");
        let mut inert_record = synthetic_trigger_object(7);
        inert_record.set_state(1);
        let mut inert = TouchTriggerEntity::new(&inert_record, &cache);
        inert.on_touch(&state, &mut dispatcher);
        assert_eq!(buf.lock().unwrap().len(), 1, "a state-1 trigger never fires");
        assert!(!inert.should_remove(), "and it stays");
    }
}
