//! Start menu screen handler backed by `INTRO.JN1`.
//!
//! Implements the episode-1 start menu described in
//! `StartMenuJill1Handler` and `start_menu.json` from the Java reference port.
//! The background is rendered from the INTRO.JN1 background layer at the
//! fixed viewport offset `(-1808, -864)`.  On top of the background a tileset-7
//! menu box is drawn, and within it the menu title, item list, and optional
//! overlays (info box, load-game) are rendered as `DrawText`/`FillRect`
//! commands.

use crate::screens::intro_background::{render_intro_background, render_intro_background_region};
use crate::screens::jn_object_layer::render_jn_object_layer;
use jill_core::layout::BLOCK_SIZE_I;
use jill_core::layout::{GAME_AREA_H, GAME_AREA_W, GAME_AREA_X, GAME_AREA_Y, SCREEN_WIDTH};
use jill_core::layout::{CONTROL_AREA_X, CONTROL_AREA_Y, INVENTORY_AREA_H, INVENTORY_AREA_W, INVENTORY_AREA_X, INVENTORY_AREA_Y};
use jill_core::runtime::RuntimeState;
use jill_core::{
    ActiveInput, ClipRect, FontSize, InputCommand, RenderCommand, ScreenHandler, ScreenTransition, TickResult,
};
use jill_data::cfg::CfgFile;
use jill_data::dma::DmaFile;
use jill_data::jn::JnFile;
use jill_data::sha::ShaFile;
use jill_data::vcl::VclFile;
use std::sync::LazyLock;

/// Embedded `start_menu.json` layout resource from the Java reference port.
const START_MENU_JSON: &str = include_str!("../../resources/start_menu.json");

/// Background viewport X offset from `StartMenuJill1Handler::centerScreen`.
///
/// `-(112 + 1) * 16 = -1808`.
const START_MENU_OFFSET_X: i32 = -1808;

/// Background viewport Y offset from `StartMenuJill1Handler::centerScreen`.
///
/// `-(53 + 1) * 16 = -864`.
const START_MENU_OFFSET_Y: i32 = -864;

/// Left edge of the info-box text in framebuffer pixels.
///
/// Matches `information_box.json` text origin (box `x` 92 + `offsetTextDrawX` 8).
const INFO_BOX_TEXT_X: i32 = 100;

/// Top edge of the info-box first text line in framebuffer pixels.
const INFO_BOX_TEXT_Y: i32 = 44;

/// Vertical advance per info-box text line in pixels.
///
/// Matches the SHA font row height used by [`StartMenuScreen::render_menu_text`].
const INFO_BOX_LINE_HEIGHT: i32 = 8;

/// Maximum number of info-box text lines drawn before clipping.
///
/// Mirrors `nbLineDraw` from `information_box.json` so overflow lines beyond the
/// 106-pixel textarea height are dropped rather than running past the box.
const INFO_BOX_MAX_LINES: usize = 12;

/// Palette index used for info-box text.
///
/// Matches `information_box.json` `textColor`.
const INFO_BOX_TEXT_COLOR: u8 = 7;

/// Which optional overlay is currently drawn over the base menu.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Overlay {
    /// No overlay active; base menu is displayed.
    None,
    /// Instructions info-box overlay (VCL entry 0 text).
    InfoBox,
    /// Load-game slot overlay.
    LoadGame,
}

/// One menu item parsed from `start_menu.json`.
#[derive(Clone, Debug)]
struct MenuItem {
    /// Display text.
    text: String,
    /// Palette color index for the item text.
    color: u8,
    /// Action value used to determine the transition/overlay on confirmation.
    value: i32,
}

/// Parsed `start_menu.json` layout used by `StartMenuScreen`.
struct MenuLayout {
    /// Menu box top-left X in framebuffer pixel coordinates.
    x: i32,
    /// Menu box top-left Y in framebuffer pixel coordinates.
    y: i32,
    /// Pixel columns per text character (from `textX` * BLOCK_SIZE in practice,
    /// but treated here as absolute pixel position of the first text column).
    text_col_px: i32,
    /// Pixel rows per text line.
    text_row_px: i32,
    /// Number of leading space characters before each item text string.
    nb_space_before: usize,
    /// Menu title settings (color + text).
    title_color: u8,
    /// Menu title text.
    title_text: String,
    /// All menu items in source order.
    items: Vec<MenuItem>,
    // --- Tile references for the menu box frame ---
    /// Tileset index for all menu box tiles.
    frame_tileset: u8,
    /// Top-right corner tile.
    right_upper: u16,
    /// Top-left corner tile.
    left_upper: u16,
    /// Bottom-right corner tile.
    right_lower: u16,
    /// Bottom-left corner tile.
    left_lower: u16,
    /// Top edge tile.
    upper_bar: u16,
    /// Bottom edge tile.
    lower_bar: u16,
    /// Right edge tile.
    right_bar: u16,
    /// Left edge tile.
    left_bar: u16,
    /// Interior fill tile.
    back_image: u16,
}

/// Number of animation frames in the menu cursor.
///
/// Mirrors `AbstractMenu.NB_CURSOR_IMAGE` from the Java reference: the
/// small SHA font carries an eight-frame diamond/spinner animation at
/// codepoints `\u{0001}..=\u{0008}` that the cursor cycles through.
const MENU_CURSOR_FRAMES: u8 = 8;

/// Palette index used for the menu cursor.
///
/// Matches `TextManager.COLOR_WHITE` in the Java reference: the cursor is
/// always drawn white regardless of the highlighted row's text color.
const MENU_CURSOR_COLOR: u8 = 7;

/// Pixel size of one menu box frame tile.
///
/// The shipped `start_menu.json` references tiles from `JILL1.SHA` tileset
/// 7, whose corner / bar / fill tiles are all 8x8.  The previous menu box
/// renderer stepped through positions at the 16-pixel block size and left
/// 8-pixel gaps between every tile; the original DOS layout draws them
/// adjacent at 8-pixel stride.
const MENU_FRAME_TILE_SIZE: i32 = 8;

/// Lazily parsed `start_menu.json` layout, loaded once on first access.
static MENU_LAYOUT: LazyLock<MenuLayout> = LazyLock::new(parse_menu_layout);

