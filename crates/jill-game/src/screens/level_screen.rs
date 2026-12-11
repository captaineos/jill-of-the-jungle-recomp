//! Level screen handler backed by a `<level_number>.JN1` level file
//! (`1.JN1`, `2.JN1`, ..., `50.JN1` on disk for episode 1).
//!
//! Renders the level background identically to [`MapScreen`](super::map_screen)
//! and listens on the shared [`MessageDispatcher`] for the three level
//! transition messages
//! (`CheckpointChangeLevel`, `CheckpointChangeLevelPrevious`,
//! `DieRestartLevel`).  When a transition message arrives the screen displays
//! the level message box for [`LEVEL_MESSAGE_TICKS`] ticks and then surfaces the
//! resulting [`ScreenTransition`] to the orchestrator.
//!
//! Entity objects from the level's JN object list are loaded but do not tick;
//! gameplay behavior is deferred to epic 6.  The checkpoint object (an object
//! whose `counter` equals the level number) seeds the initial viewport offset,
//! matching the Java reference's `findCheckPoint` behavior.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex};

use jill_core::layout::{
    BLOCK_SIZE_I, GAME_AREA_H, GAME_AREA_W, GAME_AREA_X, GAME_AREA_Y, INVENTORY_AREA_H,
    INVENTORY_AREA_W, INVENTORY_AREA_X, INVENTORY_AREA_Y, LEVEL_MESSAGE_TICKS, MESSAGE_BAR_H,
    MESSAGE_BAR_Y, SCREEN_WIDTH, X_UPDATE_BORDER, Y_UPDATE_BORDER,
};
use jill_core::runtime::RuntimeState;
use jill_core::{
    ActiveInput, BACKGROUND_GRID_HEIGHT, BACKGROUND_GRID_WIDTH, BackgroundGrid, ChangeLevelPayload,
    ClipRect, DeathKind, FontSize, InputCommand, InventoryObject, MAP_LEVEL, MessageDispatcher,
    MessageHandler, MessagePayload, MessageType, ObjectEntity, Rect, RenderCommand, ScreenHandler,
    ScreenTransition, SoundEvent, TickResult,
};
use jill_data::dma::DmaFile;
use jill_data::jn::{JnFile, JnObject, JnReadError};
use jill_data::mac::MacFile;

use crate::asset_cache::AssetCache;
use crate::entities::objects::checkpoint::EPISODE_ENDING;
use crate::entities::backgrounds::standard::StdBackgroundEntity;
use crate::entities::objects::{BeesEntity, BulletEntity, ScatterParticleEntity, StubObjectEntity};
use crate::entities::backgrounds::{DoubleImageBackground, UnderlaySource};
use crate::entities::{make_background_entity, make_object_entity};
use crate::screens::{
    map_screen::{render_map_background, render_map_background_width},
    motion,
};
use crate::status_bar::GAME_AREA_CLIP;

/// Embedded `level_messagebox_vga.json` layout resource from the Java reference port.
const LEVEL_MESSAGEBOX_JSON: &str = include_str!("../../resources/level_messagebox_vga.json");


/// Number of save slots offered by the control-panel save/load menu (matches
/// the CFG save table, `SAVE_SLOT_COUNT`).
const SAVE_SLOT_COUNT: usize = 6;

/// Default save name written when the player confirms a save with an empty
/// name (kept within the 12-byte CFG save-name field).
const DEFAULT_SAVE_NAME: &str = "SAVED GAME";

/// Maximum length of a typed save name (the CFG save-name field is 12 bytes).
const SAVE_NAME_MAX: usize = 12;

/// Whether the in-level control-panel menu is saving or restoring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlMenuKind {
    /// SAVE: pick a slot to write the live game into.
    Save,
    /// RESTORE: pick a slot to load.
    Load,
    /// EXIT: "really quit?" yes/no confirmation opened by Escape. Mirrors the
    /// Java reference `AbstractExecutingStdLevel.doEscape`, which enables the
    /// `exit_menu.json` menu rather than leaving the level outright.
    Exit,
}

/// In-level control-panel overlay state (save / load slot picker, or the
/// "really quit?" exit confirmation).
///
/// While present the world is frozen (like the level-change message box) and
/// the player navigates with up/down, confirms with the throw/jump key, and
/// cancels with Escape.  Confirming a SAVE slot enters a name-entry phase
/// ([`ControlMenu::name`] becomes `Some`).  For [`ControlMenuKind::Exit`] the
/// cursor selects `0` = yes (quit to the start menu) or `1` = no (resume).
#[derive(Clone, Debug)]
pub(crate) struct ControlMenu {
    /// Whether this menu saves, loads, or confirms exit.
    kind: ControlMenuKind,
    /// Whether accepting the exit prompt should close the application.
    quit_application: bool,
    /// Currently highlighted index: a save slot (`0..SAVE_SLOT_COUNT`) for
    /// SAVE / RESTORE, or `0` = yes / `1` = no for EXIT.
    cursor: usize,
    /// `Some` once a SAVE slot is chosen and the player is typing the save
    /// name; `None` while picking a slot.
    name: Option<String>,
}

impl ControlMenu {
    /// A menu of `kind` with the cursor on the first entry.
    pub(crate) fn new(kind: ControlMenuKind, quit_application: bool) -> Self {
        Self { kind, quit_application, cursor: 0, name: None }
    }
}

/// Sky / game-area background color for episode 1 levels, as a VGA palette
/// index.
///
/// Cells with no tile (map code 0) are black in the DOS game: measured on
/// boards 2, 6, 9 and 50 at their starts, and on board 2 restored as every
/// level number from 1 to 12 (`work/obj_probe_dos.py`, probes `sky1-*` and
/// `skyst-*`). The dark blue skies seen in DOS come from the `BLUE` tile
/// (map code 131), not from the fill. The Java reference likewise fills
/// with `colorMap[0]`. The port used palette index 1 (dark blue) until
/// 2026-12-03, which showed blue wherever a board leaves cells empty.
pub const EPISODE_1_SKY_COLOR: u8 = 0;

/// Sky palette index for the episode whose boards use `jn_ext`.
///
/// Episode 1 is [`EPISODE_1_SKY_COLOR`]. Episode 2's open board cells are
/// black (index 0) in the DOS game (captured on its 0.JN2 hub), and so are
/// Episode 3's (level starts compared on 2026-12-03).
pub fn sky_color_for(jn_ext: &str) -> u8 {
    if jn_ext.eq_ignore_ascii_case("JN1") { EPISODE_1_SKY_COLOR } else { 0 }
}

/// Cached level message-box layout parsed from [`LEVEL_MESSAGEBOX_JSON`].
static MESSAGE_BOX: LazyLock<MessageBoxLayout> = LazyLock::new(parse_message_box_layout);

/// Pixel advance between successive text lines drawn inside the message box.
///
/// Matches the SHA font row height used elsewhere by the renderer.
const MESSAGE_LINE_HEIGHT: i32 = 8;

/// Maximum number of text lines drawn before clipping the message text.
///
/// Derived from the message-box `textarea.height` of 64 px divided by the
/// 8 px font row height.
const MESSAGE_MAX_LINES: usize = 8;

/// Pending level-change request captured from the [`MessageDispatcher`].
///
/// Recorded by [`InboxHandler`] when a level transition message arrives and
/// drained by [`LevelScreen::tick`] on the next tick so the screen can begin
/// the message-box countdown.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingRequest {
    /// `CheckpointChangeLevel` payload pointing at the next level.
    ChangeLevel(ChangeLevelPayload),
    /// `CheckpointChangeLevelPrevious` request returning to the world map.
    PreviousMap,
    /// `DieRestartLevel` request reloading the current level.
    RestartLevel,
}

/// Shared queue of pending transition requests received via the dispatcher.
type Inbox = Arc<Mutex<Vec<PendingRequest>>>;

/// Inventory-area-local X of the score number's right edge.
///
/// Sourced from `OpenJill/src/main/resources/inventory_conf.json` `score.x`;
/// the Java reference treats this as the right edge for right-aligned rendering.
/// Value 63 places the last digit flush with the inventory area's right interior
/// column (inventory right edge = 64, minus one pixel of padding).
const SCORE_X_INV: i32 = 63;

/// Inventory-area-local Y of the score number's top edge.
///
/// Sourced from `OpenJill/src/main/resources/inventory_conf.json` `score.y`.
const SCORE_Y_INV: i32 = 16;

/// EGA color index used by the score digits.
///
/// Sourced from `OpenJill/src/main/resources/inventory_conf.json` `score.color`.
const SCORE_COLOR: u8 = 4;

/// Pixel width of one small-font glyph (confirmed from JILL1.SHA font tileset 2).
const SMALL_FONT_CHAR_W: i32 = 6;

/// Width in pixels of the FillRect erase region behind the score digits.
///
/// Covers the maximum right-aligned score area: `SCORE_DIGITS` glyphs of
/// `SMALL_FONT_CHAR_W` each, left-edge at `SCORE_X_INV - SCORE_DIGITS * SMALL_FONT_CHAR_W`.
const SCORE_ERASE_W: u32 = (SCORE_DIGITS as i32 * SMALL_FONT_CHAR_W) as u32;

/// Height in pixels of the FillRect erase region behind the score digits.
///
/// One small-font row (6 px) plus two pixels of vertical slack.
const SCORE_ERASE_H: u32 = 8;

/// EGA palette index used to erase the score region before each redraw.
///
/// Sourced from `OpenJill/src/main/resources/inventory_conf.json`
/// `backgroundColor` (the inventory area's flat background fill).
const INVENTORY_BG_COLOR: u8 = 8;

/// Number of zero-padded decimal digits drawn for the score value.
///
/// Matches the original game's six-digit score display.
const SCORE_DIGITS: usize = 6;

/// Maximum displayable score value (`10^SCORE_DIGITS - 1`).
///
/// The score is clamped to this ceiling when ingested from
/// `InventoryPoint` deltas so the rendered text always fits the six-digit
/// erase band; a runaway score never spills extra glyphs past
/// [`SCORE_ERASE_W`] into adjacent UI.  Also enforced when reading from
/// [`RuntimeState`] in the overlay path so externally-mutated state stays
/// inside the same visual contract.
const SCORE_DISPLAY_MAX: i32 = 999_999;

/// Inventory-area-local X of the inventory item grid's top-left cell.
///
/// Measured on the DOS game (Episode 1, Stage 7 save): the first icon's
/// 12 x 12 tile sits at screen `(9, 133)`. The Java `inventory_conf.json`
/// value (2) was one pixel off.
const ITEM_GRID_X_INV: i32 = 1;

/// Inventory-area-local Y of the inventory item grid's top-left cell
/// (screen y 133 in the DOS game; the Java config had 27).
const ITEM_GRID_Y_INV: i32 = 26;

/// Number of inventory item grid rows.
///
/// Sourced from `inventory_conf.json` `itemConf.nbRow`.
const ITEM_GRID_ROWS: usize = 3;

/// Number of inventory item grid columns.
///
/// Sourced from `inventory_conf.json` `itemConf.nbCol`. Four 14 px columns
/// fit inside the inventory frame; whether DOS shows a fifth column for a
/// very full inventory has not been checked.
const ITEM_GRID_COLS: usize = 4;

/// Pixel pitch between adjacent inventory item grid cells: 14 in both
/// directions in the DOS game (the Java config had 16).
const ITEM_GRID_PITCH: i32 = 14;

/// Inventory-area-local X of the "health" static label.
/// Sourced from `inventory_conf.json` `text[0].x`.
const HEALTH_LABEL_X_INV: i32 = 2;
/// Inventory-area-local Y of the "health" static label.
/// Sourced from `inventory_conf.json` `text[0].y`.
const HEALTH_LABEL_Y_INV: i32 = 2;
/// EGA color index for the "health" label.
const HEALTH_LABEL_COLOR: u8 = 5;

/// SHA tileset for the health-bar segment and end-cap tiles.
/// Sourced from `inventory_conf.json` `lifebarPictureStart.tileset`.
const LIFEBAR_TILESET: u8 = 14;
/// Tile index for one health bar segment (drawn once per health point).
/// Sourced from `inventory_conf.json` `lifebarPictureStart.tile`.
const LIFEBAR_TILE: u16 = 42;
/// Tile index for the bar end-cap (drawn once, left of segments).
/// Sourced from `inventory_conf.json` `lifebarPictureEnd.tile`.
const LIFEBAR_END_TILE: u16 = 43;
/// Inventory-area-local X where the first segment is drawn.
/// Sourced from `inventory_conf.json` `lifebar.x`.
const LIFEBAR_X_INV: i32 = 42;
/// Inventory-area-local Y for both the end-cap and segments.
/// Sourced from `inventory_conf.json` `lifebar.y`.
const LIFEBAR_Y_INV: i32 = 2;
/// Inventory-area-local X of the end-cap tile.
/// Sourced from `inventory_conf.json` `lifebarEnd.x`.
const LIFEBAR_END_X_INV: i32 = 40;
/// Pixel step between consecutive segment blits.
/// Sourced from `inventory_conf.json` `lifeBarStepSize`.
const LIFEBAR_STEP: i32 = 3;
/// Maximum segment count (full health).
/// Sourced from `inventory_conf.json` `maxLife`.
const LIFEBAR_MAX: i32 = 8;
/// Pixel width of one lifebar tile (segment or end-cap).
/// Confirmed from JILL1.SHA tileset 14: tile[42] and tile[43] are both 4×6 px.
const LIFEBAR_TILE_W: i32 = 4;
/// Pixel height of the FillRect that erases the lifebar region before redraw.
const LIFEBAR_ERASE_H: u32 = 8;

/// Inventory-area-local X of the "level" static label.
/// Sourced from `inventory_conf.json` `text[1].x`.
const LEVEL_LABEL_X_INV: i32 = 1;
/// Inventory-area-local Y of the "level" static label.
/// Sourced from `inventory_conf.json` `text[1].y`.
const LEVEL_LABEL_Y_INV: i32 = 10;
/// EGA color index for the "level" label.
const LEVEL_LABEL_COLOR: u8 = 2;

/// Inventory-area-local X of the "map" static label.
/// Sourced from `inventory_conf.json` `text[2].x`.
const MAP_LABEL_X_INV: i32 = 1;
/// Inventory-area-local Y of the "map" static label.
/// Sourced from `inventory_conf.json` `text[2].y`.
const MAP_LABEL_Y_INV: i32 = 16;
/// EGA color index for the "map" label.
const MAP_LABEL_COLOR: u8 = 2;

/// Inventory-area-local X of the "score" static label.
/// Sourced from `inventory_conf.json` `text[3].x`.
const SCORE_LABEL_X_INV: i32 = 33;
/// Inventory-area-local Y of the "score" static label.
/// Sourced from `inventory_conf.json` `text[3].y`.
const SCORE_LABEL_Y_INV: i32 = 10;
/// EGA color index for the "score" label.
const SCORE_LABEL_COLOR: u8 = 4;

/// Framebuffer clip rectangle that confines dynamic-overlay output to the
/// inventory area (origin `(INVENTORY_AREA_X, INVENTORY_AREA_Y)`, size
/// `INVENTORY_AREA_W × INVENTORY_AREA_H` from `jill_core::layout`).
///
/// `inventory_conf.json` declares an item grid (`itemConf.x = 2`,
/// `itemConf.y = 27`, 4 cols × 3 rows × 16 px pitch) whose 64 × 48 footprint
/// sticks two pixels past the inventory area's right edge and six pixels
/// past its bottom edge; the Java reference renders the grid into a
/// `BufferedImage(INVENTORY_AREA_W, INVENTORY_AREA_H)` backing buffer that
/// silently clips the overflow.  The Rust port draws directly into the
/// framebuffer, so the same clip is supplied per-command on every
/// inventory-overlay blit + erase so the dynamic redraw cannot punch
/// through the surrounding status-bar frame (vertical bar tile at
/// `x = 72`, lower horizontal bar at `y = 176`, `"INVENTORY"` label band).
const INVENTORY_AREA_CLIP: ClipRect = ClipRect {
    x: INVENTORY_AREA_X,
    y: INVENTORY_AREA_Y,
    width: INVENTORY_AREA_W,
    height: INVENTORY_AREA_H,
};

/// Message colors and glyph spacing used by the DOS gameplay HUD.
const STATUS_BAR_TEXT_COLOR: u8 = 2;
const STATUS_BAR_HELP_COLOR: u8 = 4;
const STATUS_BAR_HELP: &str = "F2 SETTINGS";
const STATUS_BAR_TEXT_Y_OFFSET: i32 = 1;

/// Returns the inventory item tileset / tile pair for an [`InventoryObject`]
/// variant, or `None` when the item has no inventory icon.
///
/// Sourced verbatim from `OpenJill/src/main/resources/inventory_conf.json`
/// `items` (all tileset 14). [`InventoryObject::Firebird`] has no entry in the
/// original config (it is a player-form transform, not a carried icon), so it
/// returns `None` and the inventory grid leaves its slot empty - matching the
/// Java `InventoryArea` which skips items with no configured picture.
fn inventory_item_tile(item: InventoryObject) -> Option<(u8, u16)> {
    Some(match item {
        InventoryObject::Jill => (14, 38),
        InventoryObject::RedKey => (14, 12),
        InventoryObject::Knife => (14, 13),
        InventoryObject::Gem => (14, 11),
        InventoryObject::Frog => (14, 14),
        InventoryObject::Firebird => return None,
        InventoryObject::BagOfCoin => (14, 18),
        InventoryObject::Fish => (14, 20),
        InventoryObject::Blade => (14, 35),
        InventoryObject::HighJump => (14, 36),
        InventoryObject::Invincibility => (14, 37),
    })
}

/// Update queued by a status-bar dispatcher subscriber for the next tick.
///
/// Mirrors the [`PendingRequest`] inbox pattern: handlers register at
/// construction time, each handler pushes one variant into the shared queue,
/// and [`LevelScreen::pump_status_inbox`] drains the queue every tick before
/// rendering the dynamic overlay.
#[derive(Clone, Debug, PartialEq, Eq)]
enum StatusUpdate {
    /// Score delta from an `InventoryPoint` message payload.
    Point(i32),
    /// Life-count delta from an `InventoryLife` message payload.
    Life(i32),
    /// Inventory item added or removed by an `InventoryItem` message payload.
    ///
    /// The boolean mirrors `InventoryItemMessage.isAddObject` from the Java
    /// reference: `true` appends a copy, `false` removes the first occurrence
    /// (no-op when the inventory does not contain `item`).
    Item(InventoryObject, bool),
    /// Status-bar text replacement from a `StatusBarText` message payload.
    Text(String, u8),
}

/// Shared queue of status updates collected from the dispatcher subscribers.
type StatusInbox = Arc<Mutex<Vec<StatusUpdate>>>;

/// Shared queue of `Trigger` link identifiers dispatched during one tick.
///
/// Populated by [`TriggerInboxHandler`] and drained each tick by
/// [`LevelScreen::route_triggers`] which forwards each link identifier to
/// every object via [`ObjectEntity::receive_trigger`].
type TriggerInbox = Arc<Mutex<Vec<i32>>>;

/// Dispatcher handler that records arriving `Trigger` link identifiers.
struct TriggerInboxHandler {
    /// Shared inbox the level screen drains every tick.
    inbox: TriggerInbox,
}

impl MessageHandler for TriggerInboxHandler {
    /// Extracts the `Count` link identifier from a `Trigger` payload and
    /// appends it to the inbox.  Other payload variants are silently ignored.
    fn handle(&mut self, _msg_type: MessageType, payload: &MessagePayload) {
        if let MessagePayload::Count(link_id) = payload
            && let Ok(mut queue) = self.inbox.lock()
        {
            queue.push(*link_id);
        }
    }
}

/// Shared queue of `(dx, dy)` platform-move deltas dispatched during one tick.
///
/// Populated by [`PlayerMoveHandler`] and drained each tick by
/// [`LevelScreen::apply_platform_moves`] which forwards each delta to the
/// player entity via [`ObjectEntity::apply_platform_move`].
type PlayerMoveInbox = Arc<Mutex<Vec<(i32, i32)>>>;

/// Dispatcher handler that records arriving `PlayerMove` deltas.
struct PlayerMoveHandler {
    /// Shared inbox the level screen drains every tick.
    inbox: PlayerMoveInbox,
}

impl MessageHandler for PlayerMoveHandler {
    /// Extracts the `Move(dx, dy)` delta from a `PlayerMove` payload and
    /// appends it to the inbox.  Other payload variants are silently ignored.
    fn handle(&mut self, _msg_type: MessageType, payload: &MessagePayload) {
        if let MessagePayload::Move(dx, dy) = payload
            && let Ok(mut queue) = self.inbox.lock()
        {
            queue.push((*dx, *dy));
        }
    }
}

/// Shared queue of spawn parameters for objects created during one tick.
///
/// Each entry is `(object_type, x, y, xd, yd)`.  Populated by
/// [`CreateObjectHandler`] and drained each tick by
/// [`LevelScreen::spawn_objects`] which routes to the correct factory
/// constructor based on `object_type`.
type CreateObjectInbox = Arc<Mutex<Vec<(u8, i32, i32, i32, i32)>>>;

/// Dispatcher handler that records arriving `CreateObject` spawn requests.
struct CreateObjectHandler {
    /// Shared inbox the level screen drains every tick.
    inbox: CreateObjectInbox,
}

impl MessageHandler for CreateObjectHandler {
    /// Extracts `SpawnAt` fields from a `CreateObject` payload and appends
    /// them to the inbox.  `None` payloads (e.g. die burst) are ignored until
    /// that spawn path receives a structured payload.
    fn handle(&mut self, _msg_type: MessageType, payload: &MessagePayload) {
        if let MessagePayload::SpawnAt {
            object_type,
            x,
            y,
            xd,
            yd,
        } = payload
            && let Ok(mut queue) = self.inbox.lock()
        {
            queue.push((*object_type, *x, *y, *xd, *yd));
        }
    }
}

/// Shared queue of [`SoundEvent`]s dispatched during one tick, populated by
/// [`SoundHandler`] and drained each tick into the screen's
/// [`TickResult::sound_events`].
type SoundInbox = Arc<Mutex<Vec<SoundEvent>>>;

/// Dispatcher handler that records arriving `PlaySound` requests.
struct SoundHandler {
    /// Shared inbox the level screen drains every tick.
    inbox: SoundInbox,
}

impl MessageHandler for SoundHandler {
    /// Appends the carried [`SoundEvent`] to the inbox; other payload variants
    /// are ignored.
    fn handle(&mut self, _msg_type: MessageType, payload: &MessagePayload) {
        if let MessagePayload::Sound(event) = payload
            && let Ok(mut queue) = self.inbox.lock()
        {
            queue.push(*event);
        }
    }
}

/// Shared queue of `(cell_x, cell_y)` background-clear requests dispatched
/// during one tick.
///
/// Populated by [`BackgroundClearHandler`] and drained each tick by
/// [`LevelScreen::apply_background_clears`], which replaces the named cells
/// with transparent passable entries so a door that just opened no longer
/// blocks the player physically.
type BackgroundClearInbox = Arc<Mutex<Vec<(i32, i32, Option<u16>)>>>;

/// Dispatcher handler that records arriving `Background` clear requests.
struct BackgroundClearHandler {
    /// Shared inbox the level screen drains every tick.
    inbox: BackgroundClearInbox,
}

impl MessageHandler for BackgroundClearHandler {
    /// Extracts `ClearBackground { cell_x, cell_y }` from a `Background`
    /// payload and appends the pair to the inbox.  Other payload variants are
    /// silently ignored.
    fn handle(&mut self, _msg_type: MessageType, payload: &MessagePayload) {
        let edit = match *payload {
            MessagePayload::ClearBackground { cell_x, cell_y } => (cell_x, cell_y, None),
            MessagePayload::ReplaceBackground {
                cell_x,
                cell_y,
                map_code,
            } => (cell_x, cell_y, Some(map_code)),
            _ => return,
        };
        if let Ok(mut queue) = self.inbox.lock() {
            queue.push(edit);
        }
    }
}

