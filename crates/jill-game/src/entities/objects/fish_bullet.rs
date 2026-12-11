//! Fish bullet (JN object type 63, DOS `FISHBULLET`).
//!
//! The shot the player fires with ALT while in fish form. Measured against the
//! DOS game (probes `f-fire`, `f-fire2`, `f-anim`, `f-wall` on Episode 1
//! board 9):
//!
//! - one bullet per new ALT press, 12 x 5, at the fish's `y`; it starts at
//!   `x - 8` when the fish last swam right (or has not swum yet) and at
//!   `x + 24` when it last swam left;
//! - it flies at the fish's last swimming speed (8 px a tick, or 0 when the
//!   fish has not swum since the change: such a bullet hangs where it was
//!   fired), starting on the tick after the shot;
//! - it vanishes when its next step would enter a solid cell, and once it is
//!   wholly off the visible game area;
//! - it kills what a knife kills and keeps flying (a bad fish died under it
//!   and the bullet went on);
//! - tileset 51, tile 22 flying right, tile 21 otherwise.

use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, ObjectEntity, Rect, RenderCommand,
    RuntimeState,
};
use jill_core::layout::BLOCK_SIZE_I;
use jill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// JN type byte of the fish bullet (`SpawnAt` object type too).
pub(crate) const FISH_BULLET_TYPE: u8 = 63;
/// Bullet box width (DOS probe `f-fire`).
const WIDTH: i32 = 12;
/// Bullet box height (DOS probe `f-fire`).
const HEIGHT: i32 = 5;
/// SHA tileset holding the bullet frames (shared with the fish frames).
const TILESET: u8 = 51;
/// Frame drawn while flying right.
const TILE_RIGHT: u16 = 22;
/// Frame drawn while flying left or hanging still.
const TILE_LEFT: u16 = 21;

/// A fish bullet in flight.
pub struct FishBulletEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Horizontal speed in pixels per tick.
    xd: i32,
    /// Set once the bullet hits a wall or leaves the screen.
    removed: bool,
    /// The JN record the bullet was built from (or a synthetic one when
    /// fired), re-emitted by [`ObjectEntity::snapshot`].
    origin: JnObject,
}

impl FishBulletEntity {
    /// Builds a bullet from a saved JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            xd: i32::from(item.x_speed()),
            removed: false,
            origin: item.clone(),
        }
    }

    /// Builds a bullet fired by the fish at `(x, y)` flying at `xd`.
    pub fn new_at(x: i32, y: i32, xd: i32) -> Self {
        Self {
            x,
            y,
            xd,
            removed: false,
            origin: JnObject::spawned(
                FISH_BULLET_TYPE,
                x.max(0) as u16,
                y.max(0) as u16,
                WIDTH as u16,
                HEIGHT as u16,
            ),
        }
    }

    /// Returns the bullet's world position.
    pub fn position(&self) -> (i32, i32) {
        (self.x, self.y)
    }
}

/// `true` when the box overlaps a cell that is not passable.
fn hits_wall(backgrounds: &BackgroundGrid, x: i32, y: i32) -> bool {
    if x < 0 || y < 0 {
        return true;
    }
    let (x0, y0) = (x.div_euclid(BLOCK_SIZE_I), y.div_euclid(BLOCK_SIZE_I));
    let (x1, y1) = (
        (x + WIDTH - 1).div_euclid(BLOCK_SIZE_I),
        (y + HEIGHT - 1).div_euclid(BLOCK_SIZE_I),
    );
    (y0..=y1).any(|cy| {
        (x0..=x1).any(|cx| {
            backgrounds
                .get(cx as usize, cy as usize)
                .is_some_and(|cell| !cell.is_passthrough())
        })
    })
}

impl ObjectEntity for FishBulletEntity {
    /// Flies one step, or vanishes when the step would enter a wall.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
        if self.removed || self.xd == 0 {
            return;
        }
        if hits_wall(backgrounds, self.x + self.xd, self.y) {
            self.removed = true;
            return;
        }
        self.x += self.xd;
    }

    /// Draws the bullet frame for its direction.
    fn draw(&self) -> Option<RenderCommand> {
        (!self.removed).then_some(RenderCommand::Blit {
            tileset: TILESET,
            tile: if self.xd > 0 { TILE_RIGHT } else { TILE_LEFT },
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// The bullet does nothing to the player.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// A hit does not stop the bullet (DOS probe `f-fire2`).
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the 12 x 5 bullet box.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, WIDTH, HEIGHT)
    }

    /// Keeps flying off the update border until it leaves the screen.
    fn always_active(&self) -> bool {
        true
    }

    /// The bullet hurts what a thrown knife hurts.
    fn is_projectile(&self) -> bool {
        !self.removed
    }

    /// Drops the bullet once it is wholly off the visible game area.
    fn observe_view(&mut self, view: Rect) {
        if !view.intersects(&self.bounding_box()) {
            self.removed = true;
        }
    }

    /// Returns `true` once the bullet is spent.
    fn should_remove(&self) -> bool {
        self.removed
    }

    /// Snapshots the bullet (position and speed), or `None` once spent.
    fn snapshot(&self) -> Option<JnObject> {
        if self.removed {
            return None;
        }
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        obj.set_speed(self.xd as i16, 0);
        obj.set_dimensions(WIDTH as u16, HEIGHT as u16);
        Some(obj)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unit under test: the bullet's flight and its removal off screen.
    ///
    /// Invariants asserted (DOS probe `f-anim`): a right shot moves 8 px a
    /// tick and draws tile 22; a bullet fired before the fish ever swam
    /// (speed 0) hangs in place with tile 21; leaving the visible game area
    /// removes the bullet; a hit does not stop it.
    #[test]
    fn fish_bullet_flies_until_it_leaves_the_screen() {
        let grid = BackgroundGrid::new(Vec::new());
        let state = RuntimeState::new();
        let mut dispatcher = MessageDispatcher::new();
        let input = ActiveInput::new();
        let mut shot = FishBulletEntity::new_at(1140, 992, 8);
        let view = Rect::new(1000, 900, 232, 160);
        let mut xs = Vec::new();
        for _ in 0..3 {
            shot.observe_view(view);
            shot.update(&input, &state, &grid, &mut dispatcher);
            xs.push(shot.position().0);
        }
        assert_eq!(xs, [1148, 1156, 1164]);
        assert!(matches!(shot.draw(), Some(RenderCommand::Blit { tile: 22, tileset: 51, .. })));
        shot.on_kill(1, DeathKind::Enemy);
        assert!(shot.is_projectile(), "a hit does not stop the bullet");
        let mut hanging = FishBulletEntity::new_at(1192, 992, 0);
        hanging.observe_view(view);
        hanging.update(&input, &state, &grid, &mut dispatcher);
        assert_eq!(hanging.position(), (1192, 992));
        assert!(matches!(hanging.draw(), Some(RenderCommand::Blit { tile: 21, .. })));
        shot.observe_view(Rect::new(0, 0, 232, 160));
        assert!(shot.should_remove());
        assert_eq!(shot.snapshot(), None);
    }
}
