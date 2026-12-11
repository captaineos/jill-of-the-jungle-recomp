//! Slug enemy entity (JN object type 11, DOS name `BOBSLUG`).
//!
//! Behaviour measured on the DOS game by reading its live object table each
//! frame (`work/obj_probe_dos.py`, Episode 1 board 9 as stage 11):
//!
//! - walks `x_speed` (authored +-2) pixels per tick along the floor, drawn as
//!   SHA tileset 52, tile 6 while heading left and tile 0 heading right;
//! - when a wall or a floor gap is ahead it stops and turns round: `state`
//!   counts 1..=5, each held for two ticks (`sub_state` toggles 0/1), showing
//!   tiles 5, 4, 3, 2, 1 (left to right) or 1..=5 (right to left); on the tick
//!   after (5, 1) it reverses `x_speed`, clears the state and walks on;
//! - contact costs Jill health (the DOS status panel flashes red);
//! - thrown knives fly straight through it: it cannot be killed with them;
//! - the thrown blade kills it at once (Episode 2 probe `slugblade`, from
//!   a playtester's level 1 save: the slug ahead of Jill is gone 6 frames after
//!   the throw). Its score value is not measured, so none is awarded.

use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_data::jn::JnObject;

use super::enemy_shared::{blocked_ahead, floor_under_next};
use crate::asset_cache::AssetCache;

/// SHA tileset holding the seven slug frames (24 x 24).
const TILESET: u8 = 52;
/// Frame drawn while walking right.
const TILE_RIGHT: u16 = 0;
/// Frame drawn while walking left.
const TILE_LEFT: u16 = 6;
/// Last turn state before the slug reverses.
const LAST_TURN_STATE: i32 = 5;
/// Walking speed when the record carries none.
const DEFAULT_SPEED: i32 = -2;

/// A floor-walking slug.
pub struct SlugEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Authored width.
    w: i32,
    /// Authored height.
    h: i32,
    /// Walking speed; its sign is the heading.
    x_speed: i32,
    /// Turn progress: 0 walking, 1..=5 turning.
    state: i32,
    /// Half-step within a turn state (0 or 1).
    sub_state: i32,
    /// Set once the blade has killed the slug.
    dead: bool,
    /// Set when the slug touches Jill; taken by the level loop.
    pending_kill: Option<DeathKind>,
    /// Source record, re-emitted with live state by [`ObjectEntity::snapshot`].
    origin: JnObject,
}

impl SlugEntity {
    /// Builds a slug from its JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        let speed = i32::from(item.x_speed());
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w: i32::from(item.width()).max(1),
            h: i32::from(item.height()).max(1),
            x_speed: if speed == 0 { DEFAULT_SPEED } else { speed },
            state: i32::from(item.state()).clamp(0, LAST_TURN_STATE),
            sub_state: i32::from(item.sub_state() & 1),
            dead: false,
            pending_kill: None,
            origin: item.clone(),
        }
    }

    /// Advances one game tick against `backgrounds`.
    fn step(&mut self, backgrounds: &BackgroundGrid) {
        if self.state > 0 {
            if self.sub_state == 0 {
                self.sub_state = 1;
                return;
            }
            self.sub_state = 0;
            if self.state < LAST_TURN_STATE {
                self.state += 1;
                return;
            }
            self.state = 0;
            self.x_speed = -self.x_speed;
            self.x += self.x_speed;
            return;
        }
        let (x, y, w, h, xd) = (self.x, self.y, self.w, self.h, self.x_speed);
        if blocked_ahead(backgrounds, x, y, w, h, xd) || !floor_under_next(backgrounds, x, y, w, h, xd)
        {
            self.state = 1;
            self.sub_state = 0;
        } else {
            self.x += xd;
        }
    }

    /// The frame for the current heading and turn state.
    fn tile(&self) -> u16 {
        let state = self.state as u16;
        match (self.state, self.x_speed < 0) {
            (0, true) => TILE_LEFT,
            (0, false) => TILE_RIGHT,
            (_, true) => TILE_LEFT - state,
            (_, false) => TILE_RIGHT + state,
        }
    }
}