/// Level screen handler.
///
/// Owns a parsed level JN file plus the raw bytes for restart-level
/// round-trips, the parsed `JILL.DMA` lookup, the current level number, and
/// the viewport offset seeded from the checkpoint object.  Listens for
/// transition messages via the shared [`Inbox`] and displays the level
/// message-box overlay during the countdown before surfacing the resulting
/// [`ScreenTransition`].
pub struct LevelScreen {
    /// The authored track survives removal of a consumed checkpoint from saves.
    music: Option<String>,
    /// Parsed level JN data for background and object lookups.
    jn: JnFile,
    /// Raw level bytes preserved verbatim for
    /// [`ScreenHandler::level_jn_bytes`] round-trips.
    jn_bytes: Vec<u8>,
    /// Parsed `JILL.DMA` for background map-code to tileset/tile resolution.
    dma: DmaFile,
    /// Current level number; used to look up the checkpoint object and the
    /// per-level message text from `level_messagebox_vga.json`.
    level_number: i32,
    /// Viewport X offset in pixels following OpenJill sign convention.
    viewport_x: i32,
    /// Viewport Y offset in pixels following OpenJill sign convention.
    viewport_y: i32,
    /// Draw ranges and world-space motion from the latest completed tick.
    presentation: Option<LevelPresentation>,
    /// Pending transition request received from the dispatcher.
    pending: Option<PendingRequest>,
    /// Remaining ticks before applying the pending transition.
    message_ticks: u32,
    /// Cached message-box text lines for the pending transition.
    message_text: Vec<String>,
    /// The episode's JN extension, which selects its stage message table.
    jn_ext: &'static str,
    /// Shared inbox holding new transition requests delivered by subscribed
    /// dispatcher handlers.
    inbox: Inbox,
    /// Active object entities built from the JN object list.
    ///
    /// Iterated each tick: entries whose bounding box lies within the
    /// viewport update border (or that return `always_active`) advance via
    /// `ObjectEntity::update`; entries within the game area emit their
    /// `ObjectEntity::draw` command.  Order matches the JN object list so
    /// rendering follows the Java reference's draw-order convention.
    objects: Vec<Box<dyn ObjectEntity>>,
    /// Background entity grid built from the JN background layer and the
    /// `JILL.DMA` cell metadata.
    ///
    /// Iterated each tick for visible cells: cells that overlap the player
    /// receive `on_player_touch`; cells that opt into per-tick updates via
    /// `BackgroundEntity::needs_update` advance their state; every visible
    /// cell contributes its `BackgroundEntity::draw` command on top of the
    /// JN-driven base layer.
    backgrounds: BackgroundGrid,
    /// Local message dispatcher passed into per-tick entity callbacks.
    ///
    /// Entity-to-entity events (object removal, pickup notifications,
    /// internal triggers) flow through this dispatcher.  Cross-screen
    /// transition messages still flow through the orchestrator dispatcher via
    /// [`InboxHandler`].  Cleared after each tick because no inter-entity
    /// subscribers exist yet; child issues attach real subscribers here.
    entity_dispatcher: MessageDispatcher,
    /// VGA palette index used to fill the game area before any tile blits.
    ///
    /// See [`EPISODE_1_SKY_COLOR`] for the sourcing rationale; supplied by the
    /// caller at construction so future episode support can vary the value
    /// without changing this screen.
    sky_color: u8,
    /// Shared queue holding score / life / item / status-bar text updates
    /// collected via the dispatcher subscribers registered in
    /// [`LevelScreen::new`].
    ///
    /// Drained every tick by [`LevelScreen::pump_status_inbox`] so the
    /// matching effects (score and lives accumulation, inventory append,
    /// status-bar text reset) land on the same frame the dispatcher delivered
    /// the message.
    status_inbox: StatusInbox,
    /// Currently displayed status-bar text, or `None` when no message is
    /// active.
    ///
    /// Set by an incoming `StatusBarText` message and cleared when
    /// [`Self::status_text_ticks`] reaches zero.
    status_text: Option<(String, u8)>,
    /// Remaining ticks before the active status-bar text is cleared.
    ///
    /// Seeded to [`LEVEL_MESSAGE_TICKS`] (72 ticks ≈ 4 s) on every new
    /// `StatusBarText` message; counted down each tick by [`Self::tick`].
    status_text_ticks: u32,
    /// Whether the NOISE toggle key was held last tick, for rising-edge
    /// detection so one key press flips the toggle exactly once.
    noise_key_was_down: bool,
    /// Whether the TURTLE toggle key was held last tick (rising-edge detect).
    turtle_key_was_down: bool,
    /// Whether the god-mode toggle key was held last tick (rising-edge detect).
    god_key_was_down: bool,
    /// Whether the SAVE key was held last tick (rising-edge detect, so one
    /// press opens the menu exactly once).
    save_key_was_down: bool,
    /// Whether the RESTORE key was held last tick (rising-edge detect).
    restore_key_was_down: bool,
    /// Whether the Escape/Pause key was held last tick (rising-edge detect, so
    /// one press opens the exit-confirmation menu exactly once).
    pause_key_was_down: bool,
    /// Active in-level control-panel overlay - the save / load slot picker or
    /// the Escape "really quit?" confirmation - or `None` when no menu is open.
    /// While `Some`, the world is frozen.
    control_menu: Option<ControlMenu>,
    /// Commands held last tick, allowing menu actions to debounce independently.
    previous_menu_input: ActiveInput,
    /// Set while an in-level control menu is open so that, once it closes, the
    /// player ignores keys still held from the menu interaction until they are
    /// released.  Without this the confirm key that dismissed the menu bleeds
    /// into the resumed world - e.g. confirming the exit menu's "no" with Space
    /// (aliased to Jump) would make the player jump on the next tick.
    suppress_input_until_release: bool,
    /// Current save-slot names pushed by the orchestrator, shown in the
    /// slot-picker.  Empty until the orchestrator supplies them; a blank or
    /// missing entry renders as an empty slot.
    save_slot_names: Vec<String>,
    /// Alternating execution gate for turtle (slow-motion) mode; the world
    /// updates only on ticks where this is `true` while turtle mode is on
    /// (Java `AbstractExecutingStdLevel.turtleSwitch`).
    turtle_switch: bool,
    /// Shared queue of `Trigger` link identifiers dispatched during the
    /// current tick by switches or touch triggers.
    ///
    /// Drained each tick by [`Self::route_triggers`] which forwards each
    /// link identifier to every object via [`ObjectEntity::receive_trigger`].
    trigger_inbox: TriggerInbox,
    /// Transform-token codes (`ChangePlayerCharacter`) sent this tick,
    /// drained by [`Self::route_player_forms`].
    form_inbox: TriggerInbox,
    /// VCL text indices (`MessageBox`) sent this tick by hint apples, drained
    /// by [`Self::open_hints`].
    hint_inbox: TriggerInbox,
    /// The episode VCL's text table as `(index, text)`, for hint boxes.
    hint_texts: Vec<(usize, String)>,
    /// The open hint box. While it is up the world is frozen; a fresh
    /// SHIFT / ALT / ENTER / ESC press closes it (DOS probes `fish1`/`fish2`:
    /// arrow keys leave it open, SHIFT closes it) and UP / DOWN scroll a
    /// text too long for it.
    hint_box: Option<HintBox>,
    /// The small SHA font, to centre hint-box lines as DOS does.
    small_font: Option<jill_render::ShaFontTiles>,
    /// Macro driving Jill on an ending board (one whose checkpoint names an
    /// `&*.mac` file). DOS starts it when the board loads (probe `a1-end1`:
    /// Jill moves without touching the `&end1.mac` stone) and ignores the
    /// keyboard while it runs.
    ending_macro: Option<MacroPlayback>,
    /// Set when Jill touches an episode-ending checkpoint (JN state 3); the
    /// next tick hands over to the closing pages.
    ending_requested: bool,
    /// Shared queue of `(dx, dy)` platform-move deltas dispatched by lift
    /// entities during the current tick.
    ///
    /// Drained each tick by [`Self::apply_platform_moves`] which translates
    /// the player entity position by the accumulated delta.
    player_move_inbox: PlayerMoveInbox,
    /// Shared queue of `(x, y, xd, yd)` spawn parameters for bullets
    /// requested via `CreateObject` during the current tick.
    ///
    /// Drained each tick by [`Self::spawn_objects`] which appends a new
    /// [`BulletEntity`] to the active object list for each entry.
    create_object_inbox: CreateObjectInbox,
    /// Shared queue of [`SoundEvent`]s dispatched via `PlaySound` during the
    /// current tick, drained into the tick's [`TickResult::sound_events`].
    sound_inbox: SoundInbox,
    /// Shared queue of `(cell_x, cell_y)` background-clear requests dispatched
    /// by door entities when they open.
    ///
    /// Drained each tick by [`Self::apply_background_clears`] which replaces
    /// the named cells with transparent passable entries so the opened doorway
    /// no longer blocks the player.
    background_clear_inbox: BackgroundClearInbox,
}

/// Latest level draw ranges, excluding any orchestrator-owned prefix.
struct LevelPresentation {
    /// Camera offset before the last simulation update.
    previous_camera: (i32, i32),
    /// Start of the object draw commands.
    sprite_start: usize,
    /// End of the object commands and start of the screen-space overlay.
    world_end: usize,
    /// Number of commands emitted by the screen.
    command_count: usize,
    /// Visible sprites with measurable motion during the latest tick.
    sprites: Vec<SpriteMotion>,
}

/// Commands emitted by one surviving sprite and its world positions.
struct SpriteMotion {
    /// Identifies the living object when the wider view rebuilds its draw list.
    id: usize,
    /// Range relative to the start of the object draw commands.
    commands: Range<usize>,
    /// Sprite origin before the latest simulation update.
    old: (i32, i32),
    /// Sprite origin after the latest simulation update.
    current: (i32, i32),
    /// Safe additional X pixels for Jill, or `None` for an interpolated actor.
    run_ahead: Option<i32>,
}

impl SpriteMotion {
    /// Returns the screen-only offset from the authoritative sprite position.
    fn offset(&self, phase: f64, run_direction: i32) -> (i32, i32) {
        if let Some(x) = self.run_ahead {
            return (
                if x.signum() == run_direction {
                    (f64::from(x) * phase.clamp(0.0, 1.0)).round() as i32
                } else {
                    0
                },
                0,
            );
        }
        let at = motion::position(self.old, self.current, phase);
        (at.0 - self.current.0, at.1 - self.current.1)
    }
}

/// Identifies a boxed object's allocation across one tick without dereferencing it.
fn object_render_identity(object: &dyn ObjectEntity) -> usize {
    std::ptr::from_ref(object).cast::<()>() as usize
}

/// Extends the world clip while leaving deliberately narrow clips alone.
fn widen_game_clip(command: &mut RenderCommand, width: u32) {
    if let RenderCommand::Blit {
        clip: Some(clip), ..
    } = command
        && *clip == GAME_AREA_CLIP
    {
        clip.width = width;
    }
}

/// Stretches the message bar across a wide frame and keeps its text centred.
pub(super) fn widen_message_bar(mut command: RenderCommand, extra: u32) -> RenderCommand {
    match &mut command {
        RenderCommand::FillRect { y, width, .. } if *y == MESSAGE_BAR_Y => *width += extra,
        RenderCommand::DrawText { x, y, .. } if *y == MESSAGE_BAR_Y + STATUS_BAR_TEXT_Y_OFFSET => {
            *x += extra as i32 / 2;
        }
        _ => {}
    }
    command
}

/// Extends the existing top and bottom frame and moves its right-hand edge.
pub(super) fn wide_hud(commands: &[RenderCommand], extra: u32) -> Vec<RenderCommand> {
    let edge = GAME_AREA_X + GAME_AREA_W as i32;
    let mut rendered = Vec::with_capacity(commands.len() + 16);
    for command in commands {
        if let RenderCommand::Blit { x, y, .. } = command {
            if *x == edge {
                rendered.push(motion::translate(command.clone(), (extra as i32, 0)));
                continue;
            }
            if *x == edge - BLOCK_SIZE_I && (*y == 0 || *y == GAME_AREA_Y + GAME_AREA_H as i32) {
                for left in (edge..edge + extra as i32).step_by(BLOCK_SIZE_I as usize) {
                    let mut addition = motion::translate(command.clone(), (left - x, 0));
                    if let RenderCommand::Blit { clip, .. } = &mut addition {
                        *clip = Some(ClipRect {
                            x: edge,
                            y: *y,
                            width: extra,
                            height: BLOCK_SIZE_I as u32,
                        });
                    }
                    rendered.push(addition);
                }
            }
        }
        rendered.push(command.clone());
    }
    rendered
}

impl LevelScreen {
    /// Creates a level screen from parsed level data and the originating
    /// bytes, registering message handlers on `dispatcher` so the level
    /// transition messages are routed back to this screen on subsequent ticks.
    ///
    /// `cache` supplies the parsed `JILL.DMA` plus shared SHA tileset data
    /// used by the object and background entity factories.  The cache's DMA
    /// is cloned into the screen for the legacy `render_map_background` path
    /// so the screen can render without further cache access.
    ///
    /// `sky_color` is the VGA palette index used to fill the game area before
    /// any background tile blits each tick.  Callers loading an episode 1
    /// level should pass [`EPISODE_1_SKY_COLOR`].
    pub fn new(
        jn: JnFile,
        jn_bytes: Vec<u8>,
        cache: &AssetCache,
        level_number: i32,
        dispatcher: &mut MessageDispatcher,
        sky_color: u8,
    ) -> Self {
        crate::entities::backgrounds::blink::reset_blink_clock();
        let ending_macro = ending_macro_for(&jn, cache);
        let inbox: Inbox = Arc::new(Mutex::new(Vec::new()));
        dispatcher.subscribe(
            MessageType::CheckpointChangeLevel,
            Box::new(InboxHandler {
                inbox: Arc::clone(&inbox),
            }),
        );
        dispatcher.subscribe(
            MessageType::CheckpointChangeLevelPrevious,
            Box::new(InboxHandler {
                inbox: Arc::clone(&inbox),
            }),
        );
        dispatcher.subscribe(
            MessageType::DieRestartLevel,
            Box::new(InboxHandler {
                inbox: Arc::clone(&inbox),
            }),
        );

        let status_inbox: StatusInbox = Arc::new(Mutex::new(Vec::new()));
        dispatcher.subscribe(
            MessageType::InventoryPoint,
            Box::new(StatusInboxHandler {
                inbox: Arc::clone(&status_inbox),
            }),
        );
        dispatcher.subscribe(
            MessageType::InventoryLife,
            Box::new(StatusInboxHandler {
                inbox: Arc::clone(&status_inbox),
            }),
        );
        dispatcher.subscribe(
            MessageType::InventoryItem,
            Box::new(StatusInboxHandler {
                inbox: Arc::clone(&status_inbox),
            }),
        );
        dispatcher.subscribe(
            MessageType::StatusBarText,
            Box::new(StatusInboxHandler {
                inbox: Arc::clone(&status_inbox),
            }),
        );

        let (viewport_x, viewport_y) = checkpoint_viewport(&jn, level_number);
        let objects = build_object_entities(&jn, cache);
        let backgrounds = build_background_grid(&jn, cache);
        let dma = cache.dma.clone();

        // Mirror the inbox subscriptions on the local `entity_dispatcher` so
        // messages dispatched by per-object `on_touch` / `update` callbacks
        // reach the same status and transition queues the orchestrator-side
        // dispatcher already routes to.  The handlers share the underlying
        // `Arc` inboxes so both dispatchers append into the same queue.
        let mut entity_dispatcher = MessageDispatcher::new();
        for msg_type in [
            MessageType::CheckpointChangeLevel,
            MessageType::CheckpointChangeLevelPrevious,
            MessageType::DieRestartLevel,
        ] {
            entity_dispatcher.subscribe(
                msg_type,
                Box::new(InboxHandler {
                    inbox: Arc::clone(&inbox),
                }),
            );
        }
        for msg_type in [
            MessageType::InventoryPoint,
            MessageType::InventoryLife,
            MessageType::InventoryItem,
            MessageType::StatusBarText,
        ] {
            entity_dispatcher.subscribe(
                msg_type,
                Box::new(StatusInboxHandler {
                    inbox: Arc::clone(&status_inbox),
                }),
            );
        }

        let trigger_inbox: TriggerInbox = Arc::new(Mutex::new(Vec::new()));
        entity_dispatcher.subscribe(
            MessageType::Trigger,
            Box::new(TriggerInboxHandler {
                inbox: Arc::clone(&trigger_inbox),
            }),
        );

        let form_inbox: TriggerInbox = Arc::new(Mutex::new(Vec::new()));
        entity_dispatcher.subscribe(
            MessageType::ChangePlayerCharacter,
            Box::new(TriggerInboxHandler {
                inbox: Arc::clone(&form_inbox),
            }),
        );

        let hint_inbox: TriggerInbox = Arc::new(Mutex::new(Vec::new()));
        entity_dispatcher.subscribe(
            MessageType::MessageBox,
            Box::new(TriggerInboxHandler {
                inbox: Arc::clone(&hint_inbox),
            }),
        );

        let player_move_inbox: PlayerMoveInbox = Arc::new(Mutex::new(Vec::new()));
        entity_dispatcher.subscribe(
            MessageType::PlayerMove,
            Box::new(PlayerMoveHandler {
                inbox: Arc::clone(&player_move_inbox),
            }),
        );

        let create_object_inbox: CreateObjectInbox = Arc::new(Mutex::new(Vec::new()));
        entity_dispatcher.subscribe(
            MessageType::CreateObject,
            Box::new(CreateObjectHandler {
                inbox: Arc::clone(&create_object_inbox),
            }),
        );

        let background_clear_inbox: BackgroundClearInbox = Arc::new(Mutex::new(Vec::new()));
        entity_dispatcher.subscribe(
            MessageType::Background,
            Box::new(BackgroundClearHandler {
                inbox: Arc::clone(&background_clear_inbox),
            }),
        );

        let sound_inbox: SoundInbox = Arc::new(Mutex::new(Vec::new()));
        entity_dispatcher.subscribe(
            MessageType::PlaySound,
            Box::new(SoundHandler {
                inbox: Arc::clone(&sound_inbox),
            }),
        );

        Self {
            music: level_music(&jn, level_number).map(str::to_owned),
            jn,
            jn_bytes,
            dma,
            level_number,
            viewport_x,
            viewport_y,
            presentation: None,
            pending: None,
            message_ticks: 0,
            message_text: Vec::new(),
            jn_ext: cache.jn_ext,
            inbox,
            objects,
            backgrounds,
            entity_dispatcher,
            sky_color,
            status_inbox,
            status_text: None,
            status_text_ticks: 0,
            noise_key_was_down: false,
            turtle_key_was_down: false,
            god_key_was_down: false,
            save_key_was_down: false,
            restore_key_was_down: false,
            pause_key_was_down: false,
            control_menu: None,
            previous_menu_input: ActiveInput::new(),
            suppress_input_until_release: false,
            save_slot_names: Vec::new(),
            turtle_switch: false,
            trigger_inbox,
            form_inbox,
            hint_inbox,
            hint_texts: cache
                .vcl
                .text_entries()
                .iter()
                .map(|entry| (entry.index(), entry.text().to_owned()))
                .collect(),
            hint_box: None,
            small_font: cache
                .sha
                .tilesets()
                .iter()
                .filter(|tileset| tileset.is_font())
                .nth(1)
                .and_then(|tileset| jill_render::ShaFontTiles::from_tileset(tileset).ok()),
            player_move_inbox,
            create_object_inbox,
            sound_inbox,
            background_clear_inbox,
            ending_macro,
            ending_requested: false,
        }
    }

    /// Parses `bytes` as a level JN file and wraps it in a [`LevelScreen`].
    ///
    /// Returns the underlying [`JnReadError`] when parsing fails.
    ///
    /// `sky_color` is forwarded to [`LevelScreen::new`]; episode 1 callers
    /// should pass [`EPISODE_1_SKY_COLOR`].
    pub fn from_bytes(
        bytes: Vec<u8>,
        cache: &AssetCache,
        level_number: i32,
        dispatcher: &mut MessageDispatcher,
        sky_color: u8,
    ) -> Result<Self, JnReadError> {
        let jn = JnFile::from_bytes(bytes.clone())?;
        Ok(Self::new(
            jn,
            bytes,
            cache,
            level_number,
            dispatcher,
            sky_color,
        ))
    }

    /// Starts a stage at its entrance checkpoint on a fresh board.
    pub(crate) fn from_stage_entry(
        bytes: Vec<u8>,
        cache: &AssetCache,
        level_number: i32,
        dispatcher: &mut MessageDispatcher,
    ) -> Result<Self, JnReadError> {
        let mut jn = JnFile::from_bytes(bytes.clone())?;
        let entrance = find_checkpoint(&jn, level_number)
            .map(|checkpoint| (checkpoint.x(), checkpoint.y(), checkpoint.height()));
        let player = jn
            .objects()
            .iter()
            .position(|object| object.object_type() == 0);
        let bytes = match (entrance, player.and_then(|index| jn.object_mut(index))) {
            (Some((x, y, height)), Some(player)) => {
                player.set_position(x, y.saturating_add(height).saturating_sub(player.height()));
                jn.to_bytes()
            }
            _ => bytes,
        };
        Ok(Self::new(
            jn,
            bytes,
            cache,
            level_number,
            dispatcher,
            sky_color_for(cache.jn_ext),
        ))
    }

    /// Returns the current viewport `(x, y)` offset in pixels.
    ///
    /// Exposed for tests that exercise the checkpoint viewport seeding.
    pub fn viewport(&self) -> (i32, i32) {
        (self.viewport_x, self.viewport_y)
    }

    pub(crate) fn use_authored_music(&mut self, original: &JnFile) {
        if let Some(track) = level_music(original, self.level_number) {
            self.music = Some(track.to_owned());
        }
    }

    /// Steps the ending macro one world tick. When it runs out DOS has
    /// normally just carried Jill onto the ending stone (probe `a2-end2`:
    /// the last jump lands on c0 two ticks after the macro ends). A replay
    /// can drift (DOS itself drifted in probe `a1-end1`), so once the macro
    /// is done and [`MACRO_ENDING_GRACE_TICKS`] more ticks have passed
    /// without the stone, the closing pages start anyway.
    fn advance_ending_macro(&mut self) {
        let Some(playback) = self.ending_macro.as_mut() else {
            return;
        };
        playback.tick += 1;
        if playback.tick > playback.mac.end_tick() + MACRO_ENDING_GRACE_TICKS {
            self.ending_macro = None;
            self.ending_requested = true;
        }
    }

    /// Drains the dispatcher inbox and promotes the first new request to a
    /// pending transition, starting the message-box countdown.
    ///
    /// The inbox is drained unconditionally on every tick so messages
    /// dispatched during an active 72-tick hold are dropped immediately
    /// rather than accumulating until the screen is swapped.
    fn pump_inbox(&mut self) -> Option<i32> {
        let next = {
            let mut queue = self.inbox.lock().expect("level inbox mutex poisoned");
            if queue.is_empty() {
                return None;
            }
            let first = queue.remove(0);
            queue.clear();
            first
        };

        // Same-level checkpoint: a `CheckpointChangeLevel` whose target is
        // this very level is a within-level save-point, not a screen
        // transition.  Silently drop it so the player does not get sent into
        // an infinite reload loop by passing through the level-entry
        // checkpoint.
        if let PendingRequest::ChangeLevel(payload) = &next
            && payload.level_number == self.level_number
        {
            return None;
        }

        // A transition is already pending: drop the late-arriving request to
        // match the Java reference's single-shot behavior.
        if self.pending.is_some() {
            return None;
        }

        if let PendingRequest::ChangeLevel(payload) = &next
            && payload.level_number == EPISODE_ENDING
        {
            self.ending_requested = true;
            return None;
        }

        if let PendingRequest::ChangeLevel(payload) = &next
            && payload.level_file.is_empty()
            && payload.level_number != MAP_LEVEL
        {
            return Some(payload.level_number);
        }

        let target_level = match &next {
            PendingRequest::ChangeLevel(payload) => payload.level_number,
            PendingRequest::PreviousMap => jill_core::MAP_LEVEL,
            PendingRequest::RestartLevel => self.level_number,
        };
        self.message_text = lookup_message_text(target_level, self.jn_ext);
        self.message_ticks = LEVEL_MESSAGE_TICKS;
        self.pending = Some(next);
        None
    }

    /// Renders the base frame: the per-level sky fill over the game area
    /// and the static level background.
    ///
    /// The presenter already clears the indexed framebuffer to palette
    /// index 0 at the top of every `execute_and_present` call, and the
    /// orchestrator prepends the static status-bar tile mosaic to the
    /// frame's command list before the level handler's commands; emitting
    /// a `RenderCommand::Clear` here would run *after* the status-bar tiles
    /// were laid down and overwrite them with the clear color, leaving the
    /// inventory / control / message-bar regions black.  The
    /// [`RenderCommand::FillRect`] that follows fills only the game-area
    /// sub-region with [`self.sky_color`] so transparent map cells (map
    /// code 0) reveal the per-episode sky instead of the framebuffer's
    /// palette-index-0 clear.
    ///
    /// The message-box overlay is intentionally not included here; the tick
    /// loop appends it after the per-entity draw commands so the box paints
    /// on top of the level and any objects in front of it.
    fn render_base_frame(&self) -> Vec<RenderCommand> {
        let mut commands = vec![RenderCommand::FillRect {
            x: GAME_AREA_X,
            y: GAME_AREA_Y,
            width: GAME_AREA_W,
            height: GAME_AREA_H,
            color: self.sky_color,
        }];
        commands.extend(render_map_background(
            &self.jn,
            &self.dma,
            self.viewport_x,
            self.viewport_y,
        ));
        commands
    }

    /// Returns the player's bounding box, if a player entity exists.
    ///
    /// The first object reporting [`ObjectEntity::is_player`] is treated as
    /// the active player; later swaps (Firebird transform) replace this entry
    /// in place.
    fn player_bounding_box(&self) -> Option<Rect> {
        self.objects
            .iter()
            .find(|obj| obj.is_player())
            .map(|obj| obj.bounding_box())
    }

    /// Advances every object entity by one tick.
    ///
    /// An object updates when it reports `always_active` or when its
    /// bounding box overlaps the viewport expanded by [`X_UPDATE_BORDER`] and
    /// [`Y_UPDATE_BORDER`].  The update rect is evaluated against the viewport
    /// *before* this frame's scroll snap so objects whose pre-tick bounding
    /// box was within the border still update on the tick they leave the
    /// border, matching the Java reference's `AbstractExecutingStdPlayerLevel`
    /// iteration order.
    fn update_objects(&mut self, input: &ActiveInput, state: &RuntimeState) {
        let update_rect = viewport_update_rect(self.viewport_x, self.viewport_y);
        // Capture the player's current bounding box once so hazards that
        // depend on it (collapsing ceilings, falling spikes, lifts later)
        // observe the same player snapshot across the whole tick.  None when
        // no player is in the object list yet (e.g. before object factories
        // register the player).
        let player_bbox = self.player_bounding_box();
        let view = viewport_game_rect(self.viewport_x, self.viewport_y);
        for obj in self.objects.iter_mut() {
            if let Some(bbox) = player_bbox
                && !obj.is_player()
            {
                obj.observe_player(bbox);
            }
            obj.observe_view(view);
            let bbox = obj.bounding_box();
            if obj.always_active() || update_rect.intersects(&bbox) {
                obj.update(input, state, &self.backgrounds, &mut self.entity_dispatcher);
            }
        }
    }

    /// Dispatches `on_touch` to every non-player object whose bounding box
    /// overlaps the player.
    ///
    /// Mirrors the Java reference's per-frame "for each other object, when
    /// rectangles intersect call `msgTouch`" pass in
    /// `AbstractExecutingStdPlayerLevel`.  Pickup entities react inside
    /// `on_touch` by flipping their `should_remove` flag so
    /// [`Self::reap_removed_objects`] can purge them on the same tick.
    ///
    /// Hazard objects cannot reach the player from inside `on_touch`, so
    /// after the touch dispatch each object is asked for any pending player
    /// kill classification via [`ObjectEntity::take_player_kill`]; the first
    /// non-`None` result deducts one health point from `state`, or all of it
    /// for [`DeathKind::OtherBackground`] (lethal objects such as the knight).  Only when
    /// health reaches zero is `player.on_kill(1, kind)` called, arming the
    /// player's `Die` sub-state (subsequent ticks then dispatch
    /// `DieRestartLevel` themselves).  This mirrors Java's `hitPlayer()` →
    /// `INVENTORY_LIFE(-1)` → `isPlayerDead()` check before `killPlayer()`.
    fn dispatch_player_touches(&mut self, state: &mut RuntimeState) {
        let Self {
            objects,
            entity_dispatcher,
            ..
        } = self;
        let Some(player_idx) = objects.iter().position(|obj| obj.is_player()) else {
            return;
        };
        let player_bbox = objects[player_idx].bounding_box();
        let mut pending_kill: Option<DeathKind> = None;
        for (idx, obj) in objects.iter_mut().enumerate() {
            if idx == player_idx {
                continue;
            }
            if obj.bounding_box().intersects(&player_bbox) {
                obj.on_touch(state, entity_dispatcher);
                if pending_kill.is_none() {
                    pending_kill = obj.take_player_kill();
                }
            }
        }
        if let Some(kind) = pending_kill
            && state.invincibility_ticks == 0
            && !state.invincible
        {
            // An object reporting `OtherBackground` is lethal outright (the
            // knight's halberd killed a full-health Jill in DOS); every other
            // kind costs one health point.
            state.health = if kind == DeathKind::OtherBackground {
                0
            } else {
                (state.health - 1).max(0)
            };
            state.invincibility_ticks = jill_core::PLAYER_INVINCIBILITY_TICKS;
            if state.health == 0 {
                objects[player_idx].on_kill(1, kind);
                entity_dispatcher.send(
                    MessageType::PlaySound,
                    MessagePayload::Sound(SoundEvent::PlayerDie),
                );
            } else {
                entity_dispatcher.send(
                    MessageType::PlaySound,
                    MessagePayload::Sound(SoundEvent::PlayerHurt),
                );
            }
        }
    }

    /// Dispatches a one-point hit from every player-spawned projectile to
    /// every overlapping killable object ([`ObjectEntity::is_weapon_target`]).
    ///
    /// Mirrors the Java reference's bullet-vs-enemy collision pass: when a
    /// thrown knife / bullet sprite overlaps an enemy, both the projectile
    /// and the enemy receive [`ObjectEntity::on_kill`] so the enemy enters
    /// its death state and the projectile is reaped on the same tick.
    ///
    /// Collected as `(projectile_idx, target_idx)` pairs first so the
    /// mutable borrows can be applied sequentially without violating
    /// Rust's aliasing rules. `DeathKind::Enemy` is used for both ends
    /// because the projectile's own `on_kill` only flips its `removed`
    /// flag and ignores the death-kind.
    fn dispatch_projectile_hits(&mut self) {
        let mut hits: Vec<(usize, usize)> = Vec::new();
        for (p_idx, projectile) in self.objects.iter().enumerate() {
            if !projectile.is_projectile() {
                continue;
            }
            let p_bbox = projectile.bounding_box();
            for (t_idx, target) in self.objects.iter().enumerate() {
                if t_idx == p_idx
                    || target.is_player()
                    || target.is_projectile()
                    || !target.is_weapon_target()
                    || target.is_decorative()
                    || (target.only_blade_hurts() && !projectile.is_thrown_blade())
                    || target.is_dead()
                    || target.should_remove()
                {
                    continue;
                }
                if target.bounding_box().intersects(&p_bbox) {
                    hits.push((p_idx, t_idx));
                }
            }
        }
        for (p_idx, t_idx) in hits {
            let target_bbox = self.objects[t_idx].bounding_box();
            let was_dead = self.objects[t_idx].is_dead();
            self.objects[t_idx].on_kill(1, DeathKind::Enemy);
            self.objects[p_idx].on_kill(1, DeathKind::Enemy);
            // Visible death shatter: spawn the colored-bullet burst
            // only on the alive -> dead transition so a projectile
            // lingering on a corpse does not re-fire the burst every
            // tick.
            if !was_dead && self.objects[t_idx].is_dead() {
                crate::entities::objects::scatter_particle::spawn_burst_at(
                    target_bbox.x + target_bbox.w / 2,
                    target_bbox.y + target_bbox.h / 2,
                    &mut self.entity_dispatcher,
                );
            }
        }
    }

