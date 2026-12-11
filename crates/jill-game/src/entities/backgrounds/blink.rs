//! Blinking platform cell (DMA name `BLINK`, map code 0x81).
//!
//! DOS draws every BLINK cell from one level-wide clock that restarts when
//! the level loads (DOS probes `a2-blink1`, `a2-blink3`, `a3-b8bl`). One cycle
//! is 128 ticks:
//!
//! - ticks 0..32: full colour (tileset 41 tile 8);
//! - ticks 32..64: fading out in four 8-tick steps (tiles 9, 10, 11, 12);
//! - ticks 64..104: gone (black);
//! - ticks 104..128: fading back in (tiles 11, 10, 9, 8 ticks each).
//!
//! The cell is solid while it is drawn and open air while it is gone:
//! Jill standing on one falls as it turns black, about 64 ticks after the
//! level starts (`a2-blink1`). The DMA entry itself is flagged
//! player-through, so the solidity comes only from this clock.

use std::cell::Cell;

use jill_core::{BackgroundEntity, MessageDispatcher, ObjectEntity, RenderCommand};

use crate::asset_cache::AssetCache;
use crate::entities::backgrounds::standard::StdBackgroundEntity;

/// Length of one blink cycle in ticks.
const CYCLE: u32 = 128;

thread_local! {
    /// Ticks since the current level loaded; shared by every BLINK cell so
    /// they blink together even while off screen (cells only update when
    /// visible).
    static BLINK_TICK: Cell<u32> = const { Cell::new(0) };
}

/// Restarts the blink clock; called when a level loads.
pub fn reset_blink_clock() {
    BLINK_TICK.with(|tick| tick.set(0));
}

/// Advances the blink clock by one world tick.
pub fn advance_blink_clock() {
    BLINK_TICK.with(|tick| tick.set(tick.get().wrapping_add(1)));
}

/// Fade step for the current tick: `Some(0)` is full colour, `Some(1..=4)`
/// progressively darker, `None` while the blocks are gone.
fn blink_step() -> Option<u16> {
    blink_step_at(BLINK_TICK.with(Cell::get))
}

/// [`blink_step`] for clock value `tick`.
fn blink_step_at(tick: u32) -> Option<u16> {
    match tick % CYCLE {
        0..32 => Some(0),
        t @ 32..64 => Some(1 + ((t - 32) / 8) as u16),
        64..104 => None,
        t => Some(3 - ((t - 104) / 8) as u16),
    }
}

/// One BLINK cell: draws its fade frame and is solid while visible.
pub struct BlinkBackground {
    /// Standard cell for the tile, flags and map code.
    inner: StdBackgroundEntity,
}

impl BlinkBackground {
    /// Builds a BLINK cell from its DMA `map_code`.
    pub fn for_map_code(map_code: u16, cache: &AssetCache) -> Self {
        Self {
            inner: StdBackgroundEntity::for_map_code(map_code, cache),
        }
    }
}

impl BackgroundEntity for BlinkBackground {
    /// Draws the current fade frame (base tile plus the fade step), or
    /// nothing while the blocks are gone.
    fn draw(&self, screen_x: i32, screen_y: i32) -> Option<RenderCommand> {
        let step = blink_step()?;
        let mut command = self.inner.draw(screen_x, screen_y)?;
        if let RenderCommand::Blit { tile, .. } = &mut command {
            *tile += step;
        }
        Some(command)
    }

    /// No per-cell state: the level-wide clock drives every BLINK cell.
    fn update(&mut self, _cell_x: i32, _cell_y: i32, _dispatcher: &mut MessageDispatcher) {}

    /// No-op: BLINK cells do not react to a touch.
    fn on_player_touch(
        &mut self,
        _player: &mut dyn ObjectEntity,
        _dispatcher: &mut MessageDispatcher,
    ) {
    }

    /// Open air only while the blocks are gone.
    fn is_passthrough(&self) -> bool {
        blink_step().is_none()
    }

    /// BLINK cells are never climbable.
    fn is_climbable(&self) -> bool {
        false
    }

    /// BLINK cells are never stairs.
    fn is_stair(&self) -> bool {
        false
    }

    /// Returns the DMA map code.
    fn dma_map_code(&self) -> Option<u16> {
        self.inner.dma_map_code()
    }
}

#[cfg(test)]
mod tests {
    use super::blink_step_at;

    /// Unit under test: the blink cycle (DOS probe `a2-blink3` colour
    /// timeline, 3.85 VGA frames a tick).
    ///
    /// Invariants asserted: full colour for 32 ticks, four darker steps of
    /// 8 ticks, gone for 40 ticks, three steps back, repeating every 128.
    #[test]
    fn blink_cycle_matches_the_dos_timeline() {
        let steps: Vec<Option<u16>> = (0..128).step_by(8).map(blink_step_at).collect();
        assert_eq!(
            steps,
            [
                Some(0), Some(0), Some(0), Some(0),
                Some(1), Some(2), Some(3), Some(4),
                None, None, None, None, None,
                Some(3), Some(2), Some(1),
            ]
        );
        assert_eq!(blink_step_at(128), Some(0));
    }
}