/// Full start menu screen handler.
///
/// Owns the `INTRO.JN1`, `JILL.DMA`, `JILL1.VCL`, and `JILL1.CFG` data needed
/// to render the background, menu box, overlays, and high-score panel. Data is
/// cloned from the asset cache once on construction and held for the lifetime of
/// the screen.
pub struct StartMenuScreen {
    /// Parsed `INTRO.JN1` for background rendering.
    intro: JnFile,
    /// Active episode's intro-level JN filename (e.g. `INTRO.JN1`), used by the
    /// `Ctrl+P` cheat to play the intro level on the correct episode.
    intro_file: String,
    /// Parsed `JILL.DMA` for map-code to tile lookup.
    dma: DmaFile,
    /// Parsed `JILL1.VCL` for the info-box overlay text.
    vcl: VclFile,
    /// Parsed `JILL1.CFG` for high scores and save-slot names.
    cfg: CfgFile,
    /// Currently selected menu item index (0-based).
    selected: usize,
    /// Active overlay rendered above the base menu.
    overlay: Overlay,
    /// Current frame in the menu cursor animation (`0..MENU_CURSOR_FRAMES`).
    ///
    /// Advanced once per tick to match `AbstractMenu.drawCursor`'s
    /// `cursorIndex++` increment in the Java reference.
    cursor_index: u8,
    /// Jill-portrait tile layout (`compute_portrait_tiles`, the DOS 16-pixel grid).
    portrait_tiles: [(i32, i32, u16); 16],
    /// Highlighted save slot in the load-game overlay (`0`-based).
    load_cursor: usize,
    /// First visible row of the scrollable instructions.
    info_scroll: usize,
    /// Input set held during the previous tick.  Menu input is latched to the
    /// per-command rising edge (only keys *newly* pressed this tick act), so one
    /// key press performs exactly one action: held keys do not repeat, and
    /// Escape cannot dismiss an overlay and then quit on the same hold.  Keeping
    /// the full set (rather than a single "any key" flag) lets an independent
    /// key still register while another is held.
    prev_input: ActiveInput,
}

impl StartMenuScreen {
    /// Creates the start menu screen from pre-loaded episode data.
    ///
    /// `sha` is consumed only to derive the Jill-portrait tile layout; the
    /// caller retains ownership of the file. `intro_file` is the active episode's
    /// intro-level JN filename ([`Episode::intro_jn`](jill_data::episode::Episode::intro_jn)).
    pub fn new(
        intro: JnFile,
        intro_file: String,
        dma: DmaFile,
        vcl: VclFile,
        cfg: CfgFile,
        sha: &ShaFile,
    ) -> Self {
        let portrait_tiles = compute_portrait_tiles(sha);
        Self {
            intro,
            intro_file,
            dma,
            vcl,
            cfg,
            selected: 0,
            overlay: Overlay::None,
            cursor_index: 0,
            portrait_tiles,
            load_cursor: 0,
            info_scroll: 0,
            prev_input: ActiveInput::new(),
        }
    }
}

impl ScreenHandler for StartMenuScreen {
    /// Requests the soundtrack declared in the title screen's loaded board.
    fn music_track(&self) -> Option<&str> {
        super::first_music_track(&self.intro)
    }

    /// Renders one start-menu tick, processes input, and optionally transitions.
    fn tick(&mut self, input: &ActiveInput, _state: &mut RuntimeState) -> TickResult {
        let transition = self.process_input(input);
        let commands = self.render_frame();
        self.cursor_index = (self.cursor_index + 1) % MENU_CURSOR_FRAMES;
        TickResult {
            commands,
            transition,
            sound_events: Vec::new(),
        }
    }

    /// Expanded 16:9 title screen.
    ///
    /// The INTRO scene was authored for the 232-pixel game area: a wall
    /// closes it on the left and the board ends 8 pixels past its right
    /// edge. The original view is kept in place and shown out to the board
    /// edge, and the remaining width continues the closing cliff by
    /// repeating the board's last [`WIDE_REPEAT_COLUMNS`] tile columns at a
    /// tile-aligned seam. HUD, menu and overlays stay where the original
    /// draws them.
    fn widescreen_frame(
        &self,
        commands: &[RenderCommand],
        _phase: f64,
        _run_direction: i32,
    ) -> Option<Vec<RenderCommand>> {
        let own = self.render_frame().len();
        let prefix = commands.len().checked_sub(own)?;
        let extra = jill_render::WIDE_FRAMEBUFFER_WIDTH as u32 - SCREEN_WIDTH;
        let width = GAME_AREA_W + extra;
        let right = GAME_AREA_X + width as i32;
        let board_end = self.intro.background().width() as i32 * BLOCK_SIZE_I;
        let mut rendered = super::level_screen::wide_hud(&commands[..prefix], extra);
        rendered.push(RenderCommand::FillRect {
            x: GAME_AREA_X,
            y: GAME_AREA_Y,
            width,
            height: GAME_AREA_H,
            color: 0,
        });
        // Original view, now running out to the board's right edge.
        let edge_x = (GAME_AREA_X + board_end + START_MENU_OFFSET_X).min(right);
        rendered.extend(render_intro_background_region(
            &self.intro,
            &self.dma,
            START_MENU_OFFSET_X,
            START_MENU_OFFSET_Y,
            ClipRect {
                x: GAME_AREA_X,
                y: GAME_AREA_Y,
                width: (edge_x - GAME_AREA_X) as u32,
                height: GAME_AREA_H,
            },
        ));
        // Continue with repeated copies of the closing columns.
        let repeat_px = WIDE_REPEAT_COLUMNS * BLOCK_SIZE_I;
        let mut x = edge_x;
        while x < right {
            rendered.extend(render_intro_background_region(
                &self.intro,
                &self.dma,
                -(board_end - repeat_px),
                START_MENU_OFFSET_Y,
                ClipRect {
                    x,
                    y: GAME_AREA_Y,
                    width: (right - x).min(repeat_px) as u32,
                    height: GAME_AREA_H,
                },
            ));
            x += repeat_px;
        }
        rendered.extend(render_jn_object_layer(
            &self.intro,
            START_MENU_OFFSET_X,
            START_MENU_OFFSET_Y,
        ));
        rendered.extend(self.render_ui_layers());
        Some(rendered)
    }
}