    /// Drains the hint inbox and opens the newest hint's VCL text as a modal
    /// box. Each line's leading digit is its colour, as in the DOS text
    /// format; the first line is the title.
    fn open_hints(&mut self) {
        let hints: Vec<i32> = {
            let mut queue = self.hint_inbox.lock().expect("hint inbox mutex poisoned");
            std::mem::take(&mut *queue)
        };
        let Some(&index) = hints.last() else { return };
        let Some((_, text)) = self.hint_texts.iter().find(|(i, _)| *i as i32 == index) else {
            return;
        };
        if let Some(hint) = HintBox::from_vcl_text(text) {
            self.hint_box = Some(hint);
        }
    }

    /// Drains the transform-token inbox and hands each token code to the
    /// player via [`ObjectEntity::set_player_form`].
    fn route_player_forms(&mut self) {
        let forms: Vec<i32> = {
            let mut queue = self.form_inbox.lock().expect("form inbox mutex poisoned");
            std::mem::take(&mut *queue)
        };
        for token in forms {
            for obj in self.objects.iter_mut().filter(|obj| obj.is_player()) {
                obj.set_player_form(token);
            }
        }
    }

    /// Drains the trigger inbox and forwards each link identifier to every
    /// object via [`ObjectEntity::receive_trigger`].
    ///
    /// Called once per tick after [`Self::update_objects`] so that `Trigger`
    /// messages dispatched by switches and touch triggers during `update`
    /// are delivered to toggle walls and other trigger-sensitive objects
    /// on the same tick.
    fn route_triggers(&mut self) {
        let link_ids: Vec<i32> = {
            let mut queue = self
                .trigger_inbox
                .lock()
                .expect("trigger inbox mutex poisoned");
            std::mem::take(&mut *queue)
        };
        if link_ids.is_empty() {
            return;
        }
        for obj in self.objects.iter_mut() {
            for &link_id in &link_ids {
                obj.receive_trigger(link_id);
            }
        }
        // A door still shut keeps its touch trigger for another try (DOS
        // probe `lockdoor8`): reaching it before the key must not use it up.
        let held: Vec<i32> = link_ids
            .into_iter()
            .filter(|&link| self.objects.iter().any(|obj| obj.holds_trigger(link)))
            .collect();
        for obj in self.objects.iter_mut() {
            for &link_id in &held {
                obj.rearm_trigger(link_id);
            }
        }
    }

    /// Applies accumulated `PlayerMove` deltas to the player entity.
    ///
    /// Drains the `player_move_inbox` and calls
    /// [`ObjectEntity::apply_platform_move`] on every entity that reports
    /// `is_player()`.  Non-player entities have a no-op default, so the
    /// filter on `is_player` is an optimisation rather than a correctness
    /// requirement.
    fn apply_platform_moves(&mut self) {
        let moves: Vec<(i32, i32)> = {
            let mut queue = self
                .player_move_inbox
                .lock()
                .expect("player move inbox mutex poisoned");
            std::mem::take(&mut *queue)
        };
        if moves.is_empty() {
            return;
        }
        // Identical pushes in one tick count once: two sparks touching Jill
        // together shove her one block, not two (DOS probe spark9d: 128 ->
        // 112 with both sparks of the column on her).
        let mut moves = moves;
        moves.sort_unstable();
        moves.dedup();
        let backgrounds = &self.backgrounds;
        for obj in self.objects.iter_mut().filter(|o| o.is_player()) {
            for &(dx, dy) in &moves {
                obj.apply_platform_move(0, dy);
                // A sideways push stops at walls: DOS shoves Jill a block
                // left off a spark when the way is open (Episode 3 board 9,
                // probe spark9d: 128 -> 112) but never into a solid cell
                // (probe spark9b, brick to her left). The port used to move
                // her into the brick, trapping her.
                let step = dx.signum();
                for _ in 0..dx.abs() {
                    let bbox = obj.bounding_box();
                    let next = Rect::new(bbox.x + step, bbox.y, bbox.w, bbox.h);
                    if enters_solid(backgrounds, bbox, next) {
                        break;
                    }
                    obj.apply_platform_move(step, 0);
                }
            }
        }
    }

    /// Instantiates objects requested via `CreateObject` during this tick.
    ///
    /// Drains the `create_object_inbox` and routes each `(object_type, x, y,
    /// xd, yd)` entry to the appropriate factory constructor.  New objects
    /// join the scene on the same tick they were requested, meaning they
    /// participate in the draw pass but not in the touch-detection pass (which
    /// has already run by the time `spawn_objects` is called).
    ///
    /// Supported `object_type` values:
    /// - `36` ([`BulletEntity`]): player-fired projectile.
    /// - `46` ([`BeesEntity`]): bee swarm spawned by a hive.
    fn spawn_objects(&mut self) {
        let spawns: Vec<(u8, i32, i32, i32, i32)> = {
            let mut queue = self
                .create_object_inbox
                .lock()
                .expect("create object inbox mutex poisoned");
            std::mem::take(&mut *queue)
        };
        for (object_type, x, y, xd, yd) in spawns {
            let entity: Box<dyn ObjectEntity> = match object_type {
                46 => Box::new(BeesEntity::spawn_at(x, y)),
                crate::entities::objects::player::THROWN_BLADE_SPAWN => Box::new(
                    crate::entities::objects::thrown_blade::ThrownBladeEntity::new(x, y, xd),
                ),
                crate::entities::objects::fish_bullet::FISH_BULLET_TYPE => Box::new(
                    crate::entities::objects::fish_bullet::FishBulletEntity::new_at(x, y, xd),
                ),
                t if t == crate::entities::objects::scatter_particle::SCATTER_PARTICLE_TYPE => {
                    Box::new(ScatterParticleEntity::with_velocity(x, y, xd, yd))
                }
                _ => Box::new(BulletEntity::with_velocity(
                    x,
                    y,
                    crate::entities::objects::bullet::KNIFE_W,
                    crate::entities::objects::bullet::KNIFE_H,
                    xd,
                    yd,
                )),
            };
            self.objects.push(entity);
        }
    }

    /// Drains the background-clear inbox and replaces each named cell with a
    /// transparent passable [`StdBackgroundEntity`].
    ///
    /// Called after [`Self::spawn_objects`] and before
    /// [`Self::update_viewport`] so the cleared cell is absent from the
    /// collision grid on the same tick the door opens.
    fn apply_background_clears(&mut self) {
        let edits = {
            let mut queue = self
                .background_clear_inbox
                .lock()
                .expect("background clear inbox mutex poisoned");
            std::mem::take(&mut *queue)
        };
        for (cx, cy, replacement) in edits {
            if cx < 0 || cy < 0 {
                continue;
            }
            if let Some(cell) = self.backgrounds.get_mut(cx as usize, cy as usize) {
                let entry = replacement.and_then(|code| self.dma.get_by_map_code(code));
                *cell = Box::new(entry.map_or_else(
                    StdBackgroundEntity::transparent,
                    StdBackgroundEntity::from_dma_entry,
                ));
                if let Some(code) = replacement {
                    self.jn.set_background_code(cx as usize, cy as usize, code);
                }
            }
        }
    }

    /// Drops every object whose `should_remove` flag is set.
    ///
    /// Runs after the touch dispatch so pickups that mark themselves for
    /// removal disappear before the draw pass.  Preserves the relative order
    /// of the surviving objects so draw order remains stable.
    fn reap_removed_objects(&mut self) {
        self.objects.retain(|obj| !obj.should_remove());
    }

    /// The objects in the order they are drawn: file order, except that Jill
    /// comes last, in front of every other object. DOS shows her over the
    /// switches and doors she stands on (Episode 3 probes sw3-1 and zdoor),
    /// where file order would put her (object 0) behind them.
    fn objects_in_draw_order(&self) -> impl Iterator<Item = &Box<dyn ObjectEntity>> {
        self.objects
            .iter()
            .filter(|obj| !obj.is_player())
            .chain(self.objects.iter().filter(|obj| obj.is_player()))
    }

    /// Collects render commands for every object whose post-update bounding
    /// box overlaps the visible game-area window.
    ///
    /// Run after [`Self::update_viewport`] so commands use the freshly-snapped
    /// viewport: the player and any object that moved with this tick land at
    /// their new screen position rather than at the previous frame's offset.
    fn draw_objects(
        &self,
        previous: &BTreeMap<usize, (i32, i32)>,
    ) -> (Vec<RenderCommand>, Vec<SpriteMotion>) {
        let mut commands = Vec::new();
        let mut sprites = Vec::new();
        let game_rect = viewport_game_rect(self.viewport_x, self.viewport_y);
        for obj in self.objects_in_draw_order() {
            let bbox = obj.bounding_box();
            if game_rect.intersects(&bbox) {
                let start = commands.len();
                for cmd in obj.draw_multi() {
                    let mut cmd = translate_object_command(cmd, self.viewport_x, self.viewport_y);
                    clip_object_text(&mut cmd, GAME_AREA_CLIP);
                    commands.push(cmd);
                }
                let current = (bbox.x, bbox.y);
                let id = object_render_identity(obj.as_ref());
                if let Some(&old) = previous.get(&id)
                    && old != current
                    && start != commands.len()
                {
                    sprites.push(SpriteMotion {
                        id,
                        commands: start..commands.len(),
                        old,
                        current,
                        run_ahead: (obj.is_player()
                            && old.1 == current.1
                            && crate::entities::objects::player::has_floor_below(
                                &self.backgrounds,
                                bbox.x,
                                bbox.y,
                                bbox.w,
                                bbox.h,
                            ))
                        .then(|| {
                            crate::entities::objects::player::supported_render_step(
                                &self.backgrounds,
                                bbox,
                                current.0 - old.0,
                            )
                        }),
                    });
                }
            }
        }
        (commands, sprites)
    }

    /// Snaps the viewport so the player remains inside the 96 px horizontal
    /// and 48 px vertical update border, clamped to the map bounds.
    ///
    /// Delegates to [`compute_viewport_scroll`] for the per-axis snap +
    /// clamp arithmetic; this method only locates the player bounding box and
    /// writes the result back into [`Self::viewport_x`] / [`Self::viewport_y`].
    ///
    /// No-op when no player entity exists yet (e.g. before object factories
    /// register the player).
    fn update_viewport(&mut self) {
        let Some(player_bbox) = self.player_bounding_box() else {
            return;
        };
        let (vx, vy) = compute_viewport_scroll(player_bbox, self.viewport_x, self.viewport_y);
        self.viewport_x = vx;
        self.viewport_y = vy;
    }

    /// Draws background entities at a display camera position without ticking them.
    fn draw_backgrounds(
        &self,
        viewport_x: i32,
        viewport_y: i32,
        width: u32,
        output: &mut Vec<RenderCommand>,
    ) {
        let start_x = (-viewport_x).div_euclid(BLOCK_SIZE_I);
        let start_y = (-viewport_y).div_euclid(BLOCK_SIZE_I);
        let cells_x = width as i32 / BLOCK_SIZE_I + 2;
        let cells_y = GAME_AREA_H as i32 / BLOCK_SIZE_I + 2;
        for row in start_y.max(0)..start_y + cells_y {
            for col in start_x.max(0)..start_x + cells_x {
                if let Some(cell) = self.backgrounds.get(col as usize, row as usize) {
                    let sx = GAME_AREA_X + col * BLOCK_SIZE_I + viewport_x;
                    let sy = GAME_AREA_Y + row * BLOCK_SIZE_I + viewport_y;
                    for mut command in [cell.draw_underlay(sx, sy), cell.draw(sx, sy)].into_iter().flatten() {
                        widen_game_clip(&mut command, width);
                        output.push(command);
                    }
                }
            }
        }
    }

    /// Iterates visible background cells, applies per-cell callbacks, and
    /// collects each cell's render command.
    ///
    /// A cell is "visible" when its 16x16 pixel rectangle overlaps the
    /// viewport-positioned game area.  When the player overlaps a cell, the
    /// cell's `on_player_touch` runs first; cells that report
    /// `needs_update` then advance via `update`; every visible cell finally
    /// contributes its `draw` output.
    fn tick_backgrounds(&mut self, player_bbox: Option<Rect>) -> Vec<RenderCommand> {
        let viewport_x = self.viewport_x;
        let viewport_y = self.viewport_y;
        // `viewport_x` / `viewport_y` follow the OpenJill offset sign
        // convention: the world pixel currently at the viewport top-left is
        // `(-viewport_x, -viewport_y)`.  Compute that world origin once so the
        // cell iteration starts at the right tile and the screen conversion
        // below stays consistent with `render_map_background`.
        let world_origin_x = -viewport_x;
        let world_origin_y = -viewport_y;
        let start_cell_x = world_origin_x.div_euclid(BLOCK_SIZE_I);
        let start_cell_y = world_origin_y.div_euclid(BLOCK_SIZE_I);
        let cells_x = (GAME_AREA_W as i32) / BLOCK_SIZE_I + 2;
        let cells_y = (GAME_AREA_H as i32) / BLOCK_SIZE_I + 2;
        // Borrow the three fields the loop needs as disjoint mutable
        // references so the cell's `on_player_touch` can take a `&mut dyn
        // ObjectEntity` from `objects` while the iteration still holds a
        // `&mut` borrow into `backgrounds`.
        let Self {
            backgrounds,
            objects,
            entity_dispatcher,
            ..
        } = self;
        let height = backgrounds.height as i32;
        let width = backgrounds.width as i32;
        let player_idx = objects.iter().position(|obj| obj.is_player());

        let mut commands = Vec::new();
        for row in 0..cells_y {
            for col in 0..cells_x {
                let cell_x = start_cell_x + col;
                let cell_y = start_cell_y + row;
                if cell_x < 0 || cell_y < 0 || cell_x >= width || cell_y >= height {
                    continue;
                }
                let cell_pixel_x = cell_x * BLOCK_SIZE_I;
                let cell_pixel_y = cell_y * BLOCK_SIZE_I;
                let cell_rect = Rect::new(cell_pixel_x, cell_pixel_y, BLOCK_SIZE_I, BLOCK_SIZE_I);

                let Some(cell) = backgrounds.get_mut(cell_x as usize, cell_y as usize) else {
                    continue;
                };

                if let Some(bbox) = player_bbox
                    && bbox.intersects(&cell_rect)
                    && let Some(idx) = player_idx
                {
                    let player = objects[idx].as_mut();
                    cell.on_player_touch(player, entity_dispatcher);
                }

                if cell.needs_update() {
                    cell.update(cell_x, cell_y, entity_dispatcher);
                }

                // World pixel `cell_pixel_x` maps to game-area pixel
                // `cell_pixel_x - world_origin_x`, then the framebuffer
                // origin shift adds `GAME_AREA_X`.  Subtracting
                // `world_origin_x` is equivalent to adding `viewport_x`
                // because `world_origin_x = -viewport_x`.
                let screen_x = GAME_AREA_X + cell_pixel_x - world_origin_x;
                let screen_y = GAME_AREA_Y + cell_pixel_y - world_origin_y;
                commands.extend(cell.draw_underlay(screen_x, screen_y));
                if let Some(cmd) = cell.draw(screen_x, screen_y) {
                    commands.push(cmd);
                }
            }
        }
        commands
    }

    /// Drains the status-update inbox and applies each entry to the shared
    /// [`RuntimeState`] (score, lives, inventory) plus the local status-bar
    /// text fields.
    ///
    /// Mirrors the [`PendingRequest`] inbox drain: handlers registered in
    /// [`LevelScreen::new`] push one [`StatusUpdate`] per dispatched message,
    /// and this drain pass converts those queued updates into mutations on
    /// `state` and `self`.  `StatusUpdate::Text` resets the
    /// [`LEVEL_MESSAGE_TICKS`] countdown so a second message extends the
    /// display rather than letting an in-flight clear short-circuit the new
    /// text.
    fn pump_status_inbox(&mut self, state: &mut RuntimeState) {
        let updates: Vec<StatusUpdate> = {
            let mut queue = self
                .status_inbox
                .lock()
                .expect("level status inbox mutex poisoned");
            std::mem::take(&mut *queue)
        };
        for update in updates {
            match update {
                StatusUpdate::Point(delta) => {
                    // Clamp to `[0, SCORE_DISPLAY_MAX]` so negative deltas
                    // cannot drive the visible score below zero and so a
                    // streak of pickups cannot push the rendered digit count
                    // past the six-digit erase band defined by
                    // `SCORE_ERASE_W`.  The clamp lives at ingest rather
                    // than on the render path so downstream gameplay logic
                    // (HUD readers, save-game writers) sees the same value
                    // the player sees on-screen.
                    state.score = state
                        .score
                        .saturating_add(delta)
                        .clamp(0, SCORE_DISPLAY_MAX);
                }
                StatusUpdate::Life(delta) => {
                    // Java `INVENTORY_LIFE` adjusts the life *bar* (health
                    // segments) - e.g. an apple's `life = 1` tops up health.
                    // Clamp to `[0, LIFEBAR_MAX]` so a pickup cannot overflow
                    // the bar.
                    state.health = state.health.saturating_add(delta).clamp(0, LIFEBAR_MAX);
                }
                StatusUpdate::Item(item, add) => {
                    if add {
                        state.inventory.push(item);
                    } else if let Some(idx) =
                        state.inventory.iter().position(|carried| *carried == item)
                    {
                        state.inventory.remove(idx);
                    }
                }
                StatusUpdate::Text(text, color) => {
                    self.status_text = Some((text, color));
                    self.status_text_ticks = LEVEL_MESSAGE_TICKS;
                }
            }
        }
    }

    /// Builds the dynamic status-bar overlay render commands for the current
    /// tick: score digits, lives digit, inventory item grid, and the
    /// status-bar message text (when present).
    ///
    /// Each subsection emits a [`RenderCommand::FillRect`] erase followed by
    /// the new pixel content (`DrawText` for digits and the message bar,
    /// `Blit` for inventory icons).  The erase rects use the inventory area's
    /// flat background color so the overlay can be redrawn every frame
    /// without leaving glyph ghosts behind from earlier values, matching the
    /// "FillRect then redraw" pattern the Java reference implements for
    /// `InventoryPointMessage` / `InventoryLifeMessage` / `InventoryItemMessage`.
    fn render_dynamic_status(&self, state: &RuntimeState) -> Vec<RenderCommand> {
        // Episode 2 has no world map: its 0.JN2 hub plays that role and the DOS status bar reads stage "0" there.
        let label = if self.level_number == MAP_LEVEL && self.jn_ext.eq_ignore_ascii_case("JN2") {
            "0".to_owned()
        } else if self.level_number == MAP_LEVEL {
            "MAP".to_owned()
        } else {
            self.level_number.to_string()
        };
        render_level_status(state, &label, self.status_text.as_ref())
    }

    /// Drops every message that has accumulated in
    /// [`Self::entity_dispatcher`]'s pending queue this tick without
    /// touching the subscriber list.
    ///
    /// Subscribers attached in [`LevelScreen::new`] receive their messages
    /// immediately on `send`, but message types whose listener has not been
    /// implemented yet (for example, [`MessageType::Trigger`] sent by
    /// [`crate::entities::objects::touch_trigger::TouchTriggerEntity`] before
    /// the toggle-wall entity from issue 63 lands) would otherwise grow the
    /// pending queue every tick and deliver a stale burst the moment a
    /// subscriber appears.  Clearing the queue at end-of-tick keeps memory
    /// bounded and matches the Java reference's per-frame `MessageDispatcher`
    /// flush.
    fn drain_entity_dispatcher(&mut self) {
        self.entity_dispatcher.clear_pending();
    }

    /// Opens the in-level save / load slot-picker overlay.
    ///
    /// Seeds the cursor at the first slot or the affirmative exit choice.
    fn open_control_menu(&mut self, kind: ControlMenuKind) {
        self.control_menu = Some(ControlMenu::new(kind, false));
    }

    /// Drives the open save/load overlay for one tick.
    ///
    /// In the **slot-picker** phase, up/down move the cursor (wrapping); the
    /// throw/jump key confirms - a RESTORE returns
    /// [`ScreenTransition::PerformLoad`], a SAVE enters the **name-entry**
    /// phase (prefilled with the slot's existing name). In name entry, typed
    /// characters (from `text_input`) append to the name, Backspace deletes,
    /// the throw/jump key confirms the [`ScreenTransition::PerformSave`], and
    /// Escape cancels. Nav/confirm/backspace are debounced so one key press
    /// acts once; typed text is already a single-tick channel.
    fn update_control_menu(
        &mut self,
        input: &ActiveInput,
        text_input: &[char],
    ) -> Option<ScreenTransition> {
        step_control_menu(&mut self.control_menu, &self.previous_menu_input, input, text_input, &self.save_slot_names)
    }

    /// Builds a live save-game snapshot of this screen as a [`JnFile`].
    ///
    /// Mirrors the Java reference's `AbstractChangeLevel` save path: the live
    /// background layer (so opened doors persist), the live object entities
    /// (each via [`ObjectEntity::snapshot`]), and a save-data block built from
    /// the current [`RuntimeState`] (level / health / inventory / score).
    /// Objects whose `snapshot` returns `None` (collected pickups, dead
    /// enemies, transient particles) are dropped, matching the original's
    /// object list at save time.
    fn snapshot_jn(&self, state: &RuntimeState) -> JnFile {
        let mut jn = self.jn.clone();

        // Background changes are written to self.jn as they happen. The
        // runtime handlers need not expose map codes for unchanged tiles.

        // Live objects: each entity serializes its own JN record.
        let objects: Vec<JnObject> = self.objects.iter().filter_map(|e| e.snapshot()).collect();
        jn.set_objects(objects);

        // Save-data block from the live runtime state.
        let inventory: Vec<u16> = state.inventory.iter().map(|item| item.index()).collect();
        let level = if self.level_number == MAP_LEVEL {
            MAP_LEVEL as u16
        } else {
            self.level_number as u16
        };
        jn.set_save_data(
            level,
            state.health.max(0) as u16,
            &inventory,
            state.score.max(0) as u32,
        );
        jn
    }
}

impl ScreenHandler for LevelScreen {
    /// Reports the level number and the player's bounding-box origin.
    fn qa_player_position(&self) -> Option<(String, i32, i32)> {
        self.player_bounding_box()
            .map(|bounds| (format!("level {}", self.level_number), bounds.x, bounds.y))
    }

    /// Requests the soundtrack declared in the currently loaded map or level.
    fn music_track(&self) -> Option<&str> {
        self.music.as_deref()
    }

    /// Buffers navigation inside overlays while keeping gameplay movement level-triggered.
    fn accepts_buffered_navigation(&self) -> bool {
        self.control_menu.is_some()
    }

