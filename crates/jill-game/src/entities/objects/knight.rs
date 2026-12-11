//! Knight guard entity (JN object type 44, DOS name `KNIGHT`).
//!
//! Measured on the DOS game (`work/obj_probe_dos.py`, Episode 1 board 6,
//! knights 42-55, probes knight1-5 and sw1-5):
//!
//! - knights never move; the JN `counter` is a link identifier (200-207)
//!   shared with a SWITCH (type 32);
//! - a guarding knight (state 1, `state_count` 6) holds its halberd out
//!   (SHA tileset 36 tile 4) and walking into it kills a full-health Jill;
//!   an upright knight (state 0, `state_count` 0, tile 0) is harmless;
//! - pulling its switch down makes it stand aside: `state_count` 6, 7, 8, 9,
//!   0 (tiles 4, 3, 2, 1, 0), the first step on the switch tick and then one
//!   step every two ticks, with state 0 from the first step;
//! - pushing the switch up makes it guard again: `state_count` 1..=6 (tiles
//!   0, 1, 2, 3, 4, 4), one step every two ticks, state 1 once at 6;
//! - tile 0 is 16 px wide and drawn 8 px right of the object position.
//!
//! - knives fly straight through a knight (probes kh-kn11 / kh-kn13, Episode 3
//!   boards 11 and 13: thrown at body height they reach full launch and the
//!   knight is unharmed), so it is not a weapon target.

use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// SHA tileset holding the knight frames.
const TILESET: u8 = 36;
/// `state_count` of a knight with the halberd fully out.
const THRUST_COUNT: i32 = 6;
/// Tile drawn for each `state_count` 0..=9 (0..=6 rising, 7..=9 lowering).
const TILES: [u16; 10] = [0, 0, 1, 2, 3, 4, 4, 3, 2, 1];
/// Ticks between pose steps.
const STEP_TICKS: i32 = 2;
/// Horizontal offset of the narrow upright frame (tile 0).
const UPRIGHT_OFFSET: i32 = 8;

/// A halberd-wielding knight that guards a passage.
pub struct KnightEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Authored width.
    w: i32,
    /// Authored height.
    h: i32,
    /// `true` while the knight is guarding or turning to guard.
    guard: bool,
    /// Pose, as the DOS `state_count`: 0 upright .. 6 thrust, 7..=9 lowering.
    state_count: i32,
    /// Ticks since the last pose step.
    phase: i32,
    /// Switch link identifier (the JN `counter`).
    link_id: i32,
    /// Set when the knight touches Jill; taken by the level loop.
    pending_kill: Option<DeathKind>,
    /// Source record, re-emitted with live state.
    origin: JnObject,
}

impl KnightEntity {
    /// Builds a knight from its JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let guard = item.state() != 0;
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w: i32::from(item.width()).max(1),
            h: i32::from(item.height()).max(1),
            guard,
            state_count: if guard { THRUST_COUNT } else { 0 },
            phase: 0,
            link_id: i32::from(item.counter()),
            pending_kill: None,
            origin: item.clone(),
        }
    }

    /// One pose step toward the target pose.
    fn pose_step(&mut self) {
        self.state_count = match (self.guard, self.state_count) {
            // Turning to guard mid-lower: continue rising from the pose
            // that shows the same frame.
            (true, sc @ 7..=9) => 11 - sc,
            (true, sc) if sc < THRUST_COUNT => sc + 1,
            (false, sc @ THRUST_COUNT..=8) => sc + 1,
            (false, 9) => 0,
            (false, sc) if sc > 0 => sc - 1,
            (_, sc) => sc,
        };
    }

    /// Advances one tick.
    fn step(&mut self) {
        self.phase += 1;
        if self.phase >= STEP_TICKS {
            self.phase = 0;
            self.pose_step();
        }
    }

    /// The DOS `state` field: 1 only while fully guarding.
    fn state(&self) -> i32 {
        i32::from(self.guard && self.state_count == THRUST_COUNT)
    }

    /// The frame for the current pose.
    fn tile(&self) -> u16 {
        TILES[self.state_count.clamp(0, 9) as usize]
    }
}

impl ObjectEntity for KnightEntity {
    /// Animates a switch-driven pose change.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        _backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        self.step();
    }

    /// Draws the current pose.
    fn draw(&self) -> Option<RenderCommand> {
        let tile = self.tile();
        Some(RenderCommand::Blit {
            tileset: TILESET,
            tile,
            x: self.x + if tile == 0 { UPRIGHT_OFFSET } else { 0 },
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// A guarding knight kills Jill outright.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {
        if self.state() == 1 {
            self.pending_kill = Some(DeathKind::OtherBackground);
        }
    }

    /// Knives do not hurt knights (unverified, see the module docs).
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// The authored box.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Kept out of the projectile pass; player contact is unaffected.
    fn is_decorative(&self) -> bool {
        true
    }

    /// Writes back state and pose.
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_state(self.state() as i16);
        obj.set_state_count(self.state_count as u16);
        Some(obj)
    }

    /// Hands a pending kill to the level loop.
    fn take_player_kill(&mut self) -> Option<DeathKind> {
        self.pending_kill.take()
    }

    /// Its switch changed position: guard or stand aside. Standing aside
    /// starts on the same tick, as in DOS.
    fn receive_trigger(&mut self, link_id: i32) {
        if link_id != self.link_id {
            return;
        }
        self.guard = !self.guard;
        self.phase = 0;
        if !self.guard {
            self.pose_step();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Board-6 knight 43: guarding, link 201.
    fn knight(state: i16) -> KnightEntity {
        let mut origin = JnObject::spawned(44, 992, 848, 32, 32);
        origin.set_state(state);
        origin.set_counter(201);
        KnightEntity::new(&origin, &AssetCache::synthetic())
    }

    /// A guarding knight draws the thrust frame and kills on touch.
    #[test]
    fn guarding_knight_thrusts_and_kills() {
        let mut k = knight(1);
        assert_eq!(k.tile(), 4);
        k.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
        assert_eq!(k.take_player_kill(), Some(DeathKind::OtherBackground));
    }

    /// Reproduces DOS probe sw5: switch down, the knight lowers through
    /// 7, 8, 9, 0 (first step at once); switch up, it rises through 1..=6
    /// and only then guards. Other links are ignored.
    #[test]
    fn switch_lowers_and_raises_the_halberd_like_dos() {
        let mut k = knight(1);
        k.receive_trigger(207);
        assert_eq!(k.state_count, 6);
        k.receive_trigger(201);
        let mut counts = vec![(k.state(), k.state_count)];
        for _ in 0..8 {
            k.step();
            counts.push((k.state(), k.state_count));
        }
        counts.dedup();
        assert_eq!(counts, [(0, 7), (0, 8), (0, 9), (0, 0)]);
        k.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
        assert_eq!(k.take_player_kill(), None);
        k.receive_trigger(201);
        let mut counts = vec![(k.state(), k.state_count)];
        for _ in 0..12 {
            k.step();
            counts.push((k.state(), k.state_count));
        }
        counts.dedup();
        assert_eq!(counts, [(0, 0), (0, 1), (0, 2), (0, 3), (0, 4), (0, 5), (1, 6)]);
        assert_eq!(TILES, [0, 0, 1, 2, 3, 4, 4, 3, 2, 1]);
    }
}