impl ObjectEntity for SlugEntity {
    /// Walks or turns.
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

    /// Touching the slug costs Jill health.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {
        if self.dead {
            return;
        }
        self.pending_kill = Some(DeathKind::Enemy);
    }

    /// A blade hit kills the slug (knives never reach it: see
    /// [`ObjectEntity::only_blade_hurts`]).
    fn on_kill(&mut self, damage: i32, _death_kind: DeathKind) {
        if damage >= 1 {
            self.dead = true;
            self.pending_kill = None;
        }
    }

    /// The slug takes weapon hits, from the blade only.
    fn is_weapon_target(&self) -> bool {
        true
    }

    /// Knives fly through the slug; only the blade kills it.
    fn only_blade_hurts(&self) -> bool {
        true
    }

    /// `true` once the blade has killed the slug.
    fn is_dead(&self) -> bool {
        self.dead
    }

    /// A killed slug leaves the level.
    fn should_remove(&self) -> bool {
        self.dead
    }

    /// The authored box at the live position.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Writes back position, heading and turn state.
    fn snapshot(&self) -> Option<JnObject> {
        if self.dead {
            return None;
        }
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(self.x_speed as i16, obj.y_speed());
        obj.set_state(self.state as i16);
        obj.set_sub_state(self.sub_state as u16);
        Some(obj)
    }

    /// Hands a pending contact hit to the level loop.
    fn take_player_kill(&mut self) -> Option<DeathKind> {
        self.pending_kill.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jill_core::BackgroundEntity;

    /// A background cell: solid or open.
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

    /// Floor on row 57 from column 62 rightwards; open water left of it
    /// (the board-9 ledge the DOS slug turned at, x 992).
    fn ledge() -> BackgroundGrid {
        let rows = (0..64)
            .map(|y| {
                (0..128)
                    .map(|x| Box::new(Cell(y == 57 && x >= 62)) as Box<dyn BackgroundEntity>)
                    .collect()
            })
            .collect();
        BackgroundGrid::new(rows)
    }

    /// Reproduces the DOS trace: the slug reaches x 992, turns for ten ticks
    /// through states 1..=5, then walks right from 994.
    #[test]
    fn slug_turns_at_a_floor_edge_like_the_dos_game() {
        let grid = ledge();
        let origin = JnObject::spawned(11, 994, 888, 24, 24);
        let mut slug = SlugEntity::new(&origin, &AssetCache::synthetic());
        slug.step(&grid);
        assert_eq!((slug.x, slug.state), (992, 0));
        let mut trace = Vec::new();
        for _ in 0..11 {
            slug.step(&grid);
            trace.push((slug.x, slug.state, slug.sub_state, slug.tile()));
        }
        assert_eq!(
            trace,
            [
                (992, 1, 0, 5),
                (992, 1, 1, 5),
                (992, 2, 0, 4),
                (992, 2, 1, 4),
                (992, 3, 0, 3),
                (992, 3, 1, 3),
                (992, 4, 0, 2),
                (992, 4, 1, 2),
                (992, 5, 0, 1),
                (992, 5, 1, 1),
                (994, 0, 0, 0),
            ]
        );
    }

    /// Touching costs health once per touch; only the blade may hit it, and
    /// a hit kills it (DOS probes `sparkknife`, `slugblade`).
    #[test]
    fn slug_hurts_on_touch_and_dies_to_the_blade() {
        let origin = JnObject::spawned(11, 1000, 888, 24, 24);
        let mut slug = SlugEntity::new(&origin, &AssetCache::synthetic());
        assert!(slug.is_weapon_target() && slug.only_blade_hurts());
        slug.on_touch(&RuntimeState::new(), &mut MessageDispatcher::new());
        assert_eq!(slug.take_player_kill(), Some(DeathKind::Enemy));
        assert_eq!(slug.take_player_kill(), None);
        slug.on_kill(1, DeathKind::Enemy);
        assert!(slug.is_dead() && slug.should_remove() && slug.snapshot().is_none());
    }
}