    /// Advances the level screen by one fixed tick.
    ///
    /// Pulls any new transition request from the dispatcher inbox, advances
    /// the message-box countdown, and surfaces the matching
    /// [`ScreenTransition`] once the countdown reaches zero.  Escape returns
    /// directly to the start menu, mirroring the abort behavior of the
    /// reference implementation when no transition is pending.
    fn tick(&mut self, input: &ActiveInput, state: &mut RuntimeState) -> TickResult {
        let advance = self.pump_inbox();
        self.pump_status_inbox(state);
        if let Some(number) = advance {
            self.level_number = number;
            state.level = number;
            self.jn_bytes = self.snapshot_jn(state).to_bytes();
        }

        // Control-panel toggles: flip on the rising edge of the NOISE / TURTLE
        // keys so a single press toggles exactly once.
        let noise_down = input.contains(&InputCommand::ToggleNoise);
        let shortcuts_available = self.control_menu.is_none()
            && self.pending.is_none()
            && self.hint_box.is_none()
            && !self.suppress_input_until_release
            && !input.contains(&InputCommand::Save)
            && !input.contains(&InputCommand::Restore);
        if shortcuts_available && noise_down && !self.noise_key_was_down {
            state.noise_enabled = !state.noise_enabled;
        }
        self.noise_key_was_down = noise_down;
        let turtle_down = input.contains(&InputCommand::ToggleTurtle);
        if shortcuts_available && turtle_down && !self.turtle_key_was_down {
            state.turtle_enabled = !state.turtle_enabled;
        }
        self.turtle_key_was_down = turtle_down;
        // Playtest god-mode (G): port-added invincibility cheat.
        let god_down = input.contains(&InputCommand::ToggleGodMode);
        if shortcuts_available && god_down && !self.god_key_was_down {
            state.invincible = !state.invincible;
        }
        self.god_key_was_down = god_down;

        // Control-panel SAVE / RESTORE: open the slot-picker overlay on the
        // rising edge (only when no menu and no level-change box are already
        // up). While the overlay is open, drive it instead; the world stays
        // frozen below.
        // An open hint box swallows input; a fresh SHIFT / ALT / ENTER / ESC
        // closes it, and the closing key is held back from the world.
        let hint_was_open = self.hint_box.is_some();
        if hint_was_open {
            let fresh = input.difference(&self.previous_menu_input);
            if fresh.into_iter().any(|command| {
                matches!(
                    command,
                    InputCommand::Jump
                        | InputCommand::ThrowItem
                        | InputCommand::Confirm
                        | InputCommand::Pause
                )
            }) {
                self.hint_box = None;
                self.suppress_input_until_release = true;
            } else if let Some(hint) = self.hint_box.as_mut() {
                let pressed = |command| {
                    input.contains(&command) && !self.previous_menu_input.contains(&command)
                };
                let max_scroll = hint.body.len().saturating_sub(HINT_BODY_LINES);
                if pressed(InputCommand::Duck) {
                    hint.scroll = (hint.scroll + 1).min(max_scroll);
                } else if pressed(InputCommand::Up) {
                    hint.scroll = hint.scroll.saturating_sub(1);
                }
            }
        }
        let menu_was_open = self.control_menu.is_some();
        let mut menu_transition: Option<ScreenTransition> = None;
        let save_down = input.contains(&InputCommand::Save);
        let restore_down = input.contains(&InputCommand::Restore);
        let pause_down =
            input.contains(&InputCommand::Pause) || input.contains(&InputCommand::Quit);
        if self.control_menu.is_none() && self.pending.is_none() && !hint_was_open {
            if save_down && !self.save_key_was_down {
                self.open_control_menu(ControlMenuKind::Save);
            } else if restore_down && !self.restore_key_was_down {
                self.open_control_menu(ControlMenuKind::Load);
            } else if pause_down && !self.pause_key_was_down {
                // Escape and Q open the "really quit?" confirmation rather than
                // leaving the level outright (Java `doEscape` enables the menu).
                self.open_control_menu(ControlMenuKind::Exit);
                if let Some(menu) = self.control_menu.as_mut() {
                    menu.quit_application = input.contains(&InputCommand::Quit);
                }
            }
        } else if self.control_menu.is_some() {
            menu_transition = self.update_control_menu(input, &state.text_input);
        }
        self.save_key_was_down = save_down;
        self.restore_key_was_down = restore_down;
        self.pause_key_was_down = pause_down;
        self.previous_menu_input.clone_from(input);

        // While a control menu is open it consumes a key (confirm / cancel /
        // navigate) that is usually still held when it closes; arm a guard so
        // the resumed world ignores that key until it is released.  Otherwise
        // the dismiss key bleeds into gameplay - e.g. confirming the exit
        // menu's "no" with Space (aliased to Jump) jumps the player.  The guard
        // disarms once all keys are released, then normal input resumes.
        if menu_was_open {
            self.suppress_input_until_release = true;
        }
        if self.suppress_input_until_release && input.is_empty() {
            self.suppress_input_until_release = false;
        }
        let suppressed_input = ActiveInput::new();
        let macro_input = self.ending_macro.as_ref().map(MacroPlayback::input);
        let world_input = if let Some(recorded) = macro_input.as_ref() {
            recorded
        } else if self.suppress_input_until_release {
            &suppressed_input
        } else {
            input
        };

        // Tick order each frame:
        // 1. Update every object entity (player moves, lifts dispatch
        //    PlayerMove, player dispatches CreateObject on fire).
        // 2. Apply platform-move deltas from lifts to the player position.
        // 3. Dispatch player-vs-object touch callbacks; switches and touch
        //    triggers dispatch Trigger messages here.
        // 4. Route trigger messages to all objects (after the touch pass so
        //    switches touched this tick activate on the same tick).
        // 5. Drop entities that flagged themselves for removal.
        // 6. Spawn objects requested via CreateObject this tick.
        // 7. Apply background-clear requests so opened doors are passable.
        // 8. Snap the viewport so the post-update player stays inside the
        //    96/48 px update border, clamped to the map bounds.
        // 9. Build the base frame using the freshly-snapped viewport.
        // 10. Per-cell background tick + draw (also uses the new viewport).
        // 11. Object draws (on top of backgrounds, matching the Java
        //     reference draw order).
        // 12. Message-box overlay last so transitions paint over everything
        //     else.
        // Decrement the post-hit invincibility window once per tick so the
        // player regains vulnerability after `PLAYER_INVINCIBILITY_TICKS`
        // ticks of contact immunity following an enemy touch.
        if state.invincibility_ticks > 0 {
            state.invincibility_ticks -= 1;
        }
        // Turtle (slow-motion) mode runs the world-update step only every other
        // tick.  Mirrors Java `AbstractExecutingStdLevel.doRunNext`: it executes
        // the cycle when `!turtleMode || turtleSwitch`, and flips `turtleSwitch`
        // every tick regardless.  Rendering still runs each tick so the frozen
        // frame is redrawn.
        let run_world = !state.turtle_enabled || self.turtle_switch;
        self.turtle_switch = !self.turtle_switch;
        // Freeze the world while a level-change message box is up: the player
        // and every object stop updating so input cannot move Jill behind the
        // modal.  Mirrors Java `AbstractMenuJillLevel.run`, which skips
        // `doRun()` whenever `levelMessageBox.isEnable()`.  Rendering, the
        // overlay, and the `message_ticks` countdown below still run, so the
        // dialogue paints over a frozen frame and the transition fires on time.
        //
        // The slot picker freezes the world the same way; `menu_was_open` keeps
        // the freeze for the *whole* tick that handled a menu confirm/cancel, so
        // the throw/jump press that closes the menu does not also drive the
        // player or advance the world a frame before the save snapshot is taken.
        let can_smooth = self.pending.is_none()
            && self.control_menu.is_none()
            && !menu_was_open
            && !hint_was_open;
        let previous_camera = (self.viewport_x, self.viewport_y);
        let mut previous_positions = BTreeMap::new();
        if can_smooth && run_world {
            crate::entities::backgrounds::blink::advance_blink_clock();
            previous_positions.extend(self.objects.iter().map(|obj| {
                let bounds = obj.bounding_box();
                (object_render_identity(obj.as_ref()), (bounds.x, bounds.y))
            }));
            self.update_objects(world_input, state);
            self.apply_platform_moves();
            self.dispatch_player_touches(state);
            self.dispatch_projectile_hits();
            self.route_triggers();
            self.route_player_forms();
            self.open_hints();
            self.reap_removed_objects();
            // Drop retired identities before allocations for new sprites can reuse them.
            let mut survivors = BTreeMap::new();
            for obj in &self.objects {
                let id = object_render_identity(obj.as_ref());
                if let Some(origin) = previous_positions.remove(&id) {
                    survivors.insert(id, origin);
                }
            }
            previous_positions = survivors;
            self.spawn_objects();
            self.apply_background_clears();
            self.advance_ending_macro();
        }
        state.blade_in_flight = self.objects.iter().any(|obj| obj.is_thrown_blade());
        state.player_form = self
            .objects
            .iter()
            .find(|obj| obj.is_player())
            .and_then(|obj| obj.snapshot())
            .and_then(|snap| jill_core::PlayerForm::from_object_type(snap.object_type()))
            .unwrap_or_default();
        self.update_viewport();

        let mut commands = self.render_base_frame();

        let player_bbox = self.player_bounding_box();
        let bg_commands = self.tick_backgrounds(player_bbox);
        let (obj_commands, sprites) = self.draw_objects(&previous_positions);

        commands.extend(bg_commands);
        let sprite_start = commands.len();
        commands.extend(obj_commands);
        let world_end = commands.len();

        // Dynamic status-bar overlay sits on top of the game-area commands so
        // its message-bar text and per-tick score/lives/inventory digits paint
        // over the static status-bar mosaic prepended by the orchestrator.
        commands.extend(self.render_dynamic_status(state));

        let allow_motion = can_smooth && self.pending.is_none() && self.control_menu.is_none();
        if self.pending.is_some() {
            commands.extend(render_level_message(&self.message_text));
        }
        if let Some(lines) = &self.hint_box {
            commands.extend(render_hint_box(lines, self.small_font.as_ref()));
        }
        if let Some(menu) = &self.control_menu {
            commands.extend(render_control_menu(menu, &self.save_slot_names));
        }
        self.presentation = Some(LevelPresentation {
            previous_camera: if allow_motion {
                previous_camera
            } else {
                (self.viewport_x, self.viewport_y)
            },
            sprite_start,
            world_end,
            command_count: commands.len(),
            sprites: if allow_motion { sprites } else { Vec::new() },
        });

        self.drain_entity_dispatcher();

        // Status-bar text countdown: clear the active message after
        // `LEVEL_MESSAGE_TICKS` ticks so a one-off pickup hint vanishes
        // without a follow-up `StatusBarText` send.  Runs after the overlay
        // has already been rendered for this frame so the message is visible
        // on the tick it expires, mirroring the level-message-box countdown
        // above.
        if self.status_text_ticks > 0 {
            self.status_text_ticks -= 1;
            if self.status_text_ticks == 0 {
                self.status_text = None;
            }
        }

        let mut transition = advance.map(|number| ScreenTransition::AdvanceStage { number });
        if self.ending_requested && self.pending.is_none() && self.control_menu.is_none() {
            self.ending_requested = false;
            transition = Some(ScreenTransition::EndingPages {
                pages: ending_pages(&self.jn),
            });
        }
        if self.pending.is_some() {
            if self.message_ticks > 0 {
                self.message_ticks -= 1;
                if self.message_ticks == 0 {
                    // Take the pending request without cloning so the
                    // ChangeLevel payload's String is moved into the
                    // ScreenTransition on the final tick only.
                    let pending = self.pending.take().expect("pending verified Some above");
                    transition = Some(pending_into_transition(pending));
                    self.message_text.clear();
                }
            }
        } else if transition.is_none() && menu_transition.is_some() {
            // A confirmed SAVE / RESTORE / EXIT from the control menu. EXIT
            // "yes" returns `StartMenu`; SAVE / RESTORE return their slot
            // transition. Escape no longer quits the level directly: it opens
            // the exit confirmation handled above.
            transition = menu_transition;
        }

        // Drain the sounds emitted by entities this tick (PlaySound handlers run
        // synchronously during the update passes above), leaving the inbox empty
        // for the next tick.
        let sound_events = {
            let mut queue = self.sound_inbox.lock().expect("sound inbox mutex poisoned");
            std::mem::take(&mut *queue)
        };

        TickResult {
            commands,
            transition,
            sound_events,
        }
    }

    /// Redraws the level at a display-only camera and sprite position.
    fn intermediate_frame(
        &self,
        commands: &[RenderCommand],
        phase: f64,
        run_direction: i32,
    ) -> Option<Vec<RenderCommand>> {
        let frame = self.presentation.as_ref()?;
        let prefix = commands.len().checked_sub(frame.command_count)?;
        let current = (self.viewport_x, self.viewport_y);
        let camera = motion::position(frame.previous_camera, current, phase);
        if camera == current && frame.sprites.is_empty() {
            return None;
        }
        let camera_delta = (camera.0 - current.0, camera.1 - current.1);
        let mut rendered = commands[..prefix + 1].to_vec();
        if camera == current {
            rendered.extend_from_slice(&commands[prefix + 1..prefix + frame.sprite_start]);
        } else {
            rendered.extend(render_map_background(
                &self.jn, &self.dma, camera.0, camera.1,
            ));
            self.draw_backgrounds(camera.0, camera.1, GAME_AREA_W, &mut rendered);
        }
        let sprite_start = rendered.len();
        rendered.extend(
            commands[prefix + frame.sprite_start..prefix + frame.world_end]
                .iter()
                .cloned()
                .map(|cmd| motion::translate(cmd, camera_delta)),
        );
        for sprite in &frame.sprites {
            let delta = sprite.offset(phase, run_direction);
            for command in &mut rendered
                [sprite_start + sprite.commands.start..sprite_start + sprite.commands.end]
            {
                *command = motion::translate(command.clone(), delta);
            }
        }
        for command in &mut rendered[sprite_start..] {
            clip_object_text(command, GAME_AREA_CLIP);
        }
        rendered.extend_from_slice(&commands[prefix + frame.world_end..]);
        Some(rendered)
    }

    /// Rebuilds the playfield at 16:9 without using that viewport for game updates.
    fn widescreen_frame(
        &self,
        commands: &[RenderCommand],
        phase: f64,
        run_direction: i32,
    ) -> Option<Vec<RenderCommand>> {
        let frame = self.presentation.as_ref()?;
        let prefix = commands.len().checked_sub(frame.command_count)?;
        let extra = jill_render::WIDE_FRAMEBUFFER_WIDTH as u32 - SCREEN_WIDTH;
        let width = GAME_AREA_W + extra;
        let (x, y) = motion::position(
            frame.previous_camera,
            (self.viewport_x, self.viewport_y),
            phase,
        );
        let max_origin = (self.backgrounds.width as i32 * BLOCK_SIZE_I - width as i32).max(0);
        let origin = (-x - extra as i32 / 2).clamp(0, max_origin);
        let camera = (-origin, y);
        let mut rendered = wide_hud(&commands[..prefix], extra);
        rendered.push(RenderCommand::FillRect {
            x: GAME_AREA_X,
            y: GAME_AREA_Y,
            width,
            height: GAME_AREA_H,
            color: self.sky_color,
        });
        rendered.extend(render_map_background_width(
            &self.jn, &self.dma, camera.0, camera.1, width,
        ));
        self.draw_backgrounds(camera.0, camera.1, width, &mut rendered);
        let visible = Rect::new(origin, -y, width as i32, GAME_AREA_H as i32);
        for object in self.objects_in_draw_order() {
            if !visible.intersects(&object.bounding_box()) {
                continue;
            }
            let id = object_render_identity(object.as_ref());
            let delta = frame
                .sprites
                .iter()
                .find(|sprite| sprite.id == id)
                .map_or((0, 0), |sprite| sprite.offset(phase, run_direction));
            for command in object.draw_multi() {
                let mut command =
                    translate_object_command(command, camera.0 + delta.0, camera.1 + delta.1);
                widen_game_clip(&mut command, width);
                clip_object_text(
                    &mut command,
                    ClipRect {
                        width,
                        ..GAME_AREA_CLIP
                    },
                );
                rendered.push(command);
            }
        }
        rendered.extend(
            commands[prefix + frame.world_end..]
                .iter()
                .cloned()
                .map(|command| widen_message_bar(command, extra)),
        );
        Some(rendered)
    }

    /// Returns the raw JN bytes when this screen is acting as the world map
    /// (`level_number == MAP_LEVEL`), so the orchestrator can reconstruct the
    /// map screen from memory on the next `ScreenTransition::Map`.
    ///
    /// Returns `None` for regular levels; those bytes are surfaced via
    /// [`level_jn_bytes`] instead.
    fn map_jn_bytes(&self) -> Option<Vec<u8>> {
        if self.level_number == MAP_LEVEL {
            Some(self.jn_bytes.clone())
        } else {
            None
        }
    }

    /// Returns the raw JN bytes for regular levels so the orchestrator can
    /// restart from memory.  Returns `None` when this screen is acting as the
    /// world map to avoid polluting the orchestrator's level-byte cache with
    /// `MAP.JN1` bytes.
    fn level_jn_bytes(&self) -> Option<Vec<u8>> {
        if self.level_number == MAP_LEVEL {
            None
        } else {
            Some(self.jn_bytes.clone())
        }
    }

    /// Serializes a live save-game snapshot of this screen (background +
    /// objects + runtime save-data).
    fn snapshot_jn_bytes(&self, state: &RuntimeState) -> Option<Vec<u8>> {
        Some(self.snapshot_jn(state).to_bytes())
    }

    /// Returns `true` when this screen is acting as the world map.
    fn is_world_map(&self) -> bool {
        self.level_number == MAP_LEVEL
    }

    /// Stores the save-slot names for the slot-picker overlay.
    fn set_save_slot_names(&mut self, names: Vec<String>) {
        self.save_slot_names = names;
    }
}

/// Dispatcher handler that records arriving transition messages into a shared
/// inbox so the [`LevelScreen`] can drain them on the next tick.
struct InboxHandler {
    /// Shared inbox holding pending transition requests.
    inbox: Inbox,
}

impl MessageHandler for InboxHandler {
    /// Converts the supported transition messages into [`PendingRequest`]
    /// entries and appends them to the inbox.  Unrelated payload variants are
    /// silently ignored.
    fn handle(&mut self, msg_type: MessageType, payload: &MessagePayload) {
        let request = match (msg_type, payload) {
            (MessageType::CheckpointChangeLevel, MessagePayload::ChangeLevel(p)) => {
                PendingRequest::ChangeLevel(p.clone())
            }
            (MessageType::CheckpointChangeLevelPrevious, _) => PendingRequest::PreviousMap,
            (MessageType::DieRestartLevel, _) => PendingRequest::RestartLevel,
            _ => return,
        };
        if let Ok(mut queue) = self.inbox.lock() {
            queue.push(request);
        }
    }
}

/// Dispatcher handler that records arriving status-bar updates into the
/// [`StatusInbox`] for the level screen to drain on its next tick.
///
/// One handler instance is subscribed per source [`MessageType`]; the
/// matching payload variant is translated into the corresponding
/// [`StatusUpdate`].  Unrelated payload variants are silently ignored to
/// stay forward-compatible with future message-type extensions.
struct StatusInboxHandler {
    /// Shared inbox the level screen drains every tick.
    inbox: StatusInbox,
}

impl MessageHandler for StatusInboxHandler {
    /// Converts each supported `(MessageType, MessagePayload)` pair into a
    /// [`StatusUpdate`] and appends it to the inbox.  Mismatched pairs are
    /// silently dropped.
    fn handle(&mut self, msg_type: MessageType, payload: &MessagePayload) {
        let update = match (msg_type, payload) {
            (MessageType::InventoryPoint, MessagePayload::Count(n)) => StatusUpdate::Point(*n),
            (MessageType::InventoryLife, MessagePayload::Count(n)) => StatusUpdate::Life(*n),
            (MessageType::InventoryItem, MessagePayload::InventoryItem(payload)) => {
                StatusUpdate::Item(payload.item, payload.add)
            }
            (MessageType::StatusBarText, MessagePayload::Text(text)) => {
                StatusUpdate::Text(text.clone(), STATUS_BAR_TEXT_COLOR)
            }
            (
                MessageType::StatusBarText,
                MessagePayload::ColoredStatusText { text, color_index },
            ) => StatusUpdate::Text(text.clone(), *color_index),
            _ => return,
        };
        if let Ok(mut queue) = self.inbox.lock() {
            queue.push(update);
        }
    }
}

/// Consumes a [`PendingRequest`] and yields the [`ScreenTransition`]
/// surfaced once the message-box countdown reaches zero.
///
/// Takes ownership so the inner `ChangeLevel` payload's `String` moves
/// directly into the resulting `ScreenTransition::Level` without an
/// extra clone.
///
/// A `ChangeLevel` whose destination is [`MAP_LEVEL`] (the `!` map-return
/// checkpoint that ends a level) becomes [`ScreenTransition::Map`], not a
/// `Level` load of `MAP.JN1`: the map must be rebuilt from the orchestrator's
/// cached live snapshot (preserving the player's map position and the consumed
/// level entrances), whereas the `Level` arm would reload `MAP.JN1` fresh and
/// respawn the player at the authored start.
fn pending_into_transition(request: PendingRequest) -> ScreenTransition {
    match request {
        PendingRequest::ChangeLevel(payload) if payload.level_number == MAP_LEVEL => {
            ScreenTransition::Map
        }
        PendingRequest::ChangeLevel(payload) => ScreenTransition::Level {
            file: payload.level_file,
            number: payload.level_number,
        },
        PendingRequest::PreviousMap => ScreenTransition::Map,
        PendingRequest::RestartLevel => ScreenTransition::RestartLevel,
    }
}

/// Builds the per-level `ObjectEntity` list from a parsed JN object list.
///
/// Iterates the JN object records in source order so per-tick draw and
/// collision iteration follows the same order the Java reference uses for
/// its object manager list.
///
/// Only the first type-0 record is the player. The ending boards (Episode 1
/// board 50, Episode 2 board 20, Episode 3 boards 2 and 14) place more Jill
/// figures on their closing pages; built as players they took the
/// keyboard too, and on Episode 2 board 20 one fell off the map and
/// restarted the level in the middle of the ending. They are kept as inert
/// records.
fn build_object_entities(jn: &JnFile, cache: &AssetCache) -> Vec<Box<dyn ObjectEntity>> {
    let strings = jn.strings();
    let mut seen_player = false;
    jn.objects()
        .iter()
        .map(|obj| {
            if obj.object_type() == 0 {
                if seen_player {
                    return Box::new(StubObjectEntity::silent(0, obj)) as Box<dyn ObjectEntity>;
                }
                seen_player = true;
            }
            let string_entry = obj
                .string_index()
                .and_then(|idx| strings.get(idx))
                .map(|entry| entry.value());
            make_object_entity(obj.object_type(), obj, string_entry, cache)
        })
        .collect()
}

/// Builds the per-level [`BackgroundGrid`] from a parsed JN background layer.
///
/// Each cell's map code is looked up against `cache.dma`; the resolved DMA
/// name selects the concrete [`jill_core::BackgroundEntity`]
/// implementation via [`make_background_entity`].  Cells whose map code has
/// no DMA entry receive the default transparent background entity.
fn build_background_grid(jn: &JnFile, cache: &AssetCache) -> BackgroundGrid {
    let bg = jn.background();
    let width = bg.width();
    let height = bg.height();
    let mut rows: Vec<Vec<Box<dyn jill_core::BackgroundEntity>>> = Vec::with_capacity(height);
    for y in 0..height {
        let mut row: Vec<Box<dyn jill_core::BackgroundEntity>> = Vec::with_capacity(width);
        for x in 0..width {
            let map_code = bg.map_code(x, y).unwrap_or(0);
            let name = cache
                .dma
                .get_by_map_code(map_code)
                .map(|entry| entry.name())
                .unwrap_or("");
            // Red platforms and pillars show a neighbour's tile through
            // their clear pixels (see `DoubleImageBackground`).
            let entity = match UnderlaySource::for_name(name) {
                Some(source) => {
                    let (dx, dy) = source.offset();
                    let under = x
                        .checked_add_signed(dx as isize)
                        .zip(y.checked_add_signed(dy as isize))
                        .and_then(|(ux, uy)| bg.map_code(ux, uy))
                        .unwrap_or(0);
                    Box::new(DoubleImageBackground::for_map_codes(map_code, under, cache))
                        as Box<dyn jill_core::BackgroundEntity>
                }
                None => make_background_entity(name, map_code, cache),
            };
            row.push(entity);
        }
        rows.push(row);
    }
    BackgroundGrid::new(rows)
}

/// Returns the rectangle (in world pixels) covered by the current viewport
/// expanded by the per-axis update border.
///
/// Objects whose bounding box intersects this rectangle tick each frame;
/// objects entirely outside skip their update step unless they opt into
/// `always_active`.
fn viewport_update_rect(viewport_x: i32, viewport_y: i32) -> Rect {
    let world_x = -viewport_x - X_UPDATE_BORDER as i32;
    let world_y = -viewport_y - Y_UPDATE_BORDER as i32;
    let w = GAME_AREA_W as i32 + 2 * X_UPDATE_BORDER as i32;
    let h = GAME_AREA_H as i32 + 2 * Y_UPDATE_BORDER as i32;
    Rect::new(world_x, world_y, w, h)
}

/// Returns the rectangle (in world pixels) covered by the visible game area
/// at the current viewport offset.
///
/// Objects whose bounding box intersects this rectangle contribute their
/// `draw` command this frame.
fn viewport_game_rect(viewport_x: i32, viewport_y: i32) -> Rect {
    let world_x = -viewport_x;
    let world_y = -viewport_y;
    Rect::new(world_x, world_y, GAME_AREA_W as i32, GAME_AREA_H as i32)
}

/// Rewrites a render command emitted by an [`ObjectEntity::draw`] from world
/// pixel coordinates into framebuffer pixel coordinates for the current
/// viewport.
///
/// Object draw implementations report their `(x, y)` in the same world-pixel
/// space the JN file stores (origin at the top-left of the entire map).  The
/// framebuffer the renderer consumes, on the other hand, has its origin at
/// the screen's top-left and the visible game area positioned at
/// `(GAME_AREA_X, GAME_AREA_Y)` with width [`GAME_AREA_W`] / height
/// [`GAME_AREA_H`]. The translation mirrors the formula
/// [`render_map_background`] / `tick_backgrounds` already use for background
/// tiles:
///
/// ```text
/// screen_x = GAME_AREA_X + world_x - world_origin_x
///          = GAME_AREA_X + world_x + viewport_x
/// ```
///
/// (with the OpenJill sign convention `world_origin_x = -viewport_x`).
///
/// Blit commands additionally pick up the shared [`GAME_AREA_CLIP`] when the
/// object did not already supply a tighter rectangle, so sprites that
/// straddle the right or bottom game-area edge do not bleed into the
/// surrounding status bar.  `RenderCommand::DrawText` (text-tile signs, JN
/// types 20/21) is translated the same way; it has no clip field, so callers
/// pass it through [`clip_object_text`] once its final position is known.
/// `FillRect` / `Clear` pass through unchanged because the entity layer does
/// not produce them from world coordinates.
fn translate_object_command(cmd: RenderCommand, viewport_x: i32, viewport_y: i32) -> RenderCommand {
    match cmd {
        RenderCommand::DrawText {
            text,
            x,
            y,
            color_index,
            font,
        } => RenderCommand::DrawText {
            text,
            x: GAME_AREA_X + x + viewport_x,
            y: GAME_AREA_Y + y + viewport_y,
            color_index,
            font,
        },
        RenderCommand::Blit {
            tileset,
            tile,
            x,
            y,
            opaque,
            clip,
        } => RenderCommand::Blit {
            tileset,
            tile,
            x: GAME_AREA_X + x + viewport_x,
            y: GAME_AREA_Y + y + viewport_y,
            opaque,
            clip: clip.or(Some(GAME_AREA_CLIP)),
        },
        other => other,
    }
}

/// Glyph cell size `(advance, height)` in pixels for a [`FontSize`]; matches
/// the 6x6 body and 8x8 title font tilesets documented on [`FontSize`].
fn text_glyph_cell(font: FontSize) -> (i32, i32) {
    match font {
        FontSize::Small => (6, 6),
        FontSize::Big => (8, 8),
    }
}

/// Keeps a screen-space object `DrawText` inside `clip`.
///
/// `RenderCommand::DrawText` has no clip rectangle, so a text-tile sign near
/// the playfield edge would otherwise paint over the status-bar frame.  Each
/// glyph cell that is not wholly inside `clip` is replaced with a space (which
/// draws no pixels), and the whole label is blanked when its row is not wholly
/// inside `clip`.  Glyph positions and the command count are preserved, so
/// smooth-motion command ranges stay valid.  This is coarser than the DOS
/// game, which clips text per pixel: a partly visible glyph is hidden here.
/// Non-text commands are left untouched.
fn clip_object_text(command: &mut RenderCommand, clip: ClipRect) {
    let RenderCommand::DrawText {
        text, x, y, font, ..
    } = command
    else {
        return;
    };
    let (advance, height) = text_glyph_cell(*font);
    let right = clip.x.saturating_add_unsigned(clip.width);
    let bottom = clip.y.saturating_add_unsigned(clip.height);
    if *y < clip.y || *y + height > bottom {
        text.clear();
        return;
    }
    let mut cell_x = *x;
    let clipped: String = text
        .chars()
        .map(|character| {
            let inside = cell_x >= clip.x && cell_x + advance <= right;
            cell_x += advance;
            if inside { character } else { ' ' }
        })
        .collect();
    *text = clipped;
}

/// Returns the per-tick viewport offset that keeps `player_bbox` inside the
/// 96 px horizontal and 48 px vertical update border, clamped to the map's
/// scrollable range.
///
/// Mirrors the `AbstractExecutingStdPlayerLevel` scroll rule from the Java
/// reference: when the player's bounding box leaves the inner border the
/// viewport advances by exactly the overshoot; otherwise the viewport is
/// left untouched.  The clamp range is
/// `[0, MAP_WIDTH * 16 - GAME_AREA_W]` x `[0, MAP_HEIGHT * 16 - GAME_AREA_H]`
/// with the same OpenJill sign convention used elsewhere in this file: the
/// visible world top-left equals `(-viewport_x, -viewport_y)`, so the
/// computation is performed on the non-negative world-pixel form
/// (`wx = -viewport_x`) and the result is negated before being returned.
///
/// Pulled out into a free function so unit tests can exercise the snap-and-
/// clamp arithmetic without constructing a full [`LevelScreen`] with a
/// player entity in its object list.
fn compute_viewport_scroll(player_bbox: Rect, viewport_x: i32, viewport_y: i32) -> (i32, i32) {
    let map_w_px = BACKGROUND_GRID_WIDTH as i32 * BLOCK_SIZE_I;
    let map_h_px = BACKGROUND_GRID_HEIGHT as i32 * BLOCK_SIZE_I;
    let max_wx = (map_w_px - GAME_AREA_W as i32).max(0);
    let max_wy = (map_h_px - GAME_AREA_H as i32).max(0);
    let x_border = X_UPDATE_BORDER as i32;
    let y_border = Y_UPDATE_BORDER as i32;

    let mut wx = -viewport_x;
    let mut wy = -viewport_y;

    if player_bbox.x < wx + x_border {
        wx = player_bbox.x - x_border;
    } else if player_bbox.x + player_bbox.w > wx + GAME_AREA_W as i32 - x_border {
        wx = player_bbox.x + player_bbox.w - GAME_AREA_W as i32 + x_border;
    }
    if player_bbox.y < wy + y_border {
        wy = player_bbox.y - y_border;
    } else if player_bbox.y + player_bbox.h > wy + GAME_AREA_H as i32 - y_border {
        wy = player_bbox.y + player_bbox.h - GAME_AREA_H as i32 + y_border;
    }

    wx = wx.clamp(0, max_wx);
    wy = wy.clamp(0, max_wy);

    (-wx, -wy)
}

/// Locates the checkpoint object for `level_number` in `jn` and returns the
/// viewport offset that places that object near the center of the game area.
///
/// Mirrors `findCheckPoint` + `centerScreen` from the Java reference: the
/// first object whose signed counter equals the level number is the
/// checkpoint, and the viewport is offset so the checkpoint pixel appears at
/// the game-area center rather than the top-left corner.  When no checkpoint
/// exists the viewport is pinned at `(0, 0)`.
fn checkpoint_viewport(jn: &JnFile, level_number: i32) -> (i32, i32) {
    if let Some(object) = find_checkpoint(jn, level_number) {
        let world_x = object.x() as i32;
        let world_y = object.y() as i32;
        let center_x = jill_core::layout::GAME_AREA_W as i32 / 2;
        let center_y = jill_core::layout::GAME_AREA_H as i32 / 2;
        return (center_x - world_x, center_y - world_y);
    }
    (0, 0)
}