impl StartMenuScreen {
    /// Processes the active input set and updates overlay/selection/transition.
    ///
    /// Menu input is latched to the **per-command rising edge**: only keys that
    /// are newly pressed this tick (held last tick = ignored) drive actions.
    /// This stops a held arrow from scrolling rapidly and stops a held Escape
    /// from dismissing an overlay and then quitting on the same press, while
    /// still letting an independent key register when another is held.
    fn process_input(&mut self, input: &ActiveInput) -> Option<ScreenTransition> {
        // Keys newly pressed this tick: the current set minus what was held last
        // tick.  All command checks below run against this rising-edge set.
        let pressed: ActiveInput = input.difference(&self.prev_input).copied().collect();
        self.prev_input = input.clone();
        if pressed.is_empty() {
            return None;
        }
        let input = &pressed;

        if self.overlay == Overlay::InfoBox {
            if input.contains(&InputCommand::Up) {
                self.info_scroll = self.info_scroll.saturating_sub(1);
            } else if input.contains(&InputCommand::Duck) {
                let end = self
                    .instructions_text()
                    .lines()
                    .count()
                    .saturating_sub(INFO_BOX_MAX_LINES);
                self.info_scroll = (self.info_scroll + 1).min(end);
            } else if input.contains(&InputCommand::MoveLeft) {
                self.info_scroll = self.info_scroll.saturating_sub(INFO_BOX_MAX_LINES);
            } else if input.contains(&InputCommand::MoveRight) {
                let end = self
                    .instructions_text()
                    .lines()
                    .count()
                    .saturating_sub(INFO_BOX_MAX_LINES);
                self.info_scroll = (self.info_scroll + INFO_BOX_MAX_LINES).min(end);
            } else {
                self.overlay = Overlay::None;
            }
            return None;
        }

        // Escape / Pause dismisses the load-game overlay, or quits the game.
        if input.contains(&InputCommand::Pause) {
            if self.overlay == Overlay::LoadGame {
                self.overlay = Overlay::None;
                return None;
            }
            return Some(ScreenTransition::Quit);
        }

        // Q key quits directly.
        if input.contains(&InputCommand::Quit) {
            return Some(ScreenTransition::Quit);
        }

        // Load-game overlay: navigate the save slots and confirm to load.
        if self.overlay == Overlay::LoadGame {
            let slot_count = self.cfg.save_slots().len().max(1);
            if input.contains(&InputCommand::Confirm) || input.contains(&InputCommand::Jump) {
                let slot = self.load_cursor;
                self.overlay = Overlay::None;
                return Some(ScreenTransition::PerformLoad { slot });
            }
            if input.contains(&InputCommand::Up) || input.contains(&InputCommand::PrevInventory) {
                self.load_cursor = (self.load_cursor + slot_count - 1) % slot_count;
            } else if input.contains(&InputCommand::Duck)
                || input.contains(&InputCommand::NextInventory)
            {
                self.load_cursor = (self.load_cursor + 1) % slot_count;
            }
            return None;
        }

        // Ctrl+P / Ctrl+E: title-screen cheats. Ctrl (ThrowItem) deliberately
        // does not confirm the menu (see the confirm block below), so these
        // chords are the only thing a held Ctrl triggers here.
        if input.contains(&InputCommand::PlayIntro) {
            return Some(ScreenTransition::Level {
                file: self.intro_file.clone(),
                number: 0,
            });
        }
        if input.contains(&InputCommand::EnterEditor) {
            return Some(ScreenTransition::Editor);
        }

        let layout = &*MENU_LAYOUT;
        if layout.items.is_empty() {
            return None;
        }

        // Enter or Jump (Space / Shift) confirms selection. Ctrl/Alt (ThrowItem) must
        // NOT confirm here: Ctrl is the modifier for the Ctrl+E / Ctrl+P
        // title-screen cheats, and a bare Ctrl press lands one tick before the
        // chord forms, so treating it as confirm would select "play" before the
        // editor / intro chord could ever register. (In-game ThrowItem still
        // throws the knife - that path is unaffected.)
        if input.contains(&InputCommand::Confirm) || input.contains(&InputCommand::Jump) {
            return self.apply_value(layout.items[self.selected].value);
        }

        // Navigate up: ArrowUp or Backspace.
        if input.contains(&InputCommand::Up) || input.contains(&InputCommand::PrevInventory) {
            let len = layout.items.len();
            self.selected = (self.selected + len - 1) % len;
            return None;
        }

        // Navigate down: ArrowDown or Tab.
        if input.contains(&InputCommand::Duck) || input.contains(&InputCommand::NextInventory) {
            self.selected = (self.selected + 1) % layout.items.len();
            return None;
        }

        None
    }

    /// Applies a confirmed menu item value, returning the resulting transition or
    /// updating the overlay state.
    fn apply_value(&mut self, value: i32) -> Option<ScreenTransition> {
        match value {
            0 => Some(ScreenTransition::Map),
            1 => {
                self.overlay = Overlay::LoadGame;
                self.load_cursor = 0;
                None
            }
            2 => Some(ScreenTransition::Story),
            3 => {
                self.info_scroll = 0;
                self.overlay = Overlay::InfoBox;
                None
            }
            4 => Some(ScreenTransition::OrderingInfo),
            5 => Some(ScreenTransition::Credits),
            6 => Some(ScreenTransition::Demo),
            7 => Some(ScreenTransition::Noisemaker),
            9 => Some(ScreenTransition::Quit),
            _ => None,
        }
    }

    /// Renders all layers for one frame: background → menu box → text →
    /// high-score panel → active overlay.
    fn render_frame(&self) -> Vec<RenderCommand> {
        let mut commands = render_intro_background(
            &self.intro,
            &self.dma,
            START_MENU_OFFSET_X,
            START_MENU_OFFSET_Y,
        );
        commands.extend(render_jn_object_layer(
            &self.intro,
            START_MENU_OFFSET_X,
            START_MENU_OFFSET_Y,
        ));
        commands.extend(self.render_ui_layers());
        commands
    }

    /// Menu box, text, high scores, portrait and the active overlay.
    fn render_ui_layers(&self) -> Vec<RenderCommand> {
        let mut commands = self.render_menu_box();
        commands.extend(self.render_menu_text());
        commands.extend(self.render_high_score_panel());
        commands.extend(render_jill_portrait(&self.portrait_tiles));
        match self.overlay {
            Overlay::InfoBox => commands.extend(self.render_info_box()),
            Overlay::LoadGame => commands.extend(self.render_load_game()),
            Overlay::None => {}
        }
        commands
    }

    /// Emits `Blit` commands for the tileset-7 menu box frame.
    ///
    /// Mirrors `AbstractStdMenu.drawPicture` from the Java reference: the box
    /// holds `items.len() + 5` total cell rows (`NB_BORDER` + items) and
    /// `max(title, longest item + nbSpaceBefore) + 1` total cell columns, with
    /// the outer cells reserved for the corner / bar frame tiles.  Positioned
    /// at `(layout.x, layout.y)` in framebuffer space.
    fn render_menu_box(&self) -> Vec<RenderCommand> {
        let layout = &*MENU_LAYOUT;
        let ts = layout.frame_tileset;
        let step = MENU_FRAME_TILE_SIZE;
        let left = layout.x;
        let top = layout.y;
        // Match Java's `calculateWidthMinimum() + 1` and
        // `NB_BORDER + items.size()` so the frame sits exactly where the small
        // body font lays out the title + items, with the cursor and the four
        // leading spaces accounted for.
        let title_chars = layout.title_text.chars().count();
        let max_item_chars = layout
            .items
            .iter()
            .map(|it| it.text.chars().count() + layout.nb_space_before)
            .max()
            .unwrap_or(0);
        let max_chars = title_chars.max(max_item_chars) as i32;
        let inner_cols = (max_chars - 1).max(1);
        let inner_rows = layout.items.len() as i32 + 3;
        let right = left + (inner_cols + 1) * step;
        let bottom = top + (inner_rows + 1) * step;

        let mut commands = vec![
            blit(ts, layout.left_upper, left, top),
            blit(ts, layout.right_upper, right, top),
            blit(ts, layout.left_lower, left, bottom),
            blit(ts, layout.right_lower, right, bottom),
        ];

        // Top and bottom edge bars.
        for col in 1..=inner_cols {
            let x = left + col * step;
            commands.push(blit(ts, layout.upper_bar, x, top));
            commands.push(blit(ts, layout.lower_bar, x, bottom));
        }

        // Left and right edge bars, and interior fill.
        for row in 1..=inner_rows {
            let y = top + row * step;
            commands.push(blit(ts, layout.left_bar, left, y));
            commands.push(blit(ts, layout.right_bar, right, y));
            for col in 1..=inner_cols {
                commands.push(blit(ts, layout.back_image, left + col * step, y));
            }
        }

        commands
    }

