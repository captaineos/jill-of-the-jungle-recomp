//! Text-tile entities (JN object types 20 and 21).
//!
//! Rust translation of `TextTileManager` from the Java reference.
//!
//! Each record draws its JN string-stack payload at the object's world
//! position: type 20 with the small body font and type 21 with the big
//! title font.  `x_speed` carries the logical EGA foreground color.  The
//! level boards place these labels on the dark-gray sign-plate background
//! tiles (for example the two `" GO UP!"` signs in `1.JN1`), so a level that
//! skips them shows blank gray boxes where the original game shows text.
//! Text tiles carry no collision logic.
//!
//! Types 20 and 21 share the same implementation; the factory registers
//! both type bytes against this entity.

use jill_core::layout::BLOCK_SIZE_I;
use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, FontSize, MessageDispatcher, ObjectEntity, Rect,
    RenderCommand, RuntimeState,
};
use jill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// JN object type drawn with the big title font (`TextTileManager.BIG_TEXT`).
const BIG_TEXT_TYPE: u8 = 21;

/// Largest logical EGA text color accepted by [`RenderCommand::DrawText`].
///
/// Matches the clamp `jn_object_layer::render_text` applies to the same
/// `x_speed` field for the start-menu and map draw paths.
const MAX_TEXT_COLOR: i16 = 7;

/// Text-tile entity (types 20 and 21).
pub struct TextTileEntity {
    /// World X position in pixels.
    x: i32,
    /// World Y position in pixels.
    y: i32,
    /// Bounding box width in pixels.
    w: i32,
    /// Bounding box height in pixels.
    h: i32,
    /// String-stack payload drawn at the object position; empty draws nothing.
    text: String,
    /// Logical EGA foreground color from `x_speed`, clamped to `0..=7`.
    color_index: u8,
    /// Font selected by the object type (20 small, 21 big).
    font: FontSize,
    /// The JN object record this entity was built from, re-emitted by
    /// [`ObjectEntity::snapshot`] with the live position written back.
    origin: JnObject,
}

impl TextTileEntity {
    /// Builds a text-tile entity from a JN object record and the string-stack
    /// entry its `string_index` points at (`None` when the record has none).
    pub fn new(item: &JnObject, text: Option<&str>, _cache: &AssetCache) -> Self {
        let w = i32::from(item.width()).max(BLOCK_SIZE_I);
        let h = i32::from(item.height()).max(BLOCK_SIZE_I);
        let font = if item.object_type() == BIG_TEXT_TYPE {
            FontSize::Big
        } else {
            FontSize::Small
        };
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            w,
            h,
            text: text.unwrap_or_default().to_owned(),
            color_index: item.x_speed().clamp(0, MAX_TEXT_COLOR) as u8,
            font,
            origin: item.clone(),
        }
    }
}

impl ObjectEntity for TextTileEntity {
    /// Text tiles carry no per-tick gameplay logic.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        _backgrounds: &BackgroundGrid,
        _dispatcher: &mut MessageDispatcher,
    ) {
    }

    /// Emits the label as a world-space [`RenderCommand::DrawText`]; the level
    /// screen translates it into the game area and clips it there.
    fn draw(&self) -> Option<RenderCommand> {
        if self.text.is_empty() {
            return None;
        }
        Some(RenderCommand::DrawText {
            text: self.text.clone(),
            x: self.x,
            y: self.y,
            color_index: self.color_index,
            font: self.font,
        })
    }

    /// Text tiles do not react to player touch.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Text tiles are not destroyed by weapons.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// Returns the bounding box for culling.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    /// Snapshots the static text tile for a save game (always persisted).
    fn snapshot(&self) -> Option<JnObject> {
        let mut obj = self.origin.clone();
        obj.set_position(self.x as u16, self.y as u16);
        Some(obj)
    }
}

#[cfg(test)]
mod tests {
    use super::TextTileEntity;
    use crate::asset_cache::AssetCache;
    use crate::entities::objects::tests::synthetic_object_of_type;
    use jill_core::{FontSize, ObjectEntity, RenderCommand};

    /// Unit under test: `TextTileEntity::draw` for the Stage 7 `" GO UP!"`
    /// sign (type 20 at world (448, 772), `x_speed = 3`).
    ///
    /// Invariants asserted: the entity emits one world-space small-font
    /// `DrawText` carrying the payload and color instead of drawing nothing,
    /// which left the sign plate as a blank gray box.
    #[test]
    fn small_text_tile_draws_its_string_payload() {
        let cache = AssetCache::synthetic();
        let mut item = synthetic_object_of_type(20);
        item.set_position(448, 772);
        item.set_speed(3, -1);
        let entity = TextTileEntity::new(&item, Some(" GO UP!"), &cache);
        assert_eq!(
            entity.draw(),
            Some(RenderCommand::DrawText {
                text: " GO UP!".to_owned(),
                x: 448,
                y: 772,
                color_index: 3,
                font: FontSize::Small,
            })
        );
    }

    /// Unit under test: font and color selection plus the empty-payload case.
    ///
    /// Invariants asserted: type 21 uses the big font, an out-of-range color
    /// clamps to 7, and a record without a string draws nothing.
    #[test]
    fn big_text_tile_clamps_color_and_skips_empty_payload() {
        let cache = AssetCache::synthetic();
        let mut item = synthetic_object_of_type(21);
        item.set_speed(99, -1);
        let entity = TextTileEntity::new(&item, Some("EXIT"), &cache);
        assert!(matches!(
            entity.draw(),
            Some(RenderCommand::DrawText {
                color_index: 7,
                font: FontSize::Big,
                ..
            })
        ));
        assert_eq!(TextTileEntity::new(&item, None, &cache).draw(), None);
    }
}