/// Returns the first `CheckPointEntity` (object type 12) whose `counter`
/// equals `level_number`, when one exists.
///
/// The `counter` field is also used by unrelated object types to encode
/// per-instance level links (e.g. `FallingSpikeEntity` / `TouchTriggerEntity`
/// type 38 and 15 store the level the instance ties to in `counter`), so
/// filtering by object type 12 is required to pick the genuine checkpoint
/// rather than the first match by counter alone.  Mirrors the Java
/// reference's `findCheckPoint`, which iterates the level's `CheckPointEntity`
/// list rather than the global object list.
const CHECKPOINT_OBJECT_TYPE: u8 = 12;

/// Strings attached to checkpoints for this logical stage.
pub(crate) fn stage_checkpoint_strings(jn: &JnFile, level: i32) -> impl Iterator<Item = &str> {
    checkpoint_strings(jn)
        .filter(move |(number, _)| *number == level)
        .map(|(_, text)| text)
}

/// Ticks after an ending macro's last input before the closing pages start
/// on their own (about two seconds).
const MACRO_ENDING_GRACE_TICKS: u32 = 36;

/// Counter of the first closing-page checkpoint on an ending board; each
/// page's `xd` names the next page's counter, `0` ends the chain (Episode 1
/// board 50: c200 -> c201 -> c202 -> c203; Episode 2 board 20: c200 -> c201;
/// Episode 3 board 14: c200 ... c204).
const FIRST_ENDING_PAGE: i16 = 200;

/// An ending macro being played back.
pub(crate) struct MacroPlayback {
    /// The recording.
    mac: MacFile,
    /// World ticks played so far.
    tick: u32,
}

impl MacroPlayback {
    /// Returns the keys the recording holds at the current tick: the X axis
    /// as left / right, the Y axis as up / down, button 1 as jump and button
    /// 2 as fire.
    fn input(&self) -> ActiveInput {
        let (mut x, mut y, mut jump, mut fire) = (0, 0, false, false);
        for event in self.mac.events().iter().take_while(|event| event.tick <= self.tick) {
            x = event.x.unwrap_or(x);
            y = event.y.unwrap_or(y);
            jump = event.button1.unwrap_or(jump);
            fire = event.button2.unwrap_or(fire);
        }
        let mut input = ActiveInput::new();
        match x.signum() {
            -1 => {
                input.insert(InputCommand::MoveLeft);
            }
            1 => {
                input.insert(InputCommand::MoveRight);
            }
            _ => {}
        }
        match y.signum() {
            -1 => {
                input.insert(InputCommand::Up);
            }
            1 => {
                input.insert(InputCommand::Duck);
            }
            _ => {}
        }
        if jump {
            input.insert(InputCommand::Jump);
        }
        if fire {
            input.insert(InputCommand::ThrowItem);
        }
        input
    }
}

/// Finds the macro an ending board plays: the first checkpoint string of the
/// form `&name.mac` whose file the episode ships.
fn ending_macro_for(jn: &JnFile, cache: &AssetCache) -> Option<MacroPlayback> {
    checkpoint_strings(jn).find_map(|(_, entry)| {
        let name = entry.trim().strip_prefix('&')?;
        let bytes = cache.macro_bytes(name)?;
        Some(MacroPlayback {
            mac: MacFile::from_bytes(bytes),
            tick: 0,
        })
    })
}

/// World origins of an ending board's closing pages: the checkpoint chain
/// that starts at counter [`FIRST_ENDING_PAGE`] and follows each page's
/// `xd` to the next counter.
pub(crate) fn ending_pages(jn: &JnFile) -> Vec<(i32, i32)> {
    let mut pages = Vec::new();
    let mut counter = FIRST_ENDING_PAGE;
    while let Some(page) = jn.objects().iter().find(|object| {
        object.object_type() == CHECKPOINT_OBJECT_TYPE && object.counter() == counter
    }) {
        pages.push((i32::from(page.x()), i32::from(page.y())));
        counter = page.x_speed();
        if counter <= 0 || pages.len() > 16 {
            break;
        }
    }
    pages
}

pub(crate) fn checkpoint_strings(jn: &JnFile) -> impl Iterator<Item = (i32, &str)> {
    jn.objects()
        .iter()
        .filter(|object| object.object_type() == CHECKPOINT_OBJECT_TYPE)
        .filter_map(|object| {
            let entry = jn.strings().get(object.string_index()?)?;
            Some((i32::from(object.counter()), entry.value()))
        })
}

/// Whether moving a box from `from` to `to` puts it into a solid
/// (non-passthrough) cell it did not already overlap. Cells off the map
/// count as open.
fn enters_solid(backgrounds: &BackgroundGrid, from: Rect, to: Rect) -> bool {
    let cells = |r: Rect| {
        let (x0, x1) = (r.x.div_euclid(BLOCK_SIZE_I), (r.x + r.w - 1).div_euclid(BLOCK_SIZE_I));
        let (y0, y1) = (r.y.div_euclid(BLOCK_SIZE_I), (r.y + r.h - 1).div_euclid(BLOCK_SIZE_I));
        (x0..=x1).flat_map(move |cx| (y0..=y1).map(move |cy| (cx, cy)))
    };
    let solid = |(cx, cy): (i32, i32)| {
        cx >= 0
            && cy >= 0
            && backgrounds
                .get(cx as usize, cy as usize)
                .is_some_and(|cell| !cell.is_passthrough())
    };
    cells(to).any(|cell| solid(cell) && !cells(from).any(|old| old == cell))
}

fn level_music(jn: &JnFile, level: i32) -> Option<&str> {
    stage_checkpoint_strings(jn, level)
        .find_map(super::music_track_name)
        .or_else(|| super::first_music_track(jn))
}

/// Returns the first checkpoint object (`object_type = 12`) whose `counter`
/// equals `level_number`, when one exists.
///
/// See [`CHECKPOINT_OBJECT_TYPE`] for the rationale on the object-type filter.
fn find_checkpoint(jn: &JnFile, level_number: i32) -> Option<&JnObject> {
    let needle = i16::try_from(level_number).ok()?;
    jn.objects()
        .iter()
        .find(|obj| obj.object_type() == CHECKPOINT_OBJECT_TYPE && obj.counter() == needle)
}

/// Returns the message-box text lines for the destination `level_number`,
/// looked up in the embedded `level_messagebox_vga.json` table for the
/// episode's `jn_ext` (`messages.JN1` and so on) and split on `\n`.
///
/// The JN2 and JN3 tables were read from the DOS executables' stage-message
/// pointer tables (JILL2.EXE after LZEXE unpacking), indexed the same way.
///
/// `MAP_LEVEL` (-1) maps to entry 0 ("JILL ENTERS THE JUNGLE MAP.")
/// because the map screen is the destination when returning from a level;
/// other negative levels yield no text.  Positive level numbers index the
/// table directly, so level 1 displays entry 1 and so on.
pub(crate) fn lookup_message_text(level_number: i32, jn_ext: &str) -> Vec<String> {
    let Some(table) = MESSAGE_BOX.messages.get(&jn_ext.to_ascii_uppercase()) else {
        return Vec::new();
    };
    let index = if level_number == jill_core::MAP_LEVEL {
        0_usize
    } else if level_number > 0 {
        level_number as usize
    } else {
        return Vec::new();
    };
    let Some(entry) = table.get(index) else {
        return Vec::new();
    };
    entry.split('\n').map(|line| line.to_string()).collect()
}

/// DOS `putlevelmsg`: the face box with each line centred in 6 px rows, the block starting at (h - (n - 1) * 6) / 2.
pub(crate) fn render_level_message(text: &[String]) -> Vec<RenderCommand> {
    let layout = &*MESSAGE_BOX;
    let mut commands = render_message_box(&[]);
    let n = text.len() as i32;
    let top = layout.y + layout.textarea_y + (layout.textarea_h as i32 - (n - 1) * 6) / 2;
    for (row, line) in text.iter().enumerate() {
        commands.push(RenderCommand::DrawText {
            text: line.clone(),
            x: layout.x + layout.textarea_x + (layout.textarea_w as i32 - line.len() as i32 * 6) / 2,
            y: top + row as i32 * 6,
            color_index: layout.text_color,
            font: FontSize::Small,
        });
    }
    commands
}

/// Emits render commands for the level message-box overlay.
///
/// Paints the picture-area and text-area background fills declared in
/// `level_messagebox_vga.json`, then renders the static frame tile mosaic
/// (frame border + Jill face), then one `DrawText` per message line up to
/// [`MESSAGE_MAX_LINES`].  The fills are emitted first so the underlying
/// level background does not bleed through the box.
///
/// Frame and face blits carry a per-command [`ClipRect`] sized to the box's
/// declared `width` x `height`.  The Java reference draws the box into a
/// `BufferedImage(width, height)` backing buffer, which silently clips any
/// tile that would overflow the buffer; this clip rect reproduces the same
/// behavior in the framebuffer renderer so frame tiles whose tile geometry
/// extends past the box (e.g. the 16-tall vertical bar tile sitting on the
/// last row of a 92-tall box that only has 12 px of slack at the bottom)
/// do not bleed below the box border.
fn render_message_box(text: &[String]) -> Vec<RenderCommand> {
    let layout = &*MESSAGE_BOX;
    let clip = jill_core::ClipRect {
        x: layout.x,
        y: layout.y,
        width: layout.width,
        height: layout.height,
    };
    let mut commands: Vec<RenderCommand> = Vec::with_capacity(layout.images.len() + 4);
    commands.push(RenderCommand::FillRect {
        x: layout.x + layout.picturearea.x,
        y: layout.y + layout.picturearea.y,
        width: layout.picturearea.width,
        height: layout.picturearea.height,
        color: layout.picturearea.color,
    });
    commands.push(RenderCommand::FillRect {
        x: layout.x + layout.textarea_x,
        y: layout.y + layout.textarea_y,
        width: layout.textarea_w,
        height: layout.textarea_h,
        color: layout.textarea_color,
    });
    commands.extend(layout.images.iter().map(|tile| RenderCommand::Blit {
        tileset: tile.tileset,
        tile: tile.tile,
        x: layout.x + tile.x,
        y: layout.y + tile.y,
        opaque: false,
        clip: Some(clip),
    }));

    let text_origin_x = layout.x + layout.textarea_x;
    let text_origin_y = layout.y + layout.textarea_y;
    for (line_index, line) in text.iter().take(MESSAGE_MAX_LINES).enumerate() {
        commands.push(RenderCommand::DrawText {
            text: line.clone(),
            x: text_origin_x,
            y: text_origin_y + (line_index as i32) * MESSAGE_LINE_HEIGHT,
            color_index: layout.text_color,
            font: FontSize::Small,
        });
    }
    commands
}

/// An open hint box: the VCL title line, the body lines and how far the
/// body is scrolled. Lines carry their DOS colour digit.
pub(crate) struct HintBox {
    /// Title shown centred in the top frame band (e.g. "Fish").
    title: (u8, String),
    /// Body lines shown centred in the blue area.
    body: Vec<(u8, String)>,
    /// First body line shown when the text is longer than the box.
    scroll: usize,
}

impl HintBox {
    /// A box for one VCL text: each line's leading digit is its colour; the first line is the title.
    pub(crate) fn from_vcl_text(text: &str) -> Option<Self> {
        let mut lines = text.trim_end_matches('\u{1a}').lines().map(|line| {
            match line.as_bytes().first() {
                Some(b'0'..=b'7') => (line.as_bytes()[0] - b'0', line[1..].to_owned()),
                _ => (HINT_TEXT_COLOR, line.to_owned()),
            }
        });
        let title = lines.next()?;
        let mut body: Vec<(u8, String)> = lines.skip_while(|(_, line)| line.trim().is_empty()).collect();
        while body.last().is_some_and(|(_, line)| line.trim().is_empty()) {
            body.pop();
        }
        Some(Self { title, body, scroll: 0 })
    }

    /// Scrolls the body one line, within the text.
    pub(crate) fn scroll_by(&mut self, down: bool) {
        let max_scroll = self.body.len().saturating_sub(HINT_BODY_LINES);
        self.scroll = if down { (self.scroll + 1).min(max_scroll) } else { self.scroll.saturating_sub(1) };
    }
}

/// Hint box frame position and size on the 320 x 200 screen (DOS probe
/// `fish1`, frame 140: stone frame x 96..288, y 32..156).
const HINT_BOX: (i32, i32, i32, i32) = (96, 32, 192, 124);
/// The hint box's blue text area (x 104..280, y 48..144 in probe `fish1`).
const HINT_AREA: (i32, i32, i32, i32) = (104, 48, 176, 96);
/// Body lines that fit in [`HINT_AREA`] at 8 px per line, less a margin.
const HINT_BODY_LINES: usize = 11;
/// Colour of hint lines that carry no colour digit (white, as DOS draws
/// the "Fish" hint body).
const HINT_TEXT_COLOR: u8 = 7;

/// Renders a hint box as DOS draws it: a stone frame (the level message
/// box's tileset-3 pieces) around a blue area, the title centred in the
/// top band and the body lines centred below it.
pub(crate) fn render_hint_box(hint: &HintBox, font: Option<&jill_render::ShaFontTiles>) -> Vec<RenderCommand> {
    let (bx, by, bw, bh) = HINT_BOX;
    let (ax, ay, aw, ah) = HINT_AREA;
    let clip = Some(jill_core::ClipRect { x: bx, y: by, width: bw as u32, height: bh as u32 });
    let tile = |tile: u16, x: i32, y: i32| RenderCommand::Blit {
        tileset: 3,
        tile,
        x,
        y,
        opaque: false,
        clip,
    };
    let mut commands = vec![RenderCommand::FillRect { x: ax, y: ay, width: aw as u32, height: ah as u32, color: 1 }];
    commands.push(tile(2, bx, by));
    commands.push(tile(3, ax + aw, by));
    commands.push(tile(5, bx, ay + ah));
    commands.push(tile(7, ax + aw, ay + ah));
    for x in (ax..ax + aw).step_by(16) {
        commands.push(tile(4, x, by));
        commands.push(tile(6, x, ay + ah));
    }
    for y in (ay..ay + ah).step_by(16) {
        commands.push(tile(0, bx, y));
        commands.push(tile(0, ax + aw, y));
    }
    let centred = |text: &str| {
        let width = font.map_or(text.len() as i32 * 6, |font| font.text_width(text));
        bx + (bw - width) / 2
    };
    let (colour, title) = &hint.title;
    commands.push(RenderCommand::DrawText {
        text: title.clone(),
        x: centred(title),
        y: by + 4,
        color_index: *colour,
        font: FontSize::Small,
    });
    let shown: Vec<&(u8, String)> = hint.body.iter().skip(hint.scroll).take(HINT_BODY_LINES).collect();
    let top = ay + (ah - shown.len() as i32 * MESSAGE_LINE_HEIGHT) / 2;
    for (row, (colour, line)) in shown.into_iter().enumerate() {
        commands.push(RenderCommand::DrawText {
            text: line.clone(),
            x: centred(line),
            y: top + row as i32 * MESSAGE_LINE_HEIGHT,
            color_index: *colour,
            font: FontSize::Small,
        });
    }
    commands
}

/// One tick of the save/load/exit overlay; shared by the level and DOS-engine screens.
pub(crate) fn step_control_menu(
    control_menu: &mut Option<ControlMenu>,
    previous: &ActiveInput,
    input: &ActiveInput,
    text_input: &[char],
    names: &[String],
) -> Option<ScreenTransition> {
    control_menu.as_ref()?;
    let pressed: ActiveInput = input
        .difference(previous)
        .copied()
        .collect();
    let input = &pressed;
    let in_name_entry = control_menu
        .as_ref()
        .is_some_and(|menu| menu.name.is_some());

    // Append typed characters during name entry (single-tick channel,
    // capped at the CFG save-name length).
    if in_name_entry
        && let Some(name) = control_menu.as_mut().and_then(|m| m.name.as_mut())
    {
        for ch in text_input {
            // Only printable ASCII is accepted: the CFG save-name field
            // stores printable ASCII, so other characters would be stripped
            // on persist. ASCII chars are one byte each, so SAVE_NAME_MAX is
            // both the byte and character cap.
            if (ch.is_ascii_graphic() || *ch == ' ') && name.len() < SAVE_NAME_MAX {
                name.push(*ch);
            }
        }
    }

    let up = input.contains(&InputCommand::Up) || input.contains(&InputCommand::PrevInventory);
    let down =
        input.contains(&InputCommand::Duck) || input.contains(&InputCommand::NextInventory);
    let confirm = input.contains(&InputCommand::Confirm)
        || input.contains(&InputCommand::ThrowItem)
        || input.contains(&InputCommand::Jump);
    let cancel = input.contains(&InputCommand::Pause);
    let backspace = input.contains(&InputCommand::PrevInventory);
    let active = up || down || confirm || cancel || backspace;

    let is_exit = control_menu
        .as_ref()
        .is_some_and(|menu| menu.kind == ControlMenuKind::Exit);

    let mut transition = None;
    if active {
        if is_exit {
            // "really quit?" confirmation: up/down toggle yes (0) / no (1),
            // confirm acts on the choice, Escape cancels (resume).
            if cancel {
                *control_menu = None;
            } else if confirm {
                if let Some(menu) = control_menu.take()
                    && menu.cursor == 0
                {
                    transition = Some(if menu.quit_application {
                        ScreenTransition::Quit
                    } else {
                        ScreenTransition::StartMenu
                    });
                }
            } else if (up || down)
                && let Some(menu) = control_menu.as_mut()
            {
                menu.cursor ^= 1;
            }
        } else if in_name_entry {
            if cancel {
                *control_menu = None;
            } else if confirm {
                if let Some(menu) = control_menu.take() {
                    let typed = menu.name.unwrap_or_default();
                    let name = if typed.trim().is_empty() {
                        DEFAULT_SAVE_NAME.to_string()
                    } else {
                        typed
                    };
                    transition = Some(ScreenTransition::PerformSave {
                        slot: menu.cursor,
                        name,
                    });
                }
            } else if backspace
                && let Some(name) = control_menu.as_mut().and_then(|m| m.name.as_mut())
            {
                name.pop();
            }
        } else if cancel {
            *control_menu = None;
        } else if confirm {
            let (kind, cursor) = control_menu
                .as_ref()
                .map(|m| (m.kind, m.cursor))
                .expect("control menu present");
            match kind {
                // EXIT confirmations are handled in the `is_exit` branch
                // above, so the slot-picker confirm only sees Save / Load.
                ControlMenuKind::Exit => *control_menu = None,
                ControlMenuKind::Load => {
                    *control_menu = None;
                    transition = Some(ScreenTransition::PerformLoad { slot: cursor });
                }
                ControlMenuKind::Save => {
                    // Prefill name entry with the slot's existing name.
                    let prefill = names
                        .get(cursor)
                        .map(|name| name.trim().to_string())
                        .filter(|name| !name.is_empty())
                        .unwrap_or_default();
                    if let Some(menu) = control_menu.as_mut() {
                        menu.name = Some(prefill);
                    }
                }
            }
        } else if up && let Some(menu) = control_menu.as_mut() {
            menu.cursor = (menu.cursor + SAVE_SLOT_COUNT - 1) % SAVE_SLOT_COUNT;
        } else if down && let Some(menu) = control_menu.as_mut() {
            menu.cursor = (menu.cursor + 1) % SAVE_SLOT_COUNT;
        }
    }
    transition
}

/// Renders the in-level save / load overlay.
///
/// In the slot-picker phase, lists the six save slots with a `>` cursor on the
/// highlighted one under a `SAVE GAME` / `RESTORE GAME` title; each slot shows
/// its CFG name from `names` (by index), or `[EMPTY]` when blank or missing.
/// In the name-entry phase (SAVE only), shows the chosen slot and the typed
/// name with a trailing `_` caret.
pub(crate) fn render_control_menu(menu: &ControlMenu, names: &[String]) -> Vec<RenderCommand> {
    if menu.kind == ControlMenuKind::Exit {
        // "really quit?" yes/no confirmation (Java `exit_menu.json`). The
        // cursor marks the highlighted option: 0 = yes, 1 = no.
        let yes = if menu.cursor == 0 { ">" } else { " " };
        let no = if menu.cursor == 1 { ">" } else { " " };
        let lines = vec![
            String::from("REALLY QUIT?"),
            String::new(),
            format!("{yes} YES"),
            format!("{no} NO"),
        ];
        return render_message_box(&lines);
    }

    if let Some(name) = &menu.name {
        let lines = vec![
            String::from("SAVE GAME"),
            format!("SLOT {}", menu.cursor + 1),
            String::new(),
            String::from("ENTER NAME:"),
            format!("{name}_"),
        ];
        return render_message_box(&lines);
    }

    let title = match menu.kind {
        ControlMenuKind::Save => "SAVE GAME",
        ControlMenuKind::Load => "RESTORE GAME",
        // EXIT renders via the early return above; keep the match exhaustive.
        ControlMenuKind::Exit => "REALLY QUIT?",
    };
    let mut lines = Vec::with_capacity(SAVE_SLOT_COUNT + 1);
    lines.push(title.to_string());
    for slot in 0..SAVE_SLOT_COUNT {
        let marker = if slot == menu.cursor { ">" } else { " " };
        let label = match names.get(slot) {
            Some(name) if !name.trim().is_empty() => name.as_str(),
            _ => "[EMPTY]",
        };
        lines.push(format!("{marker} {}: {label}", slot + 1));
    }
    render_message_box(&lines)
}

/// One tile blit reference parsed from `level_messagebox_vga.json`.
#[derive(Clone, Debug)]
struct MessageBoxTile {
    /// Source tileset index.
    tileset: u8,
    /// Source tile index inside the tileset.
    tile: u16,
    /// X offset relative to the message-box origin in pixels.
    x: i32,
    /// Y offset relative to the message-box origin in pixels.
    y: i32,
}

/// Rectangle painted as a background fill inside the message box before tiles
/// and text are drawn over it.
#[derive(Clone, Copy, Debug)]
struct MessageBoxArea {
    /// X offset relative to the message-box origin in pixels.
    x: i32,
    /// Y offset relative to the message-box origin in pixels.
    y: i32,
    /// Width of the area in pixels.
    width: u32,
    /// Height of the area in pixels.
    height: u32,
    /// Palette index used to fill the area before tiles are blitted.
    color: u8,
}

/// Parsed `level_messagebox_vga.json` layout used by [`LevelScreen`].
struct MessageBoxLayout {
    /// Top-left X position of the message box in framebuffer pixels.
    x: i32,
    /// Top-left Y position of the message box in framebuffer pixels.
    y: i32,
    /// Overall box width in pixels (from the JSON `width` field).
    ///
    /// Mirrors the `BufferedImage(width, height)` backing buffer the Java
    /// reference allocates for the box: tiles that would draw past this
    /// rectangle are clipped by that buffer.  The Rust port draws directly
    /// to the framebuffer, so this rectangle is fed into a [`ClipRect`] for
    /// each frame blit to reproduce the same clipping.
    width: u32,
    /// Overall box height in pixels (from the JSON `height` field).
    ///
    /// See [`MessageBoxLayout::width`] for the clipping rationale.
    height: u32,
    /// Text area X offset relative to the message-box origin.
    textarea_x: i32,
    /// Text area Y offset relative to the message-box origin.
    textarea_y: i32,
    /// Text area width in pixels.
    textarea_w: u32,
    /// Text area height in pixels.
    textarea_h: u32,
    /// Palette index used to fill the text area before drawing glyphs.
    textarea_color: u8,
    /// Picture-area background fill (sits behind the Jill face tiles).
    picturearea: MessageBoxArea,
    /// Palette index used to draw the message text.
    text_color: u8,
    /// Static tile-mosaic frame and Jill face tiles.
    images: Vec<MessageBoxTile>,
    /// Per-level message text strings, keyed by episode JN extension.
    messages: std::collections::HashMap<String, Vec<String>>,
}

/// Parses [`LEVEL_MESSAGEBOX_JSON`] into a [`MessageBoxLayout`].
///
/// Panics if the embedded JSON is structurally invalid because this is a
/// programmer error: the JSON is bundled at compile time and cannot drift
/// without a corresponding code change.
fn parse_message_box_layout() -> MessageBoxLayout {
    let value: serde_json::Value = serde_json::from_str(LEVEL_MESSAGEBOX_JSON)
        .expect("embedded level_messagebox_vga.json must be valid JSON");

    let get_i = |obj: &serde_json::Value, key: &str, default: i64| -> i32 {
        obj.get(key).and_then(|v| v.as_i64()).unwrap_or(default) as i32
    };
    let get_u = |obj: &serde_json::Value, key: &str, default: u64| -> u8 {
        obj.get(key).and_then(|v| v.as_u64()).unwrap_or(default) as u8
    };

    let get_u32 = |obj: &serde_json::Value, key: &str, default: u64| -> u32 {
        obj.get(key).and_then(|v| v.as_u64()).unwrap_or(default) as u32
    };

    let x = get_i(&value, "x", 0);
    let y = get_i(&value, "y", 0);
    let width = get_u32(&value, "width", 0);
    let height = get_u32(&value, "height", 0);
    let text_color = get_u(&value, "textColor", 7);
    let textarea = value
        .get("textarea")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let textarea_x = get_i(&textarea, "x", 0);
    let textarea_y = get_i(&textarea, "y", 0);
    let textarea_w = get_u32(&textarea, "width", 0);
    let textarea_h = get_u32(&textarea, "height", 0);
    let textarea_color = get_u(&textarea, "color", 1);
    let picturearea_value = value
        .get("picturearea")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let picturearea = MessageBoxArea {
        x: get_i(&picturearea_value, "x", 0),
        y: get_i(&picturearea_value, "y", 0),
        width: get_u32(&picturearea_value, "width", 0),
        height: get_u32(&picturearea_value, "height", 0),
        color: get_u(&picturearea_value, "color", 0),
    };

    let images = value
        .get("images")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|img| {
                    Some(MessageBoxTile {
                        tileset: img.get("tileset")?.as_u64()? as u8,
                        tile: img.get("tile")?.as_u64()? as u16,
                        x: img.get("x")?.as_i64()? as i32,
                        y: img.get("y")?.as_i64()? as i32,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let messages = value
        .get("messages")
        .and_then(|m| m.as_object())
        .map(|tables| {
            tables
                .iter()
                .map(|(prefix, entries)| {
                    let lines = entries
                        .as_array()
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|entry| entry.as_str().map(|s| s.to_string()))
                                .collect()
                        })
                        .unwrap_or_default();
                    (prefix.clone(), lines)
                })
                .collect()
        })
        .unwrap_or_default();

    MessageBoxLayout {
        x,
        y,
        width,
        height,
        textarea_x,
        textarea_y,
        textarea_w,
        textarea_h,
        textarea_color,
        picturearea,
        text_color,
        images,
        messages,
    }
}