    /// Emits `DrawText` commands for the menu title and item list.
    ///
    /// Mirrors `AbstractStdMenu.drawPicture` + `AbstractMenu.drawCursor` from
    /// the Java reference:
    ///
    /// * Body text for every item is drawn at `(textX + nbSpaceBefore * 6,
    ///   textY + (i + 1) * 8)` in its configured palette color, with the four
    ///   leading spaces baked into the string so the renderer's per-glyph
    ///   `cursor_x` advance lands the text at the same column the original
    ///   used.
    /// * The cursor for the selected row is drawn as a separate, always-white
    ///   glyph at one space-width past the body's left edge, cycling through
    ///   the eight-frame animation at codepoints `0x01..=0x08`.
    fn render_menu_text(&self) -> Vec<RenderCommand> {
        let layout = &*MENU_LAYOUT;
        let base_x = layout.x + layout.text_col_px;
        let base_y = layout.y + layout.text_row_px;
        let line_h = 8_i32; // SHA font renders at 8 px per row.

        let mut commands = vec![RenderCommand::DrawText {
            text: layout.title_text.clone(),
            x: base_x,
            y: base_y,
            color_index: layout.title_color,
            font: FontSize::Small,
        }];

        let spaces = " ".repeat(layout.nb_space_before);
        let cursor_char =
            char::from_u32(u32::from(self.cursor_index % MENU_CURSOR_FRAMES) + 1).unwrap_or(' ');
        for (index, item) in layout.items.iter().enumerate() {
            let y = base_y + line_h + index as i32 * line_h;
            commands.push(RenderCommand::DrawText {
                text: format!("{spaces}{}", item.text),
                x: base_x,
                y,
                color_index: item.color,
                font: FontSize::Small,
            });
            if index == self.selected {
                // Leading space pushes the cursor glyph one column past
                // `base_x`, matching `posCursorX = textX + fontSize` in
                // the Java reference without exposing per-glyph pixel
                // widths to this caller.
                commands.push(RenderCommand::DrawText {
                    text: format!(" {cursor_char}"),
                    x: base_x,
                    y,
                    color_index: MENU_CURSOR_COLOR,
                    font: FontSize::Small,
                });
            }
        }

        commands
    }

    /// Emits commands for the high-score panel rendered in the control area.
    fn render_high_score_panel(&self) -> Vec<RenderCommand> {
        let mut commands = vec![RenderCommand::FillRect {
            x: CONTROL_AREA_X,
            y: CONTROL_AREA_Y,
            width: 64,
            height: 85,
            color: 8,
        }];
        commands.push(RenderCommand::DrawText {
            text: String::from("HI SCORES"),
            x: CONTROL_AREA_X + 5,
            y: CONTROL_AREA_Y + 2,
            color_index: 4,
            font: FontSize::Small,
        });
        // Thin separator line under the HI SCORES header, mirroring the
        // dark red rule in the reference screenshot.
        commands.push(RenderCommand::FillRect {
            x: CONTROL_AREA_X + 2,
            y: CONTROL_AREA_Y + 9,
            width: 60,
            height: 1,
            color: 4,
        });

        // Layout: name column on the left (greenish color 2), score
        // column on the right (orange-ish color 6).  `JILL1.CFG` carries
        // 10 slots; render up to the panel's vertical capacity at a
        // 6-pixel row pitch (the small-font row height).
        const ROW_HEIGHT: i32 = 6;
        const MAX_ROWS: usize = 8;
        for (index, entry) in self.cfg.high_scores().iter().take(MAX_ROWS).enumerate() {
            let y = CONTROL_AREA_Y + 12 + index as i32 * ROW_HEIGHT;
            commands.push(RenderCommand::DrawText {
                text: entry.name().to_string(),
                x: CONTROL_AREA_X + 2,
                y,
                color_index: 2,
                font: FontSize::Small,
            });
            commands.push(RenderCommand::DrawText {
                text: format!("{}", entry.score()),
                x: CONTROL_AREA_X + 40,
                y,
                color_index: 6,
                font: FontSize::Small,
            });
        }

        commands
    }

    fn instructions_text(&self) -> &str {
        self.vcl
            .text_entries()
            .iter()
            .find(|e| e.index() == 0)
            .or_else(|| self.vcl.text_entries().first())
            .map(|e| e.text())
            .unwrap_or("")
            .trim_end_matches('\u{001a}')
    }

    /// Renders the visible VCL lines, interpreting the leading color digit.
    fn render_info_box(&self) -> Vec<RenderCommand> {
        let text = self.instructions_text();
        let mut commands = vec![RenderCommand::FillRect {
            x: 92,
            y: 32,
            width: 190,
            height: 130,
            color: 1,
        }];
        for (line_index, line) in text
            .lines()
            .skip(self.info_scroll)
            .take(INFO_BOX_MAX_LINES)
            .enumerate()
        {
            let (color_index, line) = match line.as_bytes().first() {
                Some(b'0'..=b'7') => (line.as_bytes()[0] - b'0', &line[1..]),
                _ => (INFO_BOX_TEXT_COLOR, line),
            };
            commands.push(RenderCommand::DrawText {
                text: line.to_string(),
                x: INFO_BOX_TEXT_X,
                y: INFO_BOX_TEXT_Y + (line_index as i32) * INFO_BOX_LINE_HEIGHT,
                color_index,
                font: FontSize::Small,
            });
        }
        commands.push(RenderCommand::DrawText {
            text: "ARROWS SCROLL   ESC BACK".to_owned(),
            x: INFO_BOX_TEXT_X,
            y: 145,
            color_index: 6,
            font: FontSize::Small,
        });
        commands
    }

    /// Emits commands for the load-game slot overlay.
    ///
    /// Displays all save slot names from `JILL1.CFG`. Escape dismisses the
    /// overlay; slot selection is deferred to a child issue.
    fn render_load_game(&self) -> Vec<RenderCommand> {
        let mut commands = vec![RenderCommand::FillRect {
            x: 124,
            y: 36,
            width: 132,
            height: 120,
            color: 1,
        }];
        commands.push(RenderCommand::DrawText {
            text: String::from("LOAD GAME"),
            x: 136,
            y: 40,
            color_index: 2,
            font: FontSize::Big,
        });
        for (index, slot) in self.cfg.save_slots().iter().enumerate() {
            let marker = if index == self.load_cursor { ">" } else { " " };
            let name = if slot.name().trim().is_empty() {
                "[EMPTY]"
            } else {
                slot.name()
            };
            commands.push(RenderCommand::DrawText {
                text: format!("{marker} {} {name}", index + 1),
                x: 132,
                y: 56 + index as i32 * 12,
                // Highlight the selected slot (brighter) vs the rest.
                color_index: if index == self.load_cursor { 6 } else { 3 },
                font: FontSize::Small,
            });
        }
        commands
    }
}

