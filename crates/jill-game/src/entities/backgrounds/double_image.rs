//! Partly transparent cells drawn over a neighbouring cell's tile.
//!
//! The red platforms (`REDPLATL` / `REDPLATM` / `REDPLATR`) and the pillars
//! (`PILT` / `PILM` / `PILB`) have clear pixels. The Java reference names
//! their handlers `DoubleImageCopyTopBackground` and
//! `DoubleImageCopyRightBackground`: the platform shows the tile of the cell
//! above through its clear pixels, the pillar the tile of the cell to its
//! right. The DOS game draws them that way (Episode 2 board 17: the pillar
//! shaft continues behind the red platforms across it; Episode 3 board 8:
//! the blue wall pattern shows under each platform where the port used to
//! leave black).
//!
//! Behaviour (solid, stair, vine) is the cell's own DMA entry, exactly as a
//! standard cell.

use jill_core::{BackgroundEntity, MessageDispatcher, ObjectEntity, RenderCommand};

use super::standard::StdBackgroundEntity;
use crate::asset_cache::AssetCache;

/// Which neighbour shows through a double-image cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnderlaySource {
    /// The cell above (red platforms).
    Above,
    /// The cell to the right (pillars).
    Right,
}

impl UnderlaySource {
    /// The underlay source for a DMA name, or `None` for ordinary cells.
    pub fn for_name(dma_name: &str) -> Option<Self> {
        match dma_name {
            "REDPLATL" | "REDPLATM" | "REDPLATR" => Some(Self::Above),
            "PILT" | "PILM" | "PILB" => Some(Self::Right),
            _ => None,
        }
    }

    /// Cell offset `(dx, dy)` of the neighbour that shows through.
    pub fn offset(self) -> (i32, i32) {
        match self {
            Self::Above => (0, -1),
            Self::Right => (1, 0),
        }
    }
}

/// A standard cell drawn over a neighbour's tile.
pub struct DoubleImageBackground {
    /// The cell itself: its tile and its behaviour.
    cell: StdBackgroundEntity,
    /// The neighbour's tile, drawn first.
    under: StdBackgroundEntity,
}

impl DoubleImageBackground {
    /// Builds the cell for `map_code` over the neighbour's `under_map_code`.
    pub fn for_map_codes(map_code: u16, under_map_code: u16, cache: &AssetCache) -> Self {
        Self {
            cell: StdBackgroundEntity::for_map_code(map_code, cache),
            under: StdBackgroundEntity::for_map_code(under_map_code, cache),
        }
    }

    /// Builds the cell from two already built standard cells.
    pub fn new(cell: StdBackgroundEntity, under: StdBackgroundEntity) -> Self {
        Self { cell, under }
    }
}

impl BackgroundEntity for DoubleImageBackground {
    /// The cell's own tile.
    fn draw(&self, screen_x: i32, screen_y: i32) -> Option<RenderCommand> {
        self.cell.draw(screen_x, screen_y)
    }

    /// The neighbour's tile, at this cell's position.
    fn draw_underlay(&self, screen_x: i32, screen_y: i32) -> Option<RenderCommand> {
        self.under.draw(screen_x, screen_y)
    }

    /// No per-tick state.
    fn update(&mut self, _cell_x: i32, _cell_y: i32, _dispatcher: &mut MessageDispatcher) {}

    /// Touching it does nothing.
    fn on_player_touch(
        &mut self,
        _player: &mut dyn ObjectEntity,
        _dispatcher: &mut MessageDispatcher,
    ) {
    }

    /// The cell's own player-through flag.
    fn is_passthrough(&self) -> bool {
        self.cell.is_passthrough()
    }

    /// The cell's own vertical solidity (platforms are one-way floors).
    fn blocks_vertical(&self, player_yd: i32) -> bool {
        self.cell.blocks_vertical(player_yd)
    }

    /// The cell's own vine flag.
    fn is_climbable(&self) -> bool {
        self.cell.is_climbable()
    }

    /// The cell's own stair flag.
    fn is_stair(&self) -> bool {
        self.cell.is_stair()
    }

    /// The cell's own map code.
    fn dma_map_code(&self) -> Option<u16> {
        self.cell.dma_map_code()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jill_data::dma::DmaFile;

    /// A two-entry DMA: map code 1 = `REDPLATM` (tileset 14 tile 22,
    /// PLAYERTHRU | STAIR | MSGDRAW), map code 2 = a solid wall (tileset 41
    /// tile 16).
    fn dma() -> DmaFile {
        let mut bytes = Vec::new();
        for (code, tile, tileset, flags, name) in
            [(1u16, 22u8, 14u8, 0x13u16, &b"REDPLATM"[..]), (2, 16, 41, 0, b"WALL")]
        {
            bytes.extend_from_slice(&code.to_le_bytes());
            bytes.push(tile);
            bytes.push(tileset);
            bytes.extend_from_slice(&flags.to_le_bytes());
            bytes.push(name.len() as u8);
            bytes.extend_from_slice(name);
        }
        DmaFile::from_bytes(bytes).expect("DMA parses")
    }

    /// Platforms take the cell above, pillars the cell to the right, other
    /// names nothing.
    #[test]
    fn underlay_source_follows_the_java_handlers() {
        assert_eq!(UnderlaySource::for_name("REDPLATL").map(UnderlaySource::offset), Some((0, -1)));
        assert_eq!(UnderlaySource::for_name("PILM").map(UnderlaySource::offset), Some((1, 0)));
        assert_eq!(UnderlaySource::for_name("BRICKNORM"), None);
    }

    /// The wall tile is drawn under the platform at the platform's position,
    /// and the platform keeps its own one-way floor behaviour.
    #[test]
    fn platform_draws_the_wall_beneath_and_stays_a_one_way_floor() {
        let dma = dma();
        let cell = DoubleImageBackground::new(
            StdBackgroundEntity::from_dma_entry(dma.get_by_map_code(1).unwrap()),
            StdBackgroundEntity::from_dma_entry(dma.get_by_map_code(2).unwrap()),
        );
        assert!(matches!(
            cell.draw_underlay(40, 50),
            Some(RenderCommand::Blit { tileset: 41, tile: 16, x: 40, y: 50, .. })
        ));
        assert!(matches!(
            cell.draw(40, 50),
            Some(RenderCommand::Blit { tileset: 14, tile: 22, x: 40, y: 50, .. })
        ));
        assert!(cell.is_passthrough() && cell.blocks_vertical(1) && !cell.blocks_vertical(-1));
        assert_eq!(cell.dma_map_code(), Some(1));
    }
}