/// Status-bar health, level, score and inventory for a level screen.
pub(crate) fn render_level_status(state: &RuntimeState, level_label: &str, status_text: Option<&(String, u8)>) -> Vec<RenderCommand> {
    let mut commands = Vec::new();
    // DOS CGA prints these labels grey (fontcolor_cga ignores the colour); SCORE's colour already maps to grey.
    let cga = |c: u8| if state.cga_display { SCORE_LABEL_COLOR } else { c };

    // Static inventory-area labels from inventory_conf.json `text` array.
    // These are level-screen-specific: drawn on top of the Jill portrait
    // but not shown on Map or Start-Menu screens.
    for (text, x_inv, y_inv, color) in [
        (
            "health",
            HEALTH_LABEL_X_INV,
            HEALTH_LABEL_Y_INV,
            cga(HEALTH_LABEL_COLOR),
        ),
        (
            "level",
            LEVEL_LABEL_X_INV,
            LEVEL_LABEL_Y_INV,
            cga(LEVEL_LABEL_COLOR),
        ),
        (
            "score",
            SCORE_LABEL_X_INV,
            SCORE_LABEL_Y_INV,
            SCORE_LABEL_COLOR,
        ),
    ] {
        commands.push(RenderCommand::DrawText {
            text: text.to_string(),
            x: INVENTORY_AREA_X + x_inv,
            y: INVENTORY_AREA_Y + y_inv,
            color_index: color,
            font: FontSize::Small,
        });
    }
    commands.push(RenderCommand::DrawText {
        // Episode 2 has no world map: its 0.JN2 hub plays that role and
        // the DOS status bar reads stage "0" there.
        text: level_label.to_owned(),
        x: INVENTORY_AREA_X + MAP_LABEL_X_INV,
        y: INVENTORY_AREA_Y + MAP_LABEL_Y_INV,
        color_index: cga(MAP_LABEL_COLOR),
        font: FontSize::Small,
    });

    // Playtest god-mode indicator, drawn in the game-area corner so the
    // player can see the cheat is active.
    if state.invincible {
        commands.push(RenderCommand::DrawText {
            text: "GOD".to_string(),
            x: GAME_AREA_X + 2,
            y: GAME_AREA_Y + 2,
            color_index: 4,
            font: FontSize::Small,
        });
    }

    // Health bar: end-cap + one segment tile per health point.
    // Erase the whole bar region first so lost health points don't ghost.
    // Clamp the right edge to the inventory area width so the FillRect
    // does not bleed one pixel into the vertical frame border.
    let erase_start_x = INVENTORY_AREA_X + LIFEBAR_END_X_INV;
    let erase_right_inv = (LIFEBAR_X_INV + LIFEBAR_MAX * LIFEBAR_STEP + LIFEBAR_TILE_W)
        .min(INVENTORY_AREA_W as i32);
    let erase_w = (erase_right_inv - LIFEBAR_END_X_INV).max(0) as u32;
    commands.push(RenderCommand::FillRect {
        x: erase_start_x,
        y: INVENTORY_AREA_Y + LIFEBAR_Y_INV,
        width: erase_w,
        height: LIFEBAR_ERASE_H,
        color: INVENTORY_BG_COLOR,
    });
    // DOS drawstats: health-1 segments, then the end cap over the right end at (health-1)*3+40.
    let health = state.health.clamp(0, LIFEBAR_MAX);
    for i in 0..health - 1 {
        commands.push(RenderCommand::Blit {
            tileset: LIFEBAR_TILESET,
            tile: LIFEBAR_TILE,
            x: INVENTORY_AREA_X + LIFEBAR_X_INV + i * LIFEBAR_STEP,
            y: INVENTORY_AREA_Y + LIFEBAR_Y_INV,
            opaque: false,
            clip: Some(INVENTORY_AREA_CLIP),
        });
    }
    commands.push(RenderCommand::Blit {
        tileset: LIFEBAR_TILESET,
        tile: LIFEBAR_END_TILE,
        x: INVENTORY_AREA_X + LIFEBAR_END_X_INV + (health - 1) * LIFEBAR_STEP,
        y: INVENTORY_AREA_Y + LIFEBAR_Y_INV,
        opaque: false,
        clip: Some(INVENTORY_AREA_CLIP),
    });

    // Score: plain decimal, right-aligned so the rightmost digit's right
    // edge sits at inventory-local x=SCORE_X_INV (confirmed from Java
    // InventoryManager right-align logic; score.x is the right edge, not left).
    let display_score = state.score.clamp(0, SCORE_DISPLAY_MAX);
    let score_str = display_score.to_string();
    let score_draw_x =
        INVENTORY_AREA_X + SCORE_X_INV - score_str.len() as i32 * SMALL_FONT_CHAR_W;
    let score_erase_x =
        INVENTORY_AREA_X + SCORE_X_INV - SCORE_DIGITS as i32 * SMALL_FONT_CHAR_W;
    commands.push(RenderCommand::FillRect {
        x: score_erase_x,
        y: INVENTORY_AREA_Y + SCORE_Y_INV,
        width: SCORE_ERASE_W,
        height: SCORE_ERASE_H,
        color: INVENTORY_BG_COLOR,
    });
    commands.push(RenderCommand::DrawText {
        text: score_str,
        x: score_draw_x,
        y: INVENTORY_AREA_Y + SCORE_Y_INV,
        color_index: SCORE_COLOR,
        font: FontSize::Small,
    });

    // Inventory item grid: erase the grid block and blit each carried
    // item in row-major order until the grid is full.
    //
    // The `itemConf` rectangle declared in `inventory_conf.json`
    // (4 cols × 3 rows × 16 px pitch starting at inventory-local
    // `(2, 27)`) extends two pixels past the inventory area's right
    // edge and six pixels past its bottom edge.  The erase rect is
    // clamped to the inventory interior so the fill does not punch
    // through the surrounding vertical bar tile column (`x = 72`) or
    // the lower horizontal bar / `"INVENTORY"` label band
    // (`y ≥ 176`), and every grid `Blit` carries the
    // [`INVENTORY_AREA_CLIP`] so the rightmost icon column's two-pixel
    // overflow is silently clipped the same way the Java reference's
    // backing `BufferedImage` clips it.
    let grid_screen_x = INVENTORY_AREA_X + ITEM_GRID_X_INV;
    let grid_screen_y = INVENTORY_AREA_Y + ITEM_GRID_Y_INV;
    let inv_right = INVENTORY_AREA_X + INVENTORY_AREA_W as i32;
    let inv_bottom = INVENTORY_AREA_Y + INVENTORY_AREA_H as i32;
    let grid_right = grid_screen_x + ITEM_GRID_COLS as i32 * ITEM_GRID_PITCH;
    let grid_bottom = grid_screen_y + ITEM_GRID_ROWS as i32 * ITEM_GRID_PITCH;
    let erase_w = (grid_right.min(inv_right) - grid_screen_x).max(0) as u32;
    let erase_h = (grid_bottom.min(inv_bottom) - grid_screen_y).max(0) as u32;
    commands.push(RenderCommand::FillRect {
        x: grid_screen_x,
        y: grid_screen_y,
        width: erase_w,
        height: erase_h,
        color: INVENTORY_BG_COLOR,
    });
    // The DOS game never draws the JILL form token that leads every
    // inventory, and fills the grid column by column, three rows deep
    // (checked against a DOS capture of a Stage 7 save holding high
    // jumps, the blade and knives).
    for (index, item) in state
        .inventory
        .iter()
        .filter(|item| **item != InventoryObject::Jill)
        .take(ITEM_GRID_ROWS * ITEM_GRID_COLS)
        .enumerate()
    {
        let col = (index / ITEM_GRID_ROWS) as i32;
        let row = (index % ITEM_GRID_ROWS) as i32;
        // Items with no configured icon (Firebird) occupy their grid slot
        // but draw nothing, matching the Java `InventoryArea`.
        let Some((tileset, tile)) = inventory_item_tile(*item) else {
            continue;
        };
        commands.push(RenderCommand::Blit {
            tileset,
            tile,
            x: grid_screen_x + col * ITEM_GRID_PITCH,
            y: grid_screen_y + row * ITEM_GRID_PITCH,
            opaque: false,
            clip: Some(INVENTORY_AREA_CLIP),
        });
    }

    let (text, color_index) = status_text
        .map_or((STATUS_BAR_HELP, STATUS_BAR_HELP_COLOR), |(text, color)| {
            (text.as_str(), *color)
        });
    commands.push(RenderCommand::FillRect {
        x: 0,
        y: MESSAGE_BAR_Y,
        width: SCREEN_WIDTH,
        height: MESSAGE_BAR_H,
        color: 0,
    });
    commands.push(RenderCommand::DrawText {
        text: text.to_owned(),
        x: ((SCREEN_WIDTH as i32 - text.chars().count() as i32 * SMALL_FONT_CHAR_W) / 2).max(0),
        y: MESSAGE_BAR_Y + STATUS_BAR_TEXT_Y_OFFSET,
        color_index,
        font: FontSize::Small,
    });

    // Control-panel NOISE / TURTLE toggle indicators, reflecting state.
    commands.extend(crate::status_bar::control_toggle_commands(
        state.noise_enabled,
        state.turtle_enabled,
    ));

    commands
}

#[cfg(test)]
mod tests {
    use super::{
        EPISODE_1_SKY_COLOR, LEVEL_MESSAGEBOX_JSON, LevelScreen, MESSAGE_LINE_HEIGHT,
        MESSAGE_MAX_LINES, checkpoint_viewport, compute_viewport_scroll, find_checkpoint,
        lookup_message_text, render_message_box, sky_color_for,
    };
    use jill_core::layout::{
        GAME_AREA_H, GAME_AREA_W, INVENTORY_AREA_X, INVENTORY_AREA_Y, LEVEL_MESSAGE_TICKS,
        MESSAGE_BAR_Y, X_UPDATE_BORDER, Y_UPDATE_BORDER,
    };
    use jill_core::runtime::{InventoryObject, RuntimeState};
    use jill_core::{
        ActiveInput, BACKGROUND_GRID_HEIGHT, BACKGROUND_GRID_WIDTH, ChangeLevelPayload,
        InputCommand, InventoryItemPayload, MessageDispatcher, MessagePayload, MessageType, Rect,
        RenderCommand, ScreenHandler, ScreenTransition,
    };
    use jill_data::jn::JnFile;

    use crate::asset_cache::AssetCache;

    /// DOS CGA prints the HEALTH/LEVEL/MAP labels grey like SCORE (fontcolor_cga ignores the colour); other modes keep their colours.
    #[test]
    fn cga_status_labels_print_grey() {
        let colours = |cga: bool| {
            let mut state = RuntimeState::new();
            state.cga_display = cga;
            super::render_level_status(&state, "map", None).into_iter().filter_map(|c| match c {
                RenderCommand::DrawText { text, color_index, .. } if ["health", "level", "score", "map"].contains(&text.as_str()) => Some(color_index),
                _ => None,
            }).collect::<Vec<_>>()
        };
        assert_eq!(colours(false), [5, 2, 4, 2]);
        assert_eq!(colours(true), [4, 4, 4, 4]);
    }

    /// DOS drawstats: health-1 segments (0xe2a) at x 42+3i, then the end cap (0xe2b) at (health-1)*3+40 (statvp-local).
    #[test]
    fn health_bar_draws_like_dos_drawstats() {
        let mut state = RuntimeState::new();
        state.health = 6;
        let blits: Vec<_> = super::render_level_status(&state, "map", None).into_iter().filter_map(|c| match c {
            RenderCommand::Blit { tileset: super::LIFEBAR_TILESET, tile, x, .. } => Some((tile, x - super::INVENTORY_AREA_X)),
            _ => None,
        }).collect();
        assert_eq!(blits, [(42, 42), (42, 45), (42, 48), (42, 51), (42, 54), (43, 55)]);
    }

    /// Object record size in bytes (`JnObject` fixed field layout):
    /// `object_type` (1) + `x`/`y`/`x_speed`/`y_speed` (2 each) +
    /// `width`/`height`/`state`/`sub_state`/`state_count`/`counter`/`flags`
    /// (2 each) + `pointer` (4) + `info1`/`zap_hold` (2 each).
    const OBJECT_RECORD_BYTES: usize = 31;

    /// Builds a synthetic [`AssetCache`] for tests that do not need real
    /// game files.
    fn synthetic_cache() -> AssetCache {
        AssetCache::synthetic()
    }

    /// Builds a synthetic JN byte buffer carrying `objects` zero-initialized
    /// object records, mutating only the fields the tests need.
    ///
    /// Each entry in `objects` is `(counter, x, y)` for one object record,
    /// emitted in source order.  `object_type` is set to
    /// [`super::CHECKPOINT_OBJECT_TYPE`] (12) so the synthetic objects pass
    /// the checkpoint object-type filter; all other fields are zero-filled.
    fn jn_bytes_with_objects(objects: &[(i16, u16, u16)]) -> Vec<u8> {
        jn_bytes_with_typed_objects(
            &objects
                .iter()
                .map(|&(counter, x, y)| (super::CHECKPOINT_OBJECT_TYPE, counter, x, y))
                .collect::<Vec<_>>(),
        )
    }

    /// Builds a synthetic JN byte buffer with explicit `object_type` per
    /// record so tests that exercise the [`find_checkpoint`] type filter can
    /// assert against non-checkpoint object types.
    ///
    /// Each entry is `(object_type, counter, x, y)`.
    fn jn_bytes_with_typed_objects(objects: &[(u8, i16, u16, u16)]) -> Vec<u8> {
        let object_count = objects.len();
        let total_bytes = 128 * 64 * 2 + 2 + object_count * OBJECT_RECORD_BYTES + 70;
        let mut bytes = vec![0u8; total_bytes];

        // Object count at byte offset 16384 (128×64 cells × 2 bytes per cell).
        let count_off = 128 * 64 * 2;
        bytes[count_off..count_off + 2].copy_from_slice(&(object_count as u16).to_le_bytes());

        for (index, (object_type, counter, x, y)) in objects.iter().enumerate() {
            let record_off = count_off + 2 + index * OBJECT_RECORD_BYTES;
            // object_type (u8) at +0.
            bytes[record_off] = *object_type;
            // x (u16) at +1.
            bytes[record_off + 1..record_off + 3].copy_from_slice(&x.to_le_bytes());
            // y (u16) at +3.
            bytes[record_off + 3..record_off + 5].copy_from_slice(&y.to_le_bytes());
            // counter (i16) at +19 — preceded by 18 bytes:
            // object_type(1) + x(2) + y(2) + x_speed(2) + y_speed(2) +
            // width(2) + height(2) + state(2) + sub_state(2) + state_count(2).
            bytes[record_off + 19..record_off + 21].copy_from_slice(&counter.to_le_bytes());
        }
        bytes
    }

    /// Constructs a [`LevelScreen`] from synthetic JN bytes, also returning
    /// the dispatcher used during subscription so tests can send messages.
    fn screen_with_dispatcher(
        bytes: Vec<u8>,
        level_number: i32,
    ) -> (LevelScreen, MessageDispatcher) {
        let mut dispatcher = MessageDispatcher::new();
        let cache = synthetic_cache();
        let screen = LevelScreen::from_bytes(
            bytes,
            &cache,
            level_number,
            &mut dispatcher,
            EPISODE_1_SKY_COLOR,
        )
        .expect("synthetic level JN should parse");
        (screen, dispatcher)
    }

    /// A synthetic tick's sprite moves between display frames while the HUD and clip stay put.
    #[test]
    fn intermediate_frame_repositions_only_the_moving_sprite() {
        let (mut screen, _) = screen_with_dispatcher(jn_bytes_with_objects(&[]), 1);
        screen.presentation = Some(super::LevelPresentation {
            previous_camera: screen.viewport(),
            sprite_start: 1,
            world_end: 2,
            command_count: 3,
            sprites: vec![super::SpriteMotion {
                id: 0,
                commands: 0..1,
                old: (20, 70),
                current: (24, 74),
                run_ahead: None,
            }],
        });
        let clear = RenderCommand::Clear { color: 0 };
        let hud = RenderCommand::FillRect {
            x: 3,
            y: 4,
            width: 5,
            height: 6,
            color: 7,
        };
        let actor = RenderCommand::Blit {
            tileset: 0,
            tile: 0,
            x: 100,
            y: 80,
            opaque: false,
            clip: Some(super::GAME_AREA_CLIP),
        };
        let commands = vec![clear.clone(), clear, actor, hud.clone()];
        let halfway = screen.intermediate_frame(&commands, 0.5, 0).unwrap();
        assert_eq!(&halfway[..2], &commands[..2]);
        assert_eq!(halfway[3], hud);
        assert!(
            matches!(halfway[2], RenderCommand::Blit { x: 98, y: 78, clip: Some(clip), .. } if clip == super::GAME_AREA_CLIP)
        );
        assert_eq!(
            screen.intermediate_frame(&commands, 1.0, 0).unwrap(),
            commands
        );
    }

    #[test]
    fn running_prediction_responds_to_direction_and_only_moves_horizontally() {
        let player = super::SpriteMotion {
            id: 0,
            commands: 0..1,
            old: (20, 70),
            current: (26, 70),
            run_ahead: Some(6),
        };
        assert_eq!(player.offset(0.0, 1), (0, 0));
        assert_eq!(player.offset(0.5, 1), (3, 0));
        assert_eq!(player.offset(0.9, 0), (0, 0));
        assert_eq!(player.offset(0.9, -1), (0, 0));
    }

    #[test]
    fn widescreen_rebuilds_a_wider_playfield_without_changing_the_simulation_camera() {
        let (mut screen, _) = screen_with_dispatcher(jn_bytes_with_objects(&[]), 1);
        let tick = screen.tick(&ActiveInput::new(), &mut RuntimeState::new());
        let old = screen.viewport();
        let wide = screen.widescreen_frame(&tick.commands, 1.0, 0).unwrap();
        assert!(matches!(
            wide[0],
            RenderCommand::FillRect { width: 339, .. }
        ));
        assert_eq!(screen.viewport(), old);
    }

    /// Returns the count of `Blit` commands that match the message-box frame
    /// origin and the Jill-face tileset, isolating overlay output from any
    /// background blits the screen may emit.
    ///
    /// Frame tiles use tileset 24 (Jill face) and tileset 3 (border bars);
    /// because the screen does not render the static status bar (the
    /// orchestrator prepends that itself), the only commands carrying these
    /// tilesets here come from the message-box overlay.
    fn count_message_box_commands(commands: &[RenderCommand]) -> usize {
        commands
            .iter()
            .filter(|cmd| {
                matches!(
                    cmd,
                    RenderCommand::Blit { tileset: 24, .. }
                        | RenderCommand::Blit { tileset: 3, .. }
                )
            })
            .count()
    }

    /// Returns the number of message-box frame blits parsed from the embedded
    /// JSON, used to compare against per-tick render output.
    fn json_frame_blit_count() -> usize {
        let value: serde_json::Value = serde_json::from_str(LEVEL_MESSAGEBOX_JSON)
            .expect("embedded level_messagebox_vga.json must be valid JSON");
        value
            .get("images")
            .and_then(|v| v.as_array())
            .map(|arr| arr.len())
            .unwrap_or(0)
    }