/// Tileset entry index that carries the Jill face portrait tiles in
/// `JILL1.SHA`.
///
/// REVERSE-ENGINEERED: design choice from the Java reference's
/// `status_bar_vga.json` `imagesInvenroy` array. Not derivable from SHA
/// structure; future engine config file should expose this.
const PORTRAIT_TILESET: u8 = 24;

/// Board tile columns repeated to fill the 16:9 title screen's extra width.
const WIDE_REPEAT_COLUMNS: i32 = 7;

/// DOS face layout (`drawshape(statvp, facetable*0x100 + i + 0x4000, (i&3)<<4, (i>>2)<<4)`): a plain 16-pixel grid.
fn compute_portrait_tiles(_sha: &ShaFile) -> [(i32, i32, u16); 16] {
    std::array::from_fn(|i| (((i & 3) << 4) as i32, ((i >> 2) << 4) as i32, i as u16))
}

/// Emits the 16 portrait blits for the inventory area.
///
/// Translates the inventory-area-relative offsets in `portrait_tiles` into
/// framebuffer coordinates via [`INVENTORY_AREA_X`] / [`INVENTORY_AREA_Y`].
fn render_jill_portrait(portrait_tiles: &[(i32, i32, u16); 16]) -> Vec<RenderCommand> {
    portrait_tiles
        .iter()
        .map(|(dx, dy, tile)| RenderCommand::Blit {
            tileset: PORTRAIT_TILESET,
            tile: *tile,
            x: INVENTORY_AREA_X + dx,
            y: INVENTORY_AREA_Y + dy,
            // DOS shape bit 0x4000: opaque; drawn into statvp, so clipped to its box.
            opaque: true,
            clip: Some(ClipRect { x: INVENTORY_AREA_X, y: INVENTORY_AREA_Y, width: INVENTORY_AREA_W, height: INVENTORY_AREA_H }),
        })
        .collect()
}

/// Builds a framebuffer-absolute `Blit` command for the menu frame.
///
/// `start_menu.json` `x`/`y` are screen-absolute in the Java reference port:
/// `ClassicMenu` builds its picture into an off-screen buffer, and
/// `AbstractMenuJillLevel.paint()` draws that buffer with
/// `g.drawImage(menuPicture, menu.getX(), menu.getY())` directly into the
/// 320x200 framebuffer.  Do not offset by the game-area origin here.
fn blit(tileset: u8, tile: u16, x: i32, y: i32) -> RenderCommand {
    RenderCommand::Blit {
        tileset,
        tile,
        x,
        y,
        opaque: false,
        clip: None,
    }
}

/// Parses `start_menu.json` into a [`MenuLayout`].
///
/// # Panics
///
/// Panics if the embedded JSON is structurally invalid, because this is an
/// unrecoverable programming error (the JSON is compile-time embedded).
fn parse_menu_layout() -> MenuLayout {
    let value: serde_json::Value =
        serde_json::from_str(START_MENU_JSON).expect("embedded start_menu.json must be valid JSON");

    let get_i = |obj: &serde_json::Value, key: &str, default: i64| -> i32 {
        obj.get(key).and_then(|v| v.as_i64()).unwrap_or(default) as i32
    };
    let get_u = |obj: &serde_json::Value, key: &str, default: u64| -> u8 {
        obj.get(key).and_then(|v| v.as_u64()).unwrap_or(default) as u8
    };
    let get_str = |obj: &serde_json::Value, key: &str, default: &str| -> String {
        obj.get(key)
            .and_then(|v| v.as_str())
            .unwrap_or(default)
            .to_string()
    };
    let tile_ref = |key: &str| -> (u8, u16) {
        let obj = value.get(key);
        let ts = obj
            .and_then(|o| o.get("tileset"))
            .and_then(|v| v.as_u64())
            .unwrap_or(7) as u8;
        let tile = obj
            .and_then(|o| o.get("tile"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u16;
        (ts, tile)
    };

    let x = get_i(&value, "x", 72);
    let y = get_i(&value, "y", 64);
    // textX and textY in the JSON are pixel offsets inside the menu box.
    let text_col_px = get_i(&value, "textX", 0);
    let text_row_px = get_i(&value, "textY", 0);
    let nb_space_before = get_i(&value, "nbSpaceBefore", 0).max(0) as usize;

    let title_obj = value
        .get("title")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let title_color = get_u(&title_obj, "color", 7);
    let title_text = get_str(&title_obj, "text", "pick a choice :");

    let items = value
        .get("item")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|entry| MenuItem {
                    text: get_str(entry, "text", ""),
                    color: get_u(entry, "color", 7),
                    value: get_i(entry, "value", 0),
                })
                .collect()
        })
        .unwrap_or_default();

    // The shipped `start_menu.json` labels the left and right corner /
    // side-bar tiles with the wrong handedness compared to how the SHA
    // pixels actually render: `leftUpperCorner` carries the tile that
    // visually paints the top-RIGHT corner, `leftBar` carries the
    // right-side vertical bar, and so on.  Verified by inspecting the
    // pixel highlights on tileset 7 tiles 1-9 in the indexed atlas:
    // tile 1 has its lit edges on the top + left (top-left corner),
    // tile 3 on the top + right (top-right corner), tile 4's lit edge
    // is the left column (left vertical bar), tile 5's the right
    // column.  Pre-swap the assignments so the renderer can keep using
    // semantic field names.
    let (frame_tileset, left_upper) = tile_ref("rightUpperCorner");
    let (_, right_upper) = tile_ref("leftUpperCorner");
    let (_, left_lower) = tile_ref("rightLowerCorner");
    let (_, right_lower) = tile_ref("leftLowerCorner");
    let (_, upper_bar) = tile_ref("upperBar");
    let (_, lower_bar) = tile_ref("lowerBar");
    let (_, left_bar) = tile_ref("rightBar");
    let (_, right_bar) = tile_ref("leftBar");
    let back_image = value
        .get("backImage")
        .and_then(|o| o.get("tile"))
        .and_then(|v| v.as_u64())
        .unwrap_or(9) as u16;

    MenuLayout {
        x,
        y,
        text_col_px,
        text_row_px,
        nb_space_before,
        title_color,
        title_text,
        items,
        frame_tileset,
        right_upper,
        left_upper,
        right_lower,
        left_lower,
        upper_bar,
        lower_bar,
        right_bar,
        left_bar,
        back_image,
    }
}

#[cfg(test)]
mod tests {
    use jill_core::layout::{
        GAME_AREA_H, GAME_AREA_W, GAME_AREA_X, GAME_AREA_Y, SCREEN_WIDTH,
    };
    use super::StartMenuScreen;
    use jill_core::runtime::RuntimeState;
    use jill_core::{
        ActiveInput, InputCommand, RenderCommand, ScreenHandler, ScreenTransition,
    };
    use jill_data::cfg::CfgFile;
    use jill_data::dma::DmaFile;
    use jill_data::jn::JnFile;
    use jill_data::sha::ShaFile;
    use jill_data::vcl::VclFile;

    /// Minimal byte counts for synthetic fixture construction.
    const JN_MIN_BYTES: usize = 128 * 64 * 2 + 2 + 70;
    const VCL_MIN_BYTES: usize = 400 + 40 * 4 + 40 * 2;
    const CFG_MIN_BYTES: usize = 10 * 10 + 20 + 10 * 4 + 6 * 12 + 2 + 2 + 6 * 2 + 2 + 2 + 2;
    /// SHA header-only byte count (128 header entries × 4 bytes + 128 × 2-byte
    /// header tail) matching [`crate::asset_cache::AssetCache::synthetic`].
    const SHA_HEADER_BYTES: usize = 128 * 4 + 128 * 2;

    /// Builds a minimal all-zero `JnFile` for tests.
    fn zero_jn() -> JnFile {
        JnFile::from_bytes(vec![0u8; JN_MIN_BYTES]).expect("zero JN should parse")
    }

    /// Builds a minimal empty `DmaFile` for tests.
    fn empty_dma() -> DmaFile {
        DmaFile::from_bytes(vec![]).expect("empty DMA should parse")
    }

    /// Builds a minimal all-zero `ShaFile` (header only, zero tilesets) for
    /// tests that only need the start-menu screen to construct.
    fn zero_sha() -> ShaFile {
        ShaFile::from_bytes(vec![0u8; SHA_HEADER_BYTES]).expect("zero SHA should parse")
    }

    /// Builds a minimal all-zero `VclFile` for tests.
    fn zero_vcl() -> VclFile {
        VclFile::from_bytes(vec![0u8; VCL_MIN_BYTES]).expect("zero VCL should parse")
    }

    /// Builds a `VclFile` whose text entry 0 contains the supplied payload.
    ///
    /// The synthetic fixture writes the bytes at offset 700 (past the
    /// offset/length tables) and seeds slot 0's offset/length table entry to
    /// point at them, so `text_entries()` exposes one entry with `index() == 0`
    /// and the requested text.
    fn vcl_with_entry_zero(payload: &str) -> VclFile {
        let bytes = payload.as_bytes();
        let length = u16::try_from(bytes.len())
            .expect("VCL text fixture payload must fit in u16 (declared_length field is u16le)");
        let text_offset: usize = 700;
        let mut buf = vec![0u8; text_offset + bytes.len()];

        let offset_pos = 400_usize;
        buf[offset_pos..offset_pos + 4].copy_from_slice(&(text_offset as u32).to_le_bytes());

        let length_pos = 400_usize + 40 * 4;
        buf[length_pos..length_pos + 2].copy_from_slice(&length.to_le_bytes());

        buf[text_offset..text_offset + bytes.len()].copy_from_slice(bytes);

        VclFile::from_bytes(buf).expect("VCL fixture should parse")
    }

    /// Builds a minimal all-zero `CfgFile` for tests.
    fn zero_cfg() -> CfgFile {
        CfgFile::from_bytes(vec![0u8; CFG_MIN_BYTES], "JN1").expect("zero CFG should parse")
    }

    /// Creates a `StartMenuScreen` with all-zero synthetic fixtures.
    fn menu() -> StartMenuScreen {
        StartMenuScreen::new(
            zero_jn(),
            String::from("INTRO.JN1"),
            empty_dma(),
            zero_vcl(),
            zero_cfg(),
            &zero_sha(),
        )
    }

    /// The 16:9 title keeps the HUD prefix and the menu layers, fills the
    /// whole widened game area, and rejects command lists it did not make.
    #[test]
    fn widescreen_title_widens_the_game_area_and_keeps_the_menu() {
        let screen = menu();
        let hud = crate::status_bar::status_bar_commands();
        let mut commands = hud.clone();
        commands.extend(screen.render_frame());
        let wide = screen.widescreen_frame(&commands, 1.0, 0).expect("wide frame");
        let extra = jill_render::WIDE_FRAMEBUFFER_WIDTH as u32 - SCREEN_WIDTH;
        assert!(wide.contains(&RenderCommand::FillRect {
            x: GAME_AREA_X,
            y: GAME_AREA_Y,
            width: GAME_AREA_W + extra,
            height: GAME_AREA_H,
            color: 0,
        }));
        let ui = screen.render_ui_layers();
        assert_eq!(&wide[wide.len() - ui.len()..], ui.as_slice());
        assert!(screen.widescreen_frame(&hud[..1], 1.0, 0).is_none());
    }

    /// Presses one input for a single tick, then releases it with an empty
    /// tick. Menu input is latched to the rising edge (one key press performs
    /// exactly one action), so every distinct action in a test must be
    /// followed by a release before the next press registers. Returns the
    /// transition produced by the press tick.
    fn press(screen: &mut StartMenuScreen, cmd: InputCommand) -> Option<ScreenTransition> {
        let mut input = ActiveInput::new();
        input.insert(cmd);
        let transition = screen.tick(&input, &mut RuntimeState::new()).transition;
        screen.tick(&ActiveInput::new(), &mut RuntimeState::new());
        transition
    }

    /// Unit under test: `StartMenuScreen::tick` — confirms item 0 ("play") via
    /// Jump (Space) with the default selection already at index 0.
    ///
    /// Preconditions: fresh screen with `selected = 0` (default).
    ///
    /// Invariants asserted: a Jump confirm on item value 0 returns
    /// `ScreenTransition::Map`.
    #[test]
    fn confirm_play_item_transitions_to_map() {
        let mut screen = menu();
        let mut input = ActiveInput::new();
        input.insert(InputCommand::Jump);
        let result = screen.tick(&input, &mut RuntimeState::new());
        assert_eq!(result.transition, Some(ScreenTransition::Map));
    }

    #[test]
    fn enter_confirms_play_without_the_jump_command() {
        let mut screen = menu();
        let input = ActiveInput::from([InputCommand::Confirm]);
        assert_eq!(
            screen.tick(&input, &mut RuntimeState::new()).transition,
            Some(ScreenTransition::Map)
        );
    }

    /// Unit under test: a bare `ThrowItem` (Ctrl / Alt) does **not** confirm the
    /// menu, so a held Ctrl can form the `Ctrl+E` / `Ctrl+P` chord.
    ///
    /// Regression: Ctrl-down lands one tick before the chord; when ThrowItem
    /// confirmed the menu it selected "play" (-> Map) before `EnterEditor` /
    /// `PlayIntro` could register. Tick 1 (Ctrl alone) must not transition; tick
    /// 2 (chord complete) opens the editor.
    #[test]
    fn ctrl_alone_does_not_confirm_then_chord_opens_editor() {
        let mut screen = menu();

        // Tick 1: Ctrl down -> ThrowItem only. Must not select "play".
        let mut ctrl = ActiveInput::new();
        ctrl.insert(InputCommand::ThrowItem);
        assert_eq!(
            screen.tick(&ctrl, &mut RuntimeState::new()).transition,
            None,
            "bare Ctrl must not confirm the menu"
        );

        // Tick 2: E added -> the Ctrl+E chord opens the editor.
        let mut chord = ActiveInput::new();
        chord.insert(InputCommand::ThrowItem);
        chord.insert(InputCommand::EnterEditor);
        assert_eq!(
            screen.tick(&chord, &mut RuntimeState::new()).transition,
            Some(ScreenTransition::Editor)
        );
    }