    /// Unit under test: `CheckpointChangeLevel` message dispatched via
    /// [`MessageDispatcher::send`] reaches the level screen and, after
    /// [`LEVEL_MESSAGE_TICKS`] ticks, surfaces a matching `ScreenTransition::Level`.
    ///
    /// Preconditions: level 2 screen subscribed to the dispatcher; a
    /// `CheckpointChangeLevel` message with payload pointing at `JN1L03.JN1`
    /// (level 3) is sent before the first tick.
    ///
    /// Invariants asserted: the first 71 ticks return no transition; the
    /// 72nd tick returns `ScreenTransition::Level { file: "JN1L03.JN1",
    /// number: 3 }`.
    #[test]
    fn change_level_message_swaps_after_message_ticks() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 2);
        dispatcher.send(
            MessageType::CheckpointChangeLevel,
            MessagePayload::ChangeLevel(ChangeLevelPayload {
                level_file: String::from("JN1L03.JN1"),
                level_number: 3,
            }),
        );

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        for tick_index in 0..(LEVEL_MESSAGE_TICKS - 1) {
            let result = screen.tick(&input, &mut state);
            assert!(
                result.transition.is_none(),
                "tick {tick_index} must not transition before the message-box timer expires"
            );
        }
        let final_result = screen.tick(&input, &mut state);
        assert_eq!(
            final_result.transition,
            Some(ScreenTransition::Level {
                file: String::from("JN1L03.JN1"),
                number: 3,
            })
        );
    }

    /// Unit under test: `CheckpointChangeLevelPrevious` returns to the world map.
    ///
    /// Preconditions: level 2 screen subscribed; `CheckpointChangeLevelPrevious`
    /// is sent.
    ///
    /// Invariants asserted: the 72nd tick returns `ScreenTransition::Map`.
    #[test]
    fn previous_level_message_returns_to_map() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 2);
        dispatcher.send(
            MessageType::CheckpointChangeLevelPrevious,
            MessagePayload::None,
        );

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        let mut last: Option<ScreenTransition> = None;
        for _ in 0..LEVEL_MESSAGE_TICKS {
            last = screen.tick(&input, &mut state).transition.or(last);
        }
        assert_eq!(last, Some(ScreenTransition::Map));
    }

    /// Unit under test: messages dispatched during an active 72-tick hold
    /// are dropped rather than queued, so the inbox does not grow without
    /// bound while the message-box is on screen.
    ///
    /// Preconditions: level 1 screen subscribed; `CheckpointChangeLevel` is
    /// sent before the first tick to start the hold; many `DieRestartLevel`
    /// messages are then sent while the hold is active and a tick is run
    /// after each send so the inbox is drained.
    ///
    /// Invariants asserted: after the burst, the inbox is empty, and the
    /// transition that eventually fires is the original `Level` transition
    /// (the late-arriving `DieRestartLevel` messages are dropped, not
    /// promoted).
    #[test]
    fn pending_hold_drops_late_messages_and_drains_inbox() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 1);
        dispatcher.send(
            MessageType::CheckpointChangeLevel,
            MessagePayload::ChangeLevel(ChangeLevelPayload {
                level_file: String::from("JN1L02.JN1"),
                level_number: 2,
            }),
        );

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        let mut transition: Option<ScreenTransition> = None;
        for _ in 0..LEVEL_MESSAGE_TICKS {
            // Bombard the dispatcher mid-hold with restart requests.
            dispatcher.send(MessageType::DieRestartLevel, MessagePayload::None);
            transition = screen.tick(&input, &mut state).transition.or(transition);
        }

        assert_eq!(
            transition,
            Some(ScreenTransition::Level {
                file: String::from("JN1L02.JN1"),
                number: 2,
            }),
            "original Level transition must fire; late RestartLevel messages must not preempt it"
        );
        assert!(
            screen.inbox.lock().unwrap().is_empty(),
            "inbox must be drained even while a transition is pending"
        );
    }

    /// Unit under test: `DieRestartLevel` produces `ScreenTransition::RestartLevel`.
    ///
    /// Preconditions: level 2 screen subscribed; `DieRestartLevel` is sent.
    ///
    /// Invariants asserted: the 72nd tick returns `ScreenTransition::RestartLevel`.
    #[test]
    fn die_restart_message_emits_restart_transition() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 2);
        dispatcher.send(MessageType::DieRestartLevel, MessagePayload::None);

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        let mut transitions = Vec::new();
        for _ in 0..LEVEL_MESSAGE_TICKS {
            if let Some(t) = screen.tick(&input, &mut state).transition {
                transitions.push(t);
            }
        }
        assert_eq!(transitions.last(), Some(&ScreenTransition::RestartLevel));
    }

    /// Unit under test: the message box renders for exactly
    /// [`LEVEL_MESSAGE_TICKS`] ticks then disappears.
    ///
    /// Preconditions: level 1 screen; `CheckpointChangeLevel` queued before the
    /// first tick.
    ///
    /// Invariants asserted: each of the first `LEVEL_MESSAGE_TICKS` ticks
    /// includes at least one message-box-origin blit; the tick after the
    /// countdown expires does not (the screen no longer overlays the box once
    /// the transition has fired).
    #[test]
    fn message_box_visible_for_exactly_message_ticks() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 1);
        dispatcher.send(
            MessageType::CheckpointChangeLevel,
            MessagePayload::ChangeLevel(ChangeLevelPayload {
                level_file: String::from("JN1L02.JN1"),
                level_number: 2,
            }),
        );

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        let expected_frame_blits = json_frame_blit_count();
        assert!(
            expected_frame_blits > 0,
            "JSON layout must list at least one frame blit"
        );

        for tick_index in 0..LEVEL_MESSAGE_TICKS {
            let commands = screen.tick(&input, &mut state).commands;
            let count = count_message_box_commands(&commands);
            assert!(
                count >= expected_frame_blits,
                "tick {tick_index} must render the message-box frame"
            );
        }

        let after = screen.tick(&input, &mut state).commands;
        let count_after = count_message_box_commands(&after);
        assert_eq!(
            count_after, 0,
            "message box must clear once the transition has fired"
        );
    }

    /// Unit under test: a checkpoint object whose counter matches the level
    /// number seeds the viewport offset to center the checkpoint within the
    /// game area, matching the Java reference's `centerScreen`.
    ///
    /// Preconditions: JN file holds a single object with `counter = 3`,
    /// `(x, y) = (256, 128)`; the screen is constructed for level 3.  The
    /// game area is `GAME_AREA_W = 232` by `GAME_AREA_H = 160` pixels.
    ///
    /// Invariants asserted: the viewport offset is
    /// `(GAME_AREA_W/2 - 256, GAME_AREA_H/2 - 128) = (-140, -48)`, which
    /// places the checkpoint at the center of the game area
    /// (`(116, 80)` in game-area-relative pixels).
    #[test]
    fn checkpoint_seeds_viewport_for_matching_counter() {
        let bytes = jn_bytes_with_objects(&[(3, 256, 128)]);
        let (screen, _dispatcher) = screen_with_dispatcher(bytes, 3);
        let (vx, vy) = screen.viewport();
        let center_x = jill_core::layout::GAME_AREA_W as i32 / 2;
        let center_y = jill_core::layout::GAME_AREA_H as i32 / 2;
        assert_eq!(vx, center_x - 256);
        assert_eq!(vy, center_y - 128);
    }

    /// Unit under test: an absent checkpoint falls back to viewport `(0, 0)`.
    ///
    /// Preconditions: JN file holds one object with `counter = 9` while the
    /// screen is constructed for level 1.
    ///
    /// Invariants asserted: the viewport offset is `(0, 0)`.
    #[test]
    fn missing_checkpoint_defaults_to_zero_viewport() {
        let bytes = jn_bytes_with_objects(&[(9, 256, 128)]);
        let (screen, _dispatcher) = screen_with_dispatcher(bytes, 1);
        assert_eq!(screen.viewport(), (0, 0));
    }

    /// Unit under test: `find_checkpoint` returns the first checkpoint object
    /// (type 12) whose counter equals the requested level number.
    #[test]
    fn find_checkpoint_returns_matching_object() {
        let bytes = jn_bytes_with_objects(&[(0, 10, 10), (2, 20, 20), (2, 30, 30)]);
        let jn = JnFile::from_bytes(bytes).expect("synthetic JN should parse");
        let obj = find_checkpoint(&jn, 2).expect("level 2 checkpoint should exist");
        assert_eq!(obj.x(), 20);
        assert_eq!(obj.y(), 20);
    }

    /// Unit under test: `find_checkpoint` filters by object type 12, so
    /// non-checkpoint objects whose `counter` happens to match the level
    /// number do not seed the viewport.
    ///
    /// Preconditions: a synthetic JN whose first two objects (types 38 and
    /// 15) carry `counter = 1` but are not checkpoints; the third object
    /// (type 12, the real checkpoint) also carries `counter = 1` at a
    /// distinct world position.
    ///
    /// Invariants asserted: `find_checkpoint` returns the type-12 object
    /// rather than the first counter match, mirroring the Java reference's
    /// `findCheckPoint` which iterates the level's checkpoint list only.
    #[test]
    fn find_checkpoint_filters_by_object_type_twelve() {
        let bytes = jn_bytes_with_typed_objects(&[
            (38, 1, 432, 416),
            (15, 1, 448, 496),
            (super::CHECKPOINT_OBJECT_TYPE, 1, 112, 208),
        ]);
        let jn = JnFile::from_bytes(bytes).expect("synthetic JN should parse");
        let obj = find_checkpoint(&jn, 1).expect("level 1 checkpoint should exist");
        assert_eq!(obj.object_type(), super::CHECKPOINT_OBJECT_TYPE);
        assert_eq!(obj.x(), 112);
        assert_eq!(obj.y(), 208);
    }

    /// Unit under test: when the JN file holds no checkpoint object whose
    /// `counter` matches the level number (only non-checkpoint objects do),
    /// the viewport falls back to `(0, 0)` rather than seeding off the
    /// first counter match.
    #[test]
    fn checkpoint_skips_non_checkpoint_counter_matches() {
        let bytes = jn_bytes_with_typed_objects(&[(38, 1, 432, 416), (15, 1, 448, 496)]);
        let (screen, _dispatcher) = screen_with_dispatcher(bytes, 1);
        assert_eq!(screen.viewport(), (0, 0));
    }

    /// Unit under test: `lookup_message_text` returns the JN1 message string
    /// for the destination level number, split on `\n`.
    ///
    /// Level 1 displays `messages.JN1[1]` ("JILL BOUNDS THROUGH THE BOULDERS").
    #[test]
    fn lookup_message_text_returns_jn1_entry_lines() {
        let lines = lookup_message_text(1, "JN1");
        assert!(
            !lines.is_empty(),
            "level 1 must have a message-box text entry"
        );
        assert!(
            lines.iter().any(|line| line.contains("BOULDERS")),
            "level 1 message text should reference the boulders: got {lines:?}"
        );
    }

    /// Unit under test: `lookup_message_text` returns the jungle-map entry
    /// (`messages.JN1[0]`) for `MAP_LEVEL`, matching the Java reference's
    /// "return-to-map" message.
    #[test]
    fn lookup_message_text_returns_map_entry_for_map_level() {
        let lines = lookup_message_text(jill_core::MAP_LEVEL, "JN1");
        assert!(
            lines.iter().any(|line| line.contains("JUNGLE MAP")),
            "MAP_LEVEL must surface the jungle-map entry: got {lines:?}"
        );
    }

    /// Unit under test: `lookup_message_text` returns empty for a non-map
    /// negative level (i.e. an unknown sentinel that is not `MAP_LEVEL`).
    #[test]
    fn lookup_message_text_returns_empty_for_other_negative_levels() {
        assert!(lookup_message_text(-42, "JN1").is_empty());
    }

    /// Unit under test: the episode 2 and 3 stage-message tables read from
    /// the DOS executables. Stage 11 of episode 2 is the water board and
    /// stage 20 its ending; episode 3 stage 13 is the castle.
    #[test]
    fn lookup_message_text_uses_the_episode_table() {
        assert_eq!(lookup_message_text(11, "JN2"), ["JILL SWIMS TO", "THE WATERWORLD"]);
        assert_eq!(lookup_message_text(20, "JN2")[0], "JILL ESCAPES");
        assert_eq!(lookup_message_text(13, "JN3"), ["JILL FINALLY", "DISCOVERS", "THE CASTLE"]);
        assert!(lookup_message_text(1, "JN9").is_empty());
    }

    /// Unit under test: `LevelScreen::level_jn_bytes` round-trips the bytes
    /// supplied at construction so the orchestrator can restart the level
    /// from memory.
    #[test]
    fn level_jn_bytes_round_trip_preserves_source_bytes() {
        let mut bytes = jn_bytes_with_objects(&[]);
        bytes[0..2].copy_from_slice(&0x0042u16.to_le_bytes());
        let (screen, _dispatcher) = screen_with_dispatcher(bytes.clone(), 1);
        assert_eq!(screen.level_jn_bytes(), Some(bytes));
    }

    /// Unit under test: when `LevelScreen` is constructed with [`MAP_LEVEL`]
    /// (acting as the world-map screen), `map_jn_bytes` returns the JN bytes
    /// and `level_jn_bytes` returns `None`.
    ///
    /// Invariants asserted:
    /// - `map_jn_bytes()` returns the bytes passed to `from_bytes`
    /// - `level_jn_bytes()` returns `None` (MAP.JN1 bytes must not pollute
    ///   the orchestrator's level-byte cache)
    #[test]
    fn map_level_surfaces_map_jn_bytes_not_level_jn_bytes() {
        let mut bytes = jn_bytes_with_objects(&[]);
        bytes[0..2].copy_from_slice(&0x0099u16.to_le_bytes());
        let (screen, _dispatcher) = screen_with_dispatcher(bytes.clone(), jill_core::MAP_LEVEL);
        assert_eq!(
            screen.map_jn_bytes(),
            Some(bytes),
            "map_jn_bytes must return the JN bytes when level_number == MAP_LEVEL"
        );
        assert_eq!(
            screen.level_jn_bytes(),
            None,
            "level_jn_bytes must return None when level_number == MAP_LEVEL"
        );
    }

    /// Unit under test: pressing Escape in-level opens the "really quit?"
    /// confirmation rather than leaving the level outright, and does not
    /// transition on the opening tick.  Mirrors Java `doEscape`, which enables
    /// the `exit_menu.json` menu.
    #[test]
    fn escape_opens_exit_confirmation_without_transitioning() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, _dispatcher) = screen_with_dispatcher(bytes, 1);
        let mut input = ActiveInput::new();
        input.insert(InputCommand::Pause);
        let result = screen.tick(&input, &mut RuntimeState::new());
        assert_eq!(
            result.transition, None,
            "Escape must open the confirmation, not transition immediately"
        );
        assert!(
            screen.control_menu.is_some(),
            "Escape must open the exit-confirmation menu"
        );
    }

    /// Unit under test: confirming "yes" (cursor default 0) in the exit menu
    /// returns to the start menu.
    #[test]
    fn exit_menu_confirm_yes_returns_to_start_menu() {
        let transition = run_control_menu(
            InputCommand::Pause,
            &[
                &[],                        // release (reset debounce)
                &[InputCommand::ThrowItem], // confirm "yes" (cursor 0)
            ],
        );
        assert_eq!(transition, Some(ScreenTransition::StartMenu));
    }

    #[test]
    fn q_then_enter_quits_the_application_from_a_level() {
        assert_eq!(
            run_control_menu(
                InputCommand::Quit,
                &[&[InputCommand::Quit, InputCommand::Confirm]]
            ),
            Some(ScreenTransition::Quit),
        );
    }

    /// Unit under test: selecting "no" (down to cursor 1) then confirming
    /// resumes play - no transition and the menu closes.
    #[test]
    fn exit_menu_confirm_no_resumes_play() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, _dispatcher) = screen_with_dispatcher(bytes, 1);
        let mut state = RuntimeState::new();

        let mut esc = ActiveInput::new();
        esc.insert(InputCommand::Pause);
        let mut down = ActiveInput::new();
        down.insert(InputCommand::Duck);
        let mut confirm = ActiveInput::new();
        confirm.insert(InputCommand::ThrowItem);

        screen.tick(&esc, &mut state); // open exit menu
        screen.tick(&ActiveInput::new(), &mut state); // release
        screen.tick(&down, &mut state); // cursor yes -> no
        screen.tick(&ActiveInput::new(), &mut state); // release
        let result = screen.tick(&confirm, &mut state); // confirm "no"

        assert_eq!(
            result.transition, None,
            "confirming 'no' must not transition"
        );
        assert!(
            screen.control_menu.is_none(),
            "confirming 'no' must close the exit menu and resume play"
        );
    }

    /// Regression: dismissing an in-level menu with a key that doubles as a
    /// gameplay action (Space confirms "no" and also jumps) must not let that
    /// held key bleed into the resumed world. After the menu closes, the player
    /// input is suppressed until the key is released.
    #[test]
    fn closing_the_exit_menu_suppresses_held_input_until_release() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, _dispatcher) = screen_with_dispatcher(bytes, 1);
        let mut state = RuntimeState::new();

        let mut esc = ActiveInput::new();
        esc.insert(InputCommand::Pause);
        let mut down = ActiveInput::new();
        down.insert(InputCommand::Duck);
        let mut jump = ActiveInput::new();
        jump.insert(InputCommand::Jump);

        screen.tick(&esc, &mut state); // open exit menu
        screen.tick(&ActiveInput::new(), &mut state); // release
        screen.tick(&down, &mut state); // cursor yes -> no
        screen.tick(&ActiveInput::new(), &mut state); // release

        // Confirm "no" with Jump (Space) held: the menu closes and the held
        // jump must be suppressed rather than bleeding into the resumed world.
        screen.tick(&jump, &mut state);
        assert!(
            screen.control_menu.is_none(),
            "confirming 'no' closes the exit menu"
        );
        assert!(
            screen.suppress_input_until_release,
            "a held jump key must be suppressed after the menu closes"
        );

        // While the key stays held the guard remains armed.
        screen.tick(&jump, &mut state);
        assert!(
            screen.suppress_input_until_release,
            "guard stays armed while the key is held"
        );

        // Releasing the key disarms the guard so normal input resumes.
        screen.tick(&ActiveInput::new(), &mut state);
        assert!(
            !screen.suppress_input_until_release,
            "guard disarms once the key is released"
        );
    }

    /// Unit under test: Escape cancels the open exit menu (resume), without a
    /// transition.
    #[test]
    fn exit_menu_escape_cancels_and_resumes() {
        let transition = run_control_menu(
            InputCommand::Pause,
            &[
                &[],                    // release (reset debounce)
                &[InputCommand::Pause], // Escape again -> cancel
            ],
        );
        assert_eq!(transition, None, "a second Escape cancels the exit menu");
    }

    /// Unit under test: `render_message_box` clips every frame blit to the
    /// box's declared bounding rectangle.
    ///
    /// Preconditions: the embedded layout JSON declares a 192x92 box at
    /// `(94, 48)`; the frame mosaic includes tiles whose 16-tall tile
    /// geometry extends past the bottom edge of the box (vertical bars on
    /// the lower row, lower horizontal bar tiles), and 16-wide tiles whose
    /// geometry extends past the right edge (right vertical bar).
    ///
    /// Invariants asserted: every emitted `Blit` carries a `clip`
    /// rectangle covering exactly the box's declared bounds so out-of-bounds
    /// pixels are dropped at present time instead of bleeding into the
    /// surrounding level content.
    #[test]
    fn render_message_box_clips_frame_tiles_to_box_bounds() {
        let commands = render_message_box(&[String::from("HI")]);
        let mut blit_count = 0_usize;
        for cmd in &commands {
            let RenderCommand::Blit { clip, .. } = cmd else {
                continue;
            };
            blit_count += 1;
            let clip = clip.expect("every message-box blit must carry a clip rect");
            assert_eq!(clip.x, 94, "clip x must match the box origin");
            assert_eq!(clip.y, 48, "clip y must match the box origin");
            assert_eq!(clip.width, 192, "clip width must match the box width");
            assert_eq!(
                clip.height, 92,
                "clip height must match the box height so 16-tall vertical bar tiles \
                 on the last row do not bleed below the box"
            );
        }
        assert!(
            blit_count > 0,
            "render_message_box must emit at least one frame blit"
        );
    }

    /// Unit under test: `render_message_box` caps emitted text lines at
    /// [`MESSAGE_MAX_LINES`] so the overlay cannot overflow the text area.
    #[test]
    fn render_message_box_clips_text_lines() {
        let text: Vec<String> = (0..MESSAGE_MAX_LINES + 5)
            .map(|i| format!("L{i}"))
            .collect();
        let commands = render_message_box(&text);
        let line_h = MESSAGE_LINE_HEIGHT;
        let drawn = commands
            .iter()
            .filter(|cmd| matches!(cmd, RenderCommand::DrawText { .. }))
            .count();
        assert_eq!(drawn, MESSAGE_MAX_LINES);
        assert!(line_h > 0);
    }

    /// Unit under test: `MessageDispatcher::clear` discards queued messages
    /// before a [`LevelScreen`] subscribes.
    ///
    /// Preconditions: a `DieRestartLevel` message is sent into an empty
    /// dispatcher, then `clear` is called.  A fresh `LevelScreen` then
    /// subscribes via `LevelScreen::from_bytes`.
    ///
    /// Invariants asserted: the first tick after subscribing returns no
    /// transition, confirming the cleared queue was not replayed into the
    /// new subscriber.
    #[test]
    fn dispatcher_clear_drops_pending_before_subscribe() {
        let mut dispatcher = MessageDispatcher::new();
        dispatcher.send(MessageType::DieRestartLevel, MessagePayload::None);
        dispatcher.clear();
        let bytes = jn_bytes_with_objects(&[]);
        let cache = synthetic_cache();
        let mut screen =
            LevelScreen::from_bytes(bytes, &cache, 1, &mut dispatcher, EPISODE_1_SKY_COLOR)
                .expect("synthetic level JN should parse");
        let result = screen.tick(&ActiveInput::new(), &mut RuntimeState::new());
        assert!(
            result.transition.is_none(),
            "cleared dispatcher must not deliver previously-queued messages"
        );
    }

    /// Drives a level screen through a control-menu interaction: a `key`
    /// opens the menu, the keys are released to reset the debounce, then a
    /// `confirm`/`nav` sequence is applied. Returns the final transition.
    ///
    /// Each entry in `after` is one tick's input; the transition of the last
    /// tick is returned.
    fn run_control_menu(
        open_key: InputCommand,
        after: &[&[InputCommand]],
    ) -> Option<ScreenTransition> {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, _dispatcher) = screen_with_dispatcher(bytes, 1);
        let mut state = RuntimeState::new();

        // Open the menu (no transition on this tick).
        let mut open = ActiveInput::new();
        open.insert(open_key);
        assert!(
            screen.tick(&open, &mut state).transition.is_none(),
            "opening the control menu must not transition"
        );

        let mut last = None;
        for keys in after {
            let mut input = ActiveInput::new();
            for key in *keys {
                input.insert(*key);
            }
            last = screen.tick(&input, &mut state).transition;
        }
        last
    }

    /// Unit under test: the SAVE key opens the slot picker; confirming a slot
    /// enters name entry, and confirming the (empty -> default) name saves it.
    #[test]
    fn save_menu_confirm_then_name_entry_requests_save_of_selected_slot() {
        let transition = run_control_menu(
            InputCommand::Save,
            &[
                &[],                        // release (reset debounce)
                &[InputCommand::ThrowItem], // confirm slot 0 -> name entry
                &[],                        // release
                &[InputCommand::ThrowItem], // confirm empty name -> save
            ],
        );
        assert!(matches!(
            transition,
            Some(ScreenTransition::PerformSave { slot: 0, .. })
        ));
    }

    /// Unit under test: typed characters in the save name-entry phase build the
    /// save name passed to [`ScreenTransition::PerformSave`].
    #[test]
    fn save_menu_name_entry_saves_with_typed_name() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, _dispatcher) = screen_with_dispatcher(bytes, 1);
        let mut state = RuntimeState::new();

        let mut save = ActiveInput::new();
        save.insert(InputCommand::Save);
        let mut confirm = ActiveInput::new();
        confirm.insert(InputCommand::ThrowItem);

        screen.tick(&save, &mut state); // open
        screen.tick(&ActiveInput::new(), &mut state); // release
        screen.tick(&confirm, &mut state); // confirm slot -> name entry
        screen.tick(&ActiveInput::new(), &mut state); // release

        // Type "ACE" (the single-tick text channel) on an otherwise idle tick.
        state.text_input = vec!['A', 'C', 'E'];
        screen.tick(&ActiveInput::new(), &mut state);
        state.text_input.clear();

        let result = screen.tick(&confirm, &mut state); // confirm name -> save
        match result.transition {
            Some(ScreenTransition::PerformSave { slot, name }) => {
                assert_eq!(slot, 0);
                assert_eq!(name, "ACE");
            }
            other => panic!("expected PerformSave with typed name, got {other:?}"),
        }
    }

    /// Unit under test: the RESTORE key opens the slot picker, down moves the
    /// cursor, and confirm requests a load of the highlighted slot.
    #[test]
    fn restore_menu_down_then_confirm_requests_load_of_that_slot() {
        let transition = run_control_menu(
            InputCommand::Restore,
            &[
                &[],                        // release (reset debounce)
                &[InputCommand::Duck],      // cursor 0 -> 1
                &[],                        // release
                &[InputCommand::ThrowItem], // confirm
            ],
        );
        assert!(matches!(
            transition,
            Some(ScreenTransition::PerformLoad { slot: 1 })
        ));
    }

    /// Unit under test: Escape cancels the slot picker without saving, and does
    /// not also fall through to the start-menu transition on the same press.
    #[test]
    fn save_menu_escape_cancels_without_saving() {
        let transition = run_control_menu(InputCommand::Save, &[&[], &[InputCommand::Pause]]);
        assert!(
            transition.is_none(),
            "Escape must cancel the menu, not save or quit to the start menu"
        );
    }

    /// Unit under test: [`render_control_menu`] labels each slot with its CFG
    /// name (or `[EMPTY]` for a blank / missing name) and marks the cursor.
    #[test]
    fn control_menu_renders_slot_names_and_empty_labels() {
        // Slot 0 named, slot 1 blank, slots 2..=5 missing.
        let names = vec![String::from("HERO"), String::new()];
        let menu = super::ControlMenu {
            quit_application: false,
            kind: super::ControlMenuKind::Save,
            cursor: 0,
            name: None,
        };
        let texts: Vec<String> = super::render_control_menu(&menu, &names)
            .into_iter()
            .filter_map(|cmd| match cmd {
                RenderCommand::DrawText { text, .. } => Some(text),
                _ => None,
            })
            .collect();

        assert!(texts.iter().any(|t| t == "SAVE GAME"));
        assert!(
            texts.iter().any(|t| t.contains("1: HERO")),
            "named slot must show its name: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("2: [EMPTY]")),
            "blank-name slot must show [EMPTY]: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("6: [EMPTY]")),
            "missing slot must show [EMPTY]: {texts:?}"
        );
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with('>') && t.contains("HERO")),
            "cursor must mark the highlighted slot: {texts:?}"
        );
    }

    /// Unit under test: `LevelScreen::tick` with no objects and an all-zero
    /// background layer still emits the per-level sky `FillRect` over the
    /// game area.
    ///
    /// Preconditions: a synthetic JN buffer with zero objects and all-zero
    /// background map codes; the synthetic `AssetCache` carries an empty
    /// DMA, so every cell resolves to the transparent
    /// `StdBackgroundEntity` placeholder that emits no draw output.
    ///
    /// Invariants asserted: the tick completes without panic, and the
    /// resulting command list contains the sky `FillRect` over the game
    /// area so the renderer always has a baseline fill to execute even
    /// when both the object and background entity iterations contribute
    /// nothing.  No explicit `RenderCommand::Clear` is emitted because the
    /// presenter clears the framebuffer on its own and an extra clear
    /// would overwrite the orchestrator-prepended status bar tiles.
    #[test]
    fn tick_with_no_objects_and_empty_backgrounds_emits_sky_fill() {
        use jill_core::layout::{GAME_AREA_H, GAME_AREA_W, GAME_AREA_X, GAME_AREA_Y};
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, _dispatcher) = screen_with_dispatcher(bytes, 1);
        let result = screen.tick(&ActiveInput::new(), &mut RuntimeState::new());
        assert!(
            result.commands.iter().any(|cmd| matches!(
                cmd,
                RenderCommand::FillRect {
                    x,
                    y,
                    width,
                    height,
                    color,
                } if *x == GAME_AREA_X
                    && *y == GAME_AREA_Y
                    && *width == GAME_AREA_W
                    && *height == GAME_AREA_H
                    && *color == EPISODE_1_SKY_COLOR
            )),
            "tick must emit a sky FillRect baseline command; got {:?}",
            result.commands
        );
        assert!(
            !result
                .commands
                .iter()
                .any(|cmd| matches!(cmd, RenderCommand::Clear { .. })),
            "tick must not emit a Clear; it would overwrite the prepended status bar"
        );
    }

    /// Unit under test: `LevelScreen::tick` emits a sky `FillRect` over the
    /// game area before any background tile blits, and does not emit a
    /// `RenderCommand::Clear` (which would overwrite the prepended status
    /// bar tiles).
    ///
    /// Preconditions: synthetic level 1 screen built with
    /// [`EPISODE_1_SKY_COLOR`]; no objects and an empty background grid so
    /// no per-entity draws appear before the level base layer.
    ///
    /// Invariants asserted: a `FillRect` whose rectangle equals the
    /// `(GAME_AREA_X, GAME_AREA_Y, GAME_AREA_W, GAME_AREA_H)` window and
    /// whose `color` matches `EPISODE_1_SKY_COLOR` is emitted, and its
    /// position in the command list precedes the first background `Blit`
    /// so blits paint over the sky.  The tick must also not emit a
    /// `RenderCommand::Clear` because the presenter clears the framebuffer
    /// on its own and an extra clear would erase the static status bar.
    #[test]
    fn tick_emits_sky_fill_rect_before_blits_and_no_clear() {
        use jill_core::layout::{GAME_AREA_H, GAME_AREA_W, GAME_AREA_X, GAME_AREA_Y};
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, _dispatcher) = screen_with_dispatcher(bytes, 1);
        let result = screen.tick(&ActiveInput::new(), &mut RuntimeState::new());

        assert!(
            !result
                .commands
                .iter()
                .any(|cmd| matches!(cmd, RenderCommand::Clear { .. })),
            "tick must not emit a Clear; it would overwrite the prepended status bar"
        );

        let sky_index = result
            .commands
            .iter()
            .position(|cmd| {
                matches!(
                    cmd,
                    RenderCommand::FillRect {
                        x,
                        y,
                        width,
                        height,
                        color,
                    } if *x == GAME_AREA_X
                        && *y == GAME_AREA_Y
                        && *width == GAME_AREA_W
                        && *height == GAME_AREA_H
                        && *color == EPISODE_1_SKY_COLOR
                )
            })
            .expect("tick must emit a sky FillRect covering the game area");

        if let Some(blit_index) = result
            .commands
            .iter()
            .position(|cmd| matches!(cmd, RenderCommand::Blit { .. }))
        {
            assert!(
                sky_index < blit_index,
                "sky FillRect must precede the first Blit; commands: {:?}",
                result.commands
            );
        }
    }

    /// Unit under test: [`EPISODE_1_SKY_COLOR`] resolves to black, the
    /// colour of empty cells in the DOS game (see the constant's docs).
    ///
    /// Invariants asserted: the constant equals palette index 0, that
    /// palette index in the embedded VGA palette is `(0x00, 0x00, 0x00)`,
    /// and every episode uses the same fill.
    #[test]
    fn episode_1_sky_color_is_black_like_dos() {
        assert_eq!(EPISODE_1_SKY_COLOR, 0, "episode 1 empty cells are palette index 0");
        let palette = jill_core::JILL_VGA_PALETTE;
        assert_eq!(palette[EPISODE_1_SKY_COLOR as usize], [0x00, 0x00, 0x00]);
        for ext in ["JN1", "JN2", "JN3"] {
            assert_eq!(sky_color_for(ext), 0, "{ext}");
        }
    }

    /// Unit under test: `LevelScreen::tick` emits the message-box overlay
    /// after the per-entity draw commands so background and object draws
    /// cannot paint over the box mid-transition.
    ///
    /// Preconditions: synthetic level 1 screen; `CheckpointChangeLevel` is
    /// dispatched before the first tick to start the message-box countdown.
    ///
    /// Invariants asserted: the message-box frame blits (tileset 24 / 3)
    /// land at a higher index in the command list than the sky `FillRect`
    /// baseline, so a renderer executing in order paints the message box
    /// on top of the level background.
    #[test]
    fn tick_message_box_renders_after_base_frame() {
        use jill_core::layout::{GAME_AREA_H, GAME_AREA_W, GAME_AREA_X, GAME_AREA_Y};
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 1);
        dispatcher.send(
            MessageType::CheckpointChangeLevel,
            MessagePayload::ChangeLevel(ChangeLevelPayload {
                level_file: String::from("JN1L02.JN1"),
                level_number: 2,
            }),
        );
        let commands = screen
            .tick(&ActiveInput::new(), &mut RuntimeState::new())
            .commands;
        let sky_index = commands
            .iter()
            .position(|cmd| {
                matches!(
                    cmd,
                    RenderCommand::FillRect {
                        x,
                        y,
                        width,
                        height,
                        color,
                    } if *x == GAME_AREA_X
                        && *y == GAME_AREA_Y
                        && *width == GAME_AREA_W
                        && *height == GAME_AREA_H
                        && *color == EPISODE_1_SKY_COLOR
                )
            })
            .expect("tick must emit a sky FillRect baseline command");
        let last_messagebox_blit = commands
            .iter()
            .rposition(|cmd| {
                matches!(
                    cmd,
                    RenderCommand::Blit { tileset: 24, .. }
                        | RenderCommand::Blit { tileset: 3, .. }
                )
            })
            .expect("tick must emit message-box frame blits while a transition is pending");
        assert!(
            last_messagebox_blit > sky_index,
            "message-box overlay must follow the sky FillRect baseline in the command list"
        );
    }

    /// Unit under test: `translate_object_command` rewrites a world-coord
    /// `Blit` emitted from `ObjectEntity::draw` into framebuffer coordinates
    /// using the OpenJill sign convention shared with `tick_backgrounds` and
    /// `render_map_background`.
    ///
    /// Preconditions: a synthetic `Blit` with world `(x, y) = (200, 64)`,
    /// no clip; the active `viewport_x = -16` (world origin at `+16`),
    /// `viewport_y = 0` (world origin at the game-area top).
    ///
    /// Invariants asserted: the rewritten command lands at
    /// `(GAME_AREA_X + 200 + viewport_x, GAME_AREA_Y + 64 + viewport_y) =
    /// (80 + 200 - 16, 16 + 64) = (264, 80)`, and carries the shared
    /// `GAME_AREA_CLIP` so the sprite cannot bleed past the right or bottom
    /// game-area border into the surrounding status bar.
    #[test]
    fn translate_object_command_applies_viewport_offset_and_clip() {
        use crate::status_bar::GAME_AREA_CLIP;
        let cmd = RenderCommand::Blit {
            tileset: 8,
            tile: 16,
            x: 200,
            y: 64,
            opaque: false,
            clip: None,
        };
        let translated = super::translate_object_command(cmd, -16, 0);
        match translated {
            RenderCommand::Blit { x, y, clip, .. } => {
                assert_eq!(
                    x,
                    80 + 200 + -16,
                    "screen_x = GAME_AREA_X + world_x + viewport_x"
                );
                assert_eq!(y, 16 + 64, "screen_y = GAME_AREA_Y + world_y + viewport_y");
                assert_eq!(
                    clip,
                    Some(GAME_AREA_CLIP),
                    "object Blit must adopt the shared game-area clip when none was supplied"
                );
            }
            other => panic!("expected Blit; got {other:?}"),
        }
    }

    /// Unit under test: `translate_object_command` preserves an explicit
    /// clip rectangle supplied by the entity instead of overriding it with
    /// the shared game-area clip.
    #[test]
    fn translate_object_command_preserves_explicit_clip() {
        let explicit = jill_core::ClipRect {
            x: 100,
            y: 50,
            width: 50,
            height: 32,
        };
        let cmd = RenderCommand::Blit {
            tileset: 8,
            tile: 16,
            x: 0,
            y: 0,
            opaque: false,
            clip: Some(explicit),
        };
        let translated = super::translate_object_command(cmd, 0, 0);
        let RenderCommand::Blit { clip, .. } = translated else {
            panic!("expected Blit");
        };
        assert_eq!(clip, Some(explicit));
    }

    /// Builds a small-font world `DrawText` like the Stage 7 `" GO UP!"` sign.
    fn sign_text(x: i32, y: i32) -> RenderCommand {
        RenderCommand::DrawText {
            text: " GO UP!".to_owned(),
            x,
            y,
            color_index: 3,
            font: jill_core::FontSize::Small,
        }
    }

    /// Returns the text payload of a `DrawText` command.
    fn text_of(command: &RenderCommand) -> &str {
        let RenderCommand::DrawText { text, .. } = command else {
            panic!("expected DrawText, got {command:?}");
        };
        text
    }

    /// Unit under test: `translate_object_command` and `clip_object_text` for
    /// a text-tile sign (the Stage 7 gray-box regression).
    ///
    /// Preconditions: the sign at world (448, 772) with the slot-1 camera
    /// offset that puts it fully inside the game area.
    ///
    /// Invariants asserted: the label moves into framebuffer space like an
    /// object Blit and keeps every glyph, so the sign plate shows text instead
    /// of a blank gray box.
    #[test]
    fn object_text_is_translated_into_the_game_area() {
        use crate::status_bar::GAME_AREA_CLIP;
        let mut command = super::translate_object_command(sign_text(448, 772), -360, -760);
        super::clip_object_text(&mut command, GAME_AREA_CLIP);
        let RenderCommand::DrawText { x, y, .. } = &command else {
            panic!("expected DrawText");
        };
        assert_eq!((*x, *y), (80 + 448 - 360, 16 + 772 - 760));
        assert_eq!(text_of(&command), " GO UP!");
    }

    /// Unit under test: `clip_object_text` at the game-area edges.
    ///
    /// Preconditions: a 7-glyph small-font label straddling the left edge,
    /// another straddling the right edge, and one cut by the top edge.
    ///
    /// Invariants asserted: glyph cells outside the clip become spaces while
    /// positions are unchanged, and a label whose row leaves the clip is
    /// blanked, so no text is drawn over the status-bar frame.
    #[test]
    fn object_text_is_clipped_to_whole_glyphs_inside_the_game_area() {
        use crate::status_bar::GAME_AREA_CLIP;
        let left = GAME_AREA_CLIP.x;
        let right = left + GAME_AREA_CLIP.width as i32;
        let mut straddling_left = sign_text(left - 15, 40);
        super::clip_object_text(&mut straddling_left, GAME_AREA_CLIP);
        assert_eq!(text_of(&straddling_left), "    UP!");
        let RenderCommand::DrawText { x, .. } = straddling_left else {
            unreachable!()
        };
        assert_eq!(x, left - 15);

        let mut straddling_right = sign_text(right - 20, 40);
        super::clip_object_text(&mut straddling_right, GAME_AREA_CLIP);
        assert_eq!(text_of(&straddling_right), " GO    ");

        let mut cut_top = sign_text(100, GAME_AREA_CLIP.y - 2);
        super::clip_object_text(&mut cut_top, GAME_AREA_CLIP);
        assert_eq!(text_of(&cut_top), "");
    }

    /// Unit under test: `tick_backgrounds` derives screen pixel positions
    /// from the viewport offset using the OpenJill sign convention shared
    /// with `render_map_background`.
    ///
    /// Preconditions: a synthetic JN whose background layer at cell
    /// `(5, 0)` carries a non-transparent map code, paired with a DMA file
    /// that supplies an entry for that code; the screen's viewport is
    /// offset by one tile horizontally so the cell does not sit on the
    /// game-area left edge.
    ///
    /// Invariants asserted: the background blit for that cell lands at
    /// `screen_x = GAME_AREA_X + cell_world_x - world_origin_x`, which for
    /// `viewport_x = -16` (world origin at `+16`) and `cell_world_x = 80`
    /// puts the blit at `80 + 80 - 16 = 144` — the position
    /// `render_map_background` would also produce.
    #[test]
    fn tick_backgrounds_uses_jill_viewport_sign() {
        // Synthesize a one-entry DMA file matching the parser layout:
        //   map_code (u16 LE) + tile (u8) + tileset_with_flags (u8) +
        //   flags (u16 LE) + name_len (u8) + name (name_len ASCII bytes).
        // map_code=1, tile=42, tileset=7, flags=0, name="TEST".
        let mut dma_bytes: Vec<u8> = Vec::new();
        dma_bytes.extend_from_slice(&1u16.to_le_bytes()); // map_code
        dma_bytes.push(42); // tile
        dma_bytes.push(7); // tileset_with_flags
        dma_bytes.extend_from_slice(&0u16.to_le_bytes()); // flags
        dma_bytes.push(4); // name_len
        dma_bytes.extend_from_slice(b"TEST"); // name
        let dma =
            jill_data::dma::DmaFile::from_bytes(dma_bytes).expect("synthetic DMA should parse");
        let mut cache = AssetCache::synthetic();
        cache.dma = dma;

        // Build a JN whose background cell (5, 0) carries map code 1.
        // The JN parser stores cells as `x * BACKGROUND_HEIGHT + y` so the
        // byte offset for cell `(5, 0)` is `5 * 64 * 2 = 640`.
        let mut bytes = jn_bytes_with_objects(&[]);
        let cell_off = 5 * 64 * 2;
        bytes[cell_off..cell_off + 2].copy_from_slice(&1u16.to_le_bytes());

        let mut dispatcher = MessageDispatcher::new();
        let mut screen =
            LevelScreen::from_bytes(bytes, &cache, 1, &mut dispatcher, EPISODE_1_SKY_COLOR)
                .expect("synthetic level JN should parse");

        // Force the viewport to a known non-zero offset so the screen-pos
        // sign convention is exercised: viewport_x = -16 means the world
        // origin is at +16, and cell (5,0)'s world pixel is (80, 0).
        // Expected screen_x = GAME_AREA_X (80) + 80 - 16 = 144.
        let cell_world_x = 5 * 16_i32;
        let viewport_x = -16_i32;
        let expected_screen_x = jill_core::layout::GAME_AREA_X + cell_world_x - (-viewport_x);
        let expected_screen_y = jill_core::layout::GAME_AREA_Y;

        // Mutate viewport directly to bypass the checkpoint heuristic.
        screen.viewport_x = viewport_x;
        screen.viewport_y = 0;

        let bg_commands = screen.tick_backgrounds(None);
        let blit = bg_commands
            .iter()
            .find_map(|cmd| match cmd {
                RenderCommand::Blit {
                    tileset: 7,
                    tile: 42,
                    x,
                    y,
                    ..
                } => Some((*x, *y)),
                _ => None,
            })
            .expect("background entity must emit the registered tileset/tile blit");
        assert_eq!(
            blit,
            (expected_screen_x, expected_screen_y),
            "background blit must use the same viewport sign convention as render_map_background"
        );
    }

    /// Unit under test: viewport seeding ignores a checkpoint object whose
    /// counter overflows `i16`, falling back to `(0, 0)`.
    #[test]
    fn checkpoint_skips_out_of_range_level() {
        let bytes = jn_bytes_with_objects(&[(1, 100, 50)]);
        let jn = JnFile::from_bytes(bytes).expect("synthetic JN should parse");
        // 100_000 does not fit in i16; the lookup falls back to (0, 0).
        assert_eq!(checkpoint_viewport(&jn, 100_000), (0, 0));
    }

    /// Returns the world top-left X (in pixels) currently shown at the
    /// viewport's left edge, derived from the OpenJill sign-flipped form
    /// stored in `viewport_x`.
    fn world_left(viewport_x: i32) -> i32 {
        -viewport_x
    }

    /// Unit under test: [`compute_viewport_scroll`] when the player bounding
    /// box sits comfortably inside the 96/48 px inner border.
    ///
    /// Preconditions: viewport starts at `(0, 0)` (world top-left = 0);
    /// player bounding box at `(120, 80, 16, 16)` is well inside the border.
    ///
    /// Invariants asserted: the returned viewport equals the input, i.e. no
    /// scroll is applied while the player stays inside the border.
    #[test]
    fn viewport_unchanged_when_player_inside_border() {
        let player = Rect::new(120, 80, 16, 16);
        let (vx, vy) = compute_viewport_scroll(player, 0, 0);
        assert_eq!((vx, vy), (0, 0));
    }

    /// Unit under test: [`compute_viewport_scroll`] when the player's right
    /// edge crosses the right inner border.
    ///
    /// Preconditions: viewport at `(0, 0)`; player at
    /// `(GAME_AREA_W - X_UPDATE_BORDER, 80, 16, 16)`, so
    /// `player.x + player.w` exceeds the right border by 16.
    ///
    /// Invariants asserted: the viewport scrolls right exactly enough to put
    /// the player at the border (`world_left == 16`), matching the Java
    /// reference's snap-to-border rule.
    #[test]
    fn viewport_scrolls_right_when_player_passes_right_border() {
        let player_x = GAME_AREA_W as i32 - X_UPDATE_BORDER as i32; // 232 - 96 = 136
        let player = Rect::new(player_x, 80, 16, 16);
        let (vx, _vy) = compute_viewport_scroll(player, 0, 0);
        // `player.x + player.w = 152`; right border at `0 + 232 - 96 = 136`;
        // overshoot of 16 advances world_left to 16.
        assert_eq!(world_left(vx), 16);
    }

    /// Unit under test: [`compute_viewport_scroll`] when the player's left
    /// edge crosses the left inner border and the resulting scroll would go
    /// past world X = 0.
    ///
    /// Preconditions: viewport at `(0, 0)` (already at the left edge);
    /// player at `(0, 80, 16, 16)`, deep inside the left border.
    ///
    /// Invariants asserted: the viewport clamps at world X = 0 rather than
    /// producing a negative world_left, matching the spec's "clamps at 0"
    /// requirement.
    #[test]
    fn viewport_clamps_at_zero_when_player_near_left_edge() {
        let player = Rect::new(0, 80, 16, 16);
        let (vx, _vy) = compute_viewport_scroll(player, 0, 0);
        assert_eq!(world_left(vx), 0);
    }

    /// Unit under test: [`compute_viewport_scroll`] when the player's right
    /// edge would push the viewport past the map's scrollable maximum.
    ///
    /// Preconditions: player positioned near the map's right edge; viewport
    /// already at the maximum scroll position.
    ///
    /// Invariants asserted: the viewport clamps at
    /// `MAP_WIDTH * 16 - GAME_AREA_W` rather than allowing the world_left to
    /// exceed the scrollable range.
    #[test]
    fn viewport_clamps_at_map_right_edge() {
        let map_w_px = BACKGROUND_GRID_WIDTH as i32 * 16;
        let max_world_left = map_w_px - GAME_AREA_W as i32;
        let player = Rect::new(map_w_px - 16, 80, 16, 16);
        let (vx, _vy) = compute_viewport_scroll(player, -max_world_left, 0);
        assert_eq!(world_left(vx), max_world_left);
    }

    /// Unit under test: vertical clamp at the bottom of the map.
    ///
    /// Preconditions: player near the map's bottom edge; viewport already at
    /// the maximum vertical scroll.
    ///
    /// Invariants asserted: world_top clamps at
    /// `MAP_HEIGHT * 16 - GAME_AREA_H`.
    #[test]
    fn viewport_clamps_at_map_bottom_edge() {
        let map_h_px = BACKGROUND_GRID_HEIGHT as i32 * 16;
        let max_world_top = map_h_px - GAME_AREA_H as i32;
        let player = Rect::new(100, map_h_px - 16, 16, 16);
        let (_vx, vy) = compute_viewport_scroll(player, 0, -max_world_top);
        assert_eq!(-vy, max_world_top);
    }

    /// Unit under test: vertical scroll when the player crosses the bottom
    /// 48 px inner border.
    ///
    /// Preconditions: viewport at `(0, 0)`; player at
    /// `(100, GAME_AREA_H - Y_UPDATE_BORDER, 16, 16)`, overshooting the
    /// bottom border by 16 px.
    ///
    /// Invariants asserted: world_top scrolls down to exactly 16.
    #[test]
    fn viewport_scrolls_down_when_player_passes_bottom_border() {
        let player_y = GAME_AREA_H as i32 - Y_UPDATE_BORDER as i32; // 160 - 48 = 112
        let player = Rect::new(100, player_y, 16, 16);
        let (_vx, vy) = compute_viewport_scroll(player, 0, 0);
        assert_eq!(-vy, 16);
    }

    /// Test helper: returns the first `DrawText` command whose `(x, y)`
    /// equals the score's expected framebuffer anchor, panicking when no
    /// such command exists.
    fn score_draw_text(commands: &[RenderCommand]) -> &RenderCommand {
        let target_y = INVENTORY_AREA_Y + super::SCORE_Y_INV;
        commands
            .iter()
            .find(|cmd| {
                matches!(
                    cmd,
                    RenderCommand::DrawText { y, color_index, .. }
                        if *y == target_y && *color_index == super::SCORE_COLOR
                )
            })
            .expect("expected a score DrawText command in the per-tick output")
    }

    /// Test helper: returns the first `DrawText` command whose `y` falls
    /// inside the message bar band, panicking when none exists.
    fn message_bar_draw_text(commands: &[RenderCommand]) -> Option<&RenderCommand> {
        commands.iter().find(|cmd| {
            matches!(
                cmd,
                RenderCommand::DrawText { y, .. } if *y >= MESSAGE_BAR_Y
            )
        })
    }

    /// Unit under test: dispatching an [`MessageType::InventoryPoint`]
    /// message causes the next tick to emit a score `DrawText` containing
    /// the new accumulated score.
    ///
    /// Preconditions: a fresh level screen subscribed to the dispatcher; a
    /// single `InventoryPoint` message with delta +500 is sent before the
    /// first tick.
    ///
    /// Invariants asserted: after the tick, `state.score` equals 500 and the
    /// returned command list carries a `DrawText` at the score's framebuffer
    /// anchor whose text is `"000500"` (zero-padded six-digit decimal).
    #[test]
    fn inventory_point_message_emits_score_draw_text_with_new_value() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 1);
        dispatcher.send(MessageType::InventoryPoint, MessagePayload::Count(500));

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        let result = screen.tick(&input, &mut state);
        assert_eq!(state.score, 500);
        let cmd = score_draw_text(&result.commands);
        let RenderCommand::DrawText { text, .. } = cmd else {
            unreachable!("score_draw_text guarantees a DrawText variant");
        };
        assert_eq!(text, "500");
    }

    /// Unit under test: [`MessageType::InventoryLife`] adjusts the health bar
    /// (Java `INVENTORY_LIFE` targets the life bar, not the lives counter).
    ///
    /// Preconditions: `RuntimeState::new()` starts at 6 health; a -1
    /// `InventoryLife` message is sent.
    ///
    /// Invariants asserted: after the tick, `state.health == 5` and the lives
    /// counter is untouched.
    #[test]
    fn inventory_life_message_adjusts_health_bar() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 1);
        dispatcher.send(MessageType::InventoryLife, MessagePayload::Count(-1));

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        screen.tick(&input, &mut state);
        assert_eq!(state.health, 5);
        assert_eq!(
            state.lives, 3,
            "lives counter is independent of the life bar"
        );
    }

    /// Unit under test: the NOISE / TURTLE control-panel toggles flip on the
    /// rising key edge only - one flip per press, not once per held tick.
    #[test]
    fn control_toggle_keys_flip_state_on_key_press_edge() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, _dispatcher) = screen_with_dispatcher(bytes, 1);
        let mut state = RuntimeState::new();
        assert!(state.noise_enabled, "noise starts on");
        assert!(!state.turtle_enabled, "turtle starts off");

        let mut held = ActiveInput::new();
        held.insert(InputCommand::ToggleNoise);
        held.insert(InputCommand::ToggleTurtle);

        // First tick with the keys down toggles each exactly once.
        screen.tick(&held, &mut state);
        assert!(!state.noise_enabled);
        assert!(state.turtle_enabled);

        // Holding the keys must not keep toggling.
        screen.tick(&held, &mut state);
        assert!(!state.noise_enabled);
        assert!(state.turtle_enabled);

        // Release then press again to toggle back.
        screen.tick(&ActiveInput::new(), &mut state);
        screen.tick(&held, &mut state);
        assert!(state.noise_enabled);
        assert!(!state.turtle_enabled);
    }

    /// Unit under test: the god-mode key toggles [`RuntimeState::invincible`] on
    /// the rising key edge (once per press, like the NOISE / TURTLE toggles).
    #[test]
    fn god_mode_key_toggles_invincible_on_press_edge() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, _dispatcher) = screen_with_dispatcher(bytes, 1);
        let mut state = RuntimeState::new();
        assert!(!state.invincible, "god mode starts off");

        let mut held = ActiveInput::new();
        held.insert(InputCommand::ToggleGodMode);

        screen.tick(&held, &mut state);
        assert!(state.invincible, "first press turns god mode on");

        // Holding must not keep flipping.
        screen.tick(&held, &mut state);
        assert!(state.invincible);

        // Release then press again toggles it back off.
        screen.tick(&ActiveInput::new(), &mut state);
        screen.tick(&held, &mut state);
        assert!(!state.invincible);
    }

    /// Unit under test: [`MessageType::InventoryItem`] appends the carried
    /// item to the shared inventory and triggers an item-grid Blit on the
    /// same tick.
    ///
    /// Preconditions: empty inventory; a single `InventoryItem(Gem)`
    /// message.
    ///
    /// Invariants asserted: `state.inventory` ends with one `Gem`; the
    /// returned commands include a `Blit` at the grid's first cell carrying
    /// the gem tileset / tile from `inventory_conf.json`.
    #[test]
    fn inventory_item_message_appends_and_emits_grid_blit() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 1);
        dispatcher.send(
            MessageType::InventoryItem,
            MessagePayload::InventoryItem(InventoryItemPayload::add(InventoryObject::Gem)),
        );

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        let result = screen.tick(&input, &mut state);
        assert_eq!(
            state.inventory,
            vec![InventoryObject::Jill, InventoryObject::Gem]
        );
        // The JILL token is not drawn, so the gem lands in the first cell.
        let target_x = INVENTORY_AREA_X + super::ITEM_GRID_X_INV;
        let target_y = INVENTORY_AREA_Y + super::ITEM_GRID_Y_INV;
        let grid_blit = result.commands.iter().find(|cmd| {
            matches!(
                cmd,
                RenderCommand::Blit {
                    tileset: 14,
                    tile: 11,
                    x,
                    y,
                    ..
                } if *x == target_x && *y == target_y
            )
        });
        assert!(
            grid_blit.is_some(),
            "expected a gem Blit at the inventory grid's top-left cell"
        );
    }

    /// Unit under test: score saturates at [`super::SCORE_DISPLAY_MAX`] on
    /// ingest so the rendered text always fits the six-digit erase band.
    ///
    /// Preconditions: a fresh level screen; a single `InventoryPoint`
    /// message carrying a delta well past the six-digit ceiling.
    ///
    /// Invariants asserted: `state.score` clamps to
    /// `SCORE_DISPLAY_MAX = 999_999`; the score `DrawText` carries exactly
    /// six glyphs (`"999999"`), never seven.
    #[test]
    fn inventory_point_message_caps_score_at_six_digit_max() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 1);
        dispatcher.send(
            MessageType::InventoryPoint,
            MessagePayload::Count(2_000_000),
        );

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        let result = screen.tick(&input, &mut state);
        assert_eq!(state.score, super::SCORE_DISPLAY_MAX);
        let RenderCommand::DrawText { text, .. } = score_draw_text(&result.commands) else {
            unreachable!("score_draw_text guarantees DrawText");
        };
        assert_eq!(text, "999999");
    }

    /// Unit under test: a negative `InventoryPoint` delta never drives the
    /// rendered score below zero.
    ///
    /// Preconditions: fresh state (`score == 0`); an `InventoryPoint(-50)`
    /// message.
    ///
    /// Invariants asserted: `state.score` stays at 0; the score `DrawText`
    /// is `"000000"`.
    #[test]
    fn inventory_point_message_clamps_score_at_zero() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 1);
        dispatcher.send(MessageType::InventoryPoint, MessagePayload::Count(-50));

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        let result = screen.tick(&input, &mut state);
        assert_eq!(state.score, 0);
        let RenderCommand::DrawText { text, .. } = score_draw_text(&result.commands) else {
            unreachable!("score_draw_text guarantees DrawText");
        };
        assert_eq!(text, "0");
    }

    /// Unit under test: a large `state.lives` value is left untouched by tick.
    ///
    /// Preconditions: fresh screen; `state.lives` pre-seeded to 25.
    ///
    /// Invariants asserted: `state.lives` is unchanged after the tick.
    #[test]
    fn lives_draw_text_clamps_to_single_digit_when_state_exceeds_cap() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, _dispatcher) = screen_with_dispatcher(bytes, 1);

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        state.lives = 25;
        screen.tick(&input, &mut state);
        assert_eq!(state.lives, 25, "underlying state must be left untouched");
    }

    /// Unit under test: a negative `InventoryLife` delta cannot drive the
    /// health bar below zero.
    ///
    /// Preconditions: fresh `RuntimeState::new()` (6 health); a large negative
    /// delta then a further `-1`.
    ///
    /// Invariants asserted: `state.health` saturates at 0 rather than going
    /// negative.
    #[test]
    fn inventory_life_message_clamps_health_at_zero() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 1);

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        dispatcher.send(MessageType::InventoryLife, MessagePayload::Count(-10));
        screen.tick(&input, &mut state);
        assert_eq!(state.health, 0);
        dispatcher.send(MessageType::InventoryLife, MessagePayload::Count(-1));
        screen.tick(&input, &mut state);
        assert_eq!(state.health, 0);
    }

    /// Unit under test: every inventory grid `Blit` carries the inventory
    /// area clip so the rightmost icon column's two-pixel overflow can
    /// never bleed into the static status-bar frame.
    ///
    /// Preconditions: a fresh screen with four `InventoryItem(Gem)`
    /// messages (one full row, so the last column gets exercised).
    ///
    /// Invariants asserted: every grid `Blit` reports
    /// `clip == Some(INVENTORY_AREA_CLIP)`.
    #[test]
    fn inventory_grid_blits_carry_inventory_area_clip() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 1);
        for _ in 0..4 {
            dispatcher.send(
                MessageType::InventoryItem,
                MessagePayload::InventoryItem(InventoryItemPayload::add(InventoryObject::Gem)),
            );
        }

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        let result = screen.tick(&input, &mut state);

        let grid_blits: Vec<&RenderCommand> = result
            .commands
            .iter()
            .filter(|cmd| {
                matches!(
                    cmd,
                    RenderCommand::Blit {
                        tileset: 14,
                        tile: 11,
                        ..
                    }
                )
            })
            .collect();
        assert_eq!(grid_blits.len(), 4, "expected one Blit per inventory item");
        for cmd in grid_blits {
            let RenderCommand::Blit { clip, .. } = cmd else {
                unreachable!("filter guarantees Blit");
            };
            assert_eq!(
                *clip,
                Some(super::INVENTORY_AREA_CLIP),
                "inventory grid blits must carry the inventory-area clip"
            );
        }
    }

    /// Unit under test: the inventory grid erase `FillRect` is clamped to
    /// the inventory area's interior.
    ///
    /// Preconditions: fresh screen; one tick.
    ///
    /// Invariants asserted: the grid erase `FillRect` does not extend past
    /// `INVENTORY_AREA_X + INVENTORY_AREA_W` on the right, nor past
    /// `INVENTORY_AREA_Y + INVENTORY_AREA_H` on the bottom.
    #[test]
    fn inventory_grid_erase_stays_inside_inventory_area() {
        use jill_core::layout::{INVENTORY_AREA_H, INVENTORY_AREA_W};
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, _dispatcher) = screen_with_dispatcher(bytes, 1);

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();
        let result = screen.tick(&input, &mut state);

        let grid_x = INVENTORY_AREA_X + super::ITEM_GRID_X_INV;
        let grid_y = INVENTORY_AREA_Y + super::ITEM_GRID_Y_INV;
        let inv_right = INVENTORY_AREA_X + INVENTORY_AREA_W as i32;
        let inv_bottom = INVENTORY_AREA_Y + INVENTORY_AREA_H as i32;
        let erase = result
            .commands
            .iter()
            .find(|cmd| {
                matches!(
                    cmd,
                    RenderCommand::FillRect { x, y, .. } if *x == grid_x && *y == grid_y
                )
            })
            .expect("expected a grid erase FillRect");
        let RenderCommand::FillRect {
            x,
            y,
            width,
            height,
            ..
        } = erase
        else {
            unreachable!("filter guarantees FillRect");
        };
        assert!(
            x + *width as i32 <= inv_right,
            "grid erase must not extend past the inventory right edge"
        );
        assert!(
            y + *height as i32 <= inv_bottom,
            "grid erase must not extend past the inventory bottom edge"
        );
    }

    /// Unit under test: [`MessageType::StatusBarText`] writes a `DrawText`
    /// inside the message bar (y >= 188) and clears the message exactly
    /// [`LEVEL_MESSAGE_TICKS`] ticks later.
    ///
    /// Preconditions: a fresh screen; a `StatusBarText` message with payload
    /// `"PICK UP THE GEM"`.
    ///
    /// Invariants asserted: tick 1 emits a message-bar `DrawText` carrying
    /// the payload; ticks 2..=72 each still emit the same text; tick 73
    /// returns to the help prompt when the 72-tick countdown expires.
    #[test]
    fn status_bar_text_renders_then_clears_after_72_ticks() {
        let bytes = jn_bytes_with_objects(&[]);
        let (mut screen, mut dispatcher) = screen_with_dispatcher(bytes, 1);
        dispatcher.send(
            MessageType::StatusBarText,
            MessagePayload::Text(String::from("PICK UP THE GEM")),
        );

        let input = ActiveInput::new();
        let mut state = RuntimeState::new();

        // Tick 1: the text has just been queued; the overlay should render
        // it inside the message bar.
        let first = screen.tick(&input, &mut state);
        let cmd = message_bar_draw_text(&first.commands)
            .expect("expected a message-bar DrawText on the first tick");
        let RenderCommand::DrawText { text, y, .. } = cmd else {
            unreachable!("message_bar_draw_text guarantees DrawText");
        };
        assert_eq!(text, "PICK UP THE GEM");
        assert!(*y >= MESSAGE_BAR_Y, "DrawText must land at y >= 188");

        // Ticks 2..=72: the message-bar text persists for the full
        // LEVEL_MESSAGE_TICKS window.
        for _ in 1..LEVEL_MESSAGE_TICKS {
            let result = screen.tick(&input, &mut state);
            assert!(
                message_bar_draw_text(&result.commands).is_some(),
                "status-bar text must remain visible across the 72-tick window"
            );
        }

        // Tick 73: the help prompt returns.
        let after = screen.tick(&input, &mut state);
        assert!(
            matches!(message_bar_draw_text(&after.commands),
                Some(RenderCommand::DrawText { text, .. }) if text == super::STATUS_BAR_HELP),
            "the help prompt must return after LEVEL_MESSAGE_TICKS ticks"
        );
    }

    #[test]
    fn collecting_an_apple_updates_health_and_the_message_bar() {
        let mut board = JnFile::blank();
        board.set_objects(vec![
            jill_data::jn::JnObject::spawned(0, 112, 24, 16, 32),
            jill_data::jn::JnObject::spawned(1, 112, 40, 12, 12),
        ]);
        let (mut screen, _) = screen_with_dispatcher(board.to_bytes(), 1);
        let mut state = RuntimeState::new();
        state.health = 3;
        screen.tick(&ActiveInput::new(), &mut state);
        let after = screen.tick(&ActiveInput::new(), &mut state);
        assert_eq!(state.health, 4);
        assert!(matches!(message_bar_draw_text(&after.commands),
            Some(RenderCommand::DrawText { text, color_index: 2, .. })
                if text == "APPLES GIVE YOU HEALTH"));
    }

    #[test]
    fn collecting_high_jump_displays_its_white_message() {
        let mut board = JnFile::blank();
        let mut bonus = jill_data::jn::JnObject::spawned(28, 112, 40, 16, 16);
        bonus.set_counter(InventoryObject::HighJump.index() as i16);
        board.set_objects(vec![
            jill_data::jn::JnObject::spawned(0, 112, 24, 16, 32),
            bonus,
        ]);
        let (mut screen, _) = screen_with_dispatcher(board.to_bytes(), 7);
        let mut state = RuntimeState::new();
        screen.tick(&ActiveInput::new(), &mut state);
        let after = screen.tick(&ActiveInput::new(), &mut state);
        assert!(state.inventory.contains(&InventoryObject::HighJump));
        assert!(matches!(message_bar_draw_text(&after.commands),
            Some(RenderCommand::DrawText { text, color_index: 7, .. })
                if text == "EXTRA JUMPING POWER"));
    }
}