    /// Unit under test: the `Ctrl+P` intro-play cheat on the base menu.
    ///
    /// Preconditions: no overlay; `InputCommand::PlayIntro` (the chord) pressed
    /// this tick, together with the `ThrowItem` that `Ctrl` also produces.
    ///
    /// Invariants asserted: it transitions straight to the playable intro level
    /// (`INTRO.JN1`); the also-held `ThrowItem` (Ctrl) no longer confirms the menu.
    #[test]
    fn ctrl_p_plays_the_intro_level() {
        let mut screen = menu();
        let mut input = ActiveInput::new();
        input.insert(InputCommand::PlayIntro);
        input.insert(InputCommand::ThrowItem);
        let result = screen.tick(&input, &mut RuntimeState::new());
        assert_eq!(
            result.transition,
            Some(ScreenTransition::Level {
                file: String::from("INTRO.JN1"),
                number: 0,
            })
        );
    }

    /// Unit under test: the `Ctrl+E` editor cheat on the base menu.
    ///
    /// Preconditions: no overlay; `InputCommand::EnterEditor` (the chord) pressed
    /// this tick, together with the `ThrowItem` that `Ctrl` also produces.
    ///
    /// Invariants asserted: it transitions to `ScreenTransition::Editor`; the
    /// also-held `ThrowItem` (Ctrl) no longer confirms the menu.
    #[test]
    fn ctrl_e_opens_the_editor() {
        let mut screen = menu();
        let mut input = ActiveInput::new();
        input.insert(InputCommand::EnterEditor);
        input.insert(InputCommand::ThrowItem);
        let result = screen.tick(&input, &mut RuntimeState::new());
        assert_eq!(result.transition, Some(ScreenTransition::Editor));
    }

    /// Unit under test: Escape (`InputCommand::Pause`) quits from the start menu.
    ///
    /// Preconditions: no overlay active.
    ///
    /// Invariants asserted: `ScreenTransition::Quit` is returned.
    #[test]
    fn escape_quits_from_base_menu() {
        let mut screen = menu();
        let mut input = ActiveInput::new();
        input.insert(InputCommand::Pause);
        let result = screen.tick(&input, &mut RuntimeState::new());
        assert_eq!(result.transition, Some(ScreenTransition::Quit));
    }

    /// Unit under test: the per-command rising-edge latch acts on keys newly
    /// pressed this tick even while an unrelated key is still held.
    ///
    /// Preconditions: ArrowDown held for one tick, then Escape pressed while
    /// ArrowDown is still held.
    ///
    /// Invariants asserted: the still-held ArrowDown does not repeat (no extra
    /// navigation), and the newly pressed Escape registers as `Quit`.
    #[test]
    fn held_key_does_not_block_an_independent_key() {
        let mut screen = menu();

        // Tick 1: ArrowDown held alone.
        let mut down = ActiveInput::new();
        down.insert(InputCommand::Duck);
        assert_eq!(
            screen.tick(&down, &mut RuntimeState::new()).transition,
            None
        );

        // Tick 2: Escape pressed while ArrowDown is still held. ArrowDown is no
        // longer a rising edge (held last tick), but Escape is new and quits.
        let mut down_and_esc = ActiveInput::new();
        down_and_esc.insert(InputCommand::Duck);
        down_and_esc.insert(InputCommand::Pause);
        assert_eq!(
            screen
                .tick(&down_and_esc, &mut RuntimeState::new())
                .transition,
            Some(ScreenTransition::Quit)
        );
    }

    /// Unit under test: Escape (`InputCommand::Pause`) with an active load-game
    /// overlay dismisses the overlay rather than quitting.
    ///
    /// Preconditions: navigate to item 1 ("restore") and confirm it to open the
    /// load-game overlay.
    ///
    /// Invariants asserted: first Escape dismisses the overlay (no transition);
    /// second Escape quits.
    #[test]
    fn escape_dismisses_load_game_overlay_before_quit() {
        let mut screen = menu();
        open_load_overlay(&mut screen);

        // First Escape dismisses the overlay without quitting; a held Escape is
        // latched, so it does not cascade into a quit on the same press.
        assert_eq!(
            press(&mut screen, InputCommand::Pause),
            None,
            "first escape must dismiss overlay, not quit"
        );

        // A second, distinct Escape press quits.
        assert_eq!(
            press(&mut screen, InputCommand::Pause),
            Some(ScreenTransition::Quit)
        );
    }

    /// Opens the load-game overlay (navigate to item 1, confirm) and releases
    /// the keys so the overlay debounce is reset for the next press.
    fn open_load_overlay(screen: &mut StartMenuScreen) {
        press(screen, InputCommand::Duck); // navigate to item 1 ("restore")
        assert_eq!(
            press(screen, InputCommand::Jump),
            None,
            "opening the load overlay must not transition"
        );
    }

    /// Unit under test: confirming in the load-game overlay emits a
    /// [`ScreenTransition::PerformLoad`] for the highlighted slot.
    #[test]
    fn load_overlay_confirm_emits_perform_load() {
        let mut screen = menu();
        open_load_overlay(&mut screen);

        assert_eq!(
            press(&mut screen, InputCommand::Jump),
            Some(ScreenTransition::PerformLoad { slot: 0 })
        );
    }

    /// Unit under test: down moves the load-overlay cursor before confirm.
    #[test]
    fn load_overlay_down_then_confirm_loads_that_slot() {
        let mut screen = menu();
        open_load_overlay(&mut screen);

        press(&mut screen, InputCommand::Duck); // cursor 0 -> 1

        assert_eq!(
            press(&mut screen, InputCommand::Jump),
            Some(ScreenTransition::PerformLoad { slot: 1 })
        );
    }

    /// Unit under test: ArrowUp (`InputCommand::Up`) moves the load-overlay
    /// cursor up, wrapping from the first slot to the last.
    #[test]
    fn load_overlay_arrow_up_wraps_to_last_slot() {
        let mut screen = menu();
        open_load_overlay(&mut screen);

        press(&mut screen, InputCommand::Up); // cursor 0 -> last (wrap)

        // zero_cfg carries six save slots, so wrapping up from 0 lands on 5.
        assert_eq!(
            press(&mut screen, InputCommand::Jump),
            Some(ScreenTransition::PerformLoad { slot: 5 })
        );
    }

    /// Unit under test: `StartMenuScreen::tick` — `InputCommand::Duck` navigates
    /// down, and confirming a Story item returns `ScreenTransition::Story`.
    ///
    /// Preconditions: navigate from item 0 to item 2 ("story") using two Duck
    /// inputs, then confirm.
    ///
    /// Invariants asserted: `ScreenTransition::Story` is returned.
    #[test]
    fn navigate_to_story_and_confirm() {
        let mut screen = menu();
        // Skip item 0 ("play") and item 1 ("restore").
        press(&mut screen, InputCommand::Duck);
        press(&mut screen, InputCommand::Duck);

        assert_eq!(
            press(&mut screen, InputCommand::Jump),
            Some(ScreenTransition::Story)
        );
    }

    /// Unit under test: navigating past the last item wraps to item 0.
    ///
    /// Preconditions: `selected = last item` before pressing Duck.
    ///
    /// Invariants asserted: after the wrap, confirming item 0 returns
    /// `ScreenTransition::Map`.
    #[test]
    fn selection_wraps_from_last_to_first() {
        let mut screen = menu();
        let item_count = super::MENU_LAYOUT.items.len();
        // Navigate past the end to wrap back to item 0 ("play").
        for _ in 0..item_count {
            press(&mut screen, InputCommand::Duck);
        }
        assert_eq!(
            press(&mut screen, InputCommand::Jump),
            Some(ScreenTransition::Map)
        );
    }

    /// Unit under test: the first tick with no input produces at least one
    /// `DrawText` command for the menu title.
    ///
    /// Preconditions: fresh screen, empty input.
    ///
    /// Invariants asserted: at least one `DrawText` command is present in the
    /// result.
    #[test]
    fn idle_tick_emits_draw_text_commands() {
        let mut screen = menu();
        let result = screen.tick(&ActiveInput::new(), &mut RuntimeState::new());
        assert!(
            result
                .commands
                .iter()
                .any(|c| matches!(c, RenderCommand::DrawText { .. })),
            "idle tick should emit at least one DrawText command"
        );
    }

    /// Opens the info-box overlay on `screen` by selecting the "instructions"
    /// item (start_menu.json item 3) and confirming it. Returns the tick
    /// commands emitted by the confirm tick (which already include the overlay).
    fn open_info_box_overlay(screen: &mut StartMenuScreen) -> Vec<RenderCommand> {
        // Navigate to item 3 ("instructions").
        for _ in 0..3 {
            press(screen, InputCommand::Duck);
        }
        let mut confirm = ActiveInput::new();
        confirm.insert(InputCommand::Jump);
        let commands = screen.tick(&confirm, &mut RuntimeState::new()).commands;
        screen.tick(&ActiveInput::new(), &mut RuntimeState::new()); // release
        commands
    }

    /// Collects info-box `DrawText` commands from a render command list.
    ///
    /// Filters by the info-box `x` column and `color_index` so unrelated
    /// `DrawText` commands (menu title, items, high-score panel) are excluded.
    fn info_box_lines(commands: &[RenderCommand]) -> Vec<(i32, String)> {
        commands
            .iter()
            .filter_map(|c| match c {
                RenderCommand::DrawText {
                    text,
                    x,
                    y,
                    color_index,
                    ..
                } if *x == super::INFO_BOX_TEXT_X && *color_index == super::INFO_BOX_TEXT_COLOR => {
                    Some((*y, text.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Unit under test: `render_info_box` splits VCL entry 0 on `\n` and emits
    /// one `DrawText` per line at stepped y-coordinates.
    ///
    /// Preconditions: VCL entry 0 contains three lines separated by `\n`;
    /// instructions overlay is opened by selecting item 3 and confirming.
    ///
    /// Invariants asserted: three info-box `DrawText` commands are emitted, in
    /// source order, with `y` advancing by `INFO_BOX_LINE_HEIGHT` per line and
    /// the first line at `INFO_BOX_TEXT_Y`.
    #[test]
    fn info_box_splits_text_on_newlines() {
        let vcl = vcl_with_entry_zero("LINE 1\nLINE 2\nLINE 3");
        let mut screen = StartMenuScreen::new(
            zero_jn(),
            String::from("INTRO.JN1"),
            empty_dma(),
            vcl,
            zero_cfg(),
            &zero_sha(),
        );

        let commands = open_info_box_overlay(&mut screen);
        let lines = info_box_lines(&commands);

        assert_eq!(lines.len(), 3, "expected one DrawText per VCL line");
        assert_eq!(lines[0], (super::INFO_BOX_TEXT_Y, String::from("LINE 1")));
        assert_eq!(
            lines[1],
            (
                super::INFO_BOX_TEXT_Y + super::INFO_BOX_LINE_HEIGHT,
                String::from("LINE 2"),
            )
        );
        assert_eq!(
            lines[2],
            (
                super::INFO_BOX_TEXT_Y + 2 * super::INFO_BOX_LINE_HEIGHT,
                String::from("LINE 3"),
            )
        );
    }

    /// Unit under test: `render_info_box` caps emitted lines at
    /// `INFO_BOX_MAX_LINES` to avoid overflowing the box.
    ///
    /// Preconditions: VCL entry 0 contains 20 newline-separated lines.
    ///
    /// Invariants asserted: only `INFO_BOX_MAX_LINES` info-box `DrawText`
    /// commands are emitted, and they correspond to the first
    /// `INFO_BOX_MAX_LINES` lines of the source text.
    #[test]
    fn info_box_clips_lines_beyond_max() {
        let lines_in: Vec<String> = (0..20).map(|i| format!("L{i}")).collect();
        let vcl = vcl_with_entry_zero(&lines_in.join("\n"));
        let mut screen = StartMenuScreen::new(
            zero_jn(),
            String::from("INTRO.JN1"),
            empty_dma(),
            vcl,
            zero_cfg(),
            &zero_sha(),
        );

        let commands = open_info_box_overlay(&mut screen);
        let lines_out = info_box_lines(&commands);

        assert_eq!(lines_out.len(), super::INFO_BOX_MAX_LINES);
        for (i, (y, text)) in lines_out.iter().enumerate() {
            assert_eq!(
                *y,
                super::INFO_BOX_TEXT_Y + (i as i32) * super::INFO_BOX_LINE_HEIGHT
            );
            assert_eq!(text, &lines_in[i]);
        }
    }

    /// Unit under test: `render_info_box` emits a single line when VCL entry 0
    /// has no embedded newlines, leaving existing single-line `DrawText`
    /// behavior unchanged.
    ///
    /// Preconditions: VCL entry 0 contains a single line with no `\n`.
    ///
    /// Invariants asserted: exactly one info-box `DrawText` command is emitted
    /// at `INFO_BOX_TEXT_Y` with the full text payload.
    #[test]
    fn info_box_single_line_unchanged() {
        let vcl = vcl_with_entry_zero("ONLY LINE");
        let mut screen = StartMenuScreen::new(
            zero_jn(),
            String::from("INTRO.JN1"),
            empty_dma(),
            vcl,
            zero_cfg(),
            &zero_sha(),
        );

        let commands = open_info_box_overlay(&mut screen);
        let lines = info_box_lines(&commands);

        assert_eq!(lines.len(), 1);
        assert_eq!(
            lines[0],
            (super::INFO_BOX_TEXT_Y, String::from("ONLY LINE"))
        );
    }
}
