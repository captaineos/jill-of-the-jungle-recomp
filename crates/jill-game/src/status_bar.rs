//! Static VGA status bar render commands and game-area offset helpers.

use jill_core::layout::{
    CONTROL_AREA_H, CONTROL_AREA_W, CONTROL_AREA_X, CONTROL_AREA_Y, GAME_AREA_X, GAME_AREA_Y,
};
use jill_core::{FontSize, RenderCommand};
use std::sync::LazyLock;

/// Embedded JSON describing the static VGA status bar tile layout.
pub(crate) const STATUS_BAR_JSON: &str = include_str!("../resources/status_bar_vga.json");

/// Embedded JSON describing the control area text and key-binding labels.
pub(crate) const CONTROL_AREA_JSON: &str = include_str!("../resources/control_area.json");

/// Cached static VGA status bar commands parsed from [`STATUS_BAR_JSON`].
static STATUS_BAR_COMMANDS: LazyLock<Vec<RenderCommand>> = LazyLock::new(parse_status_bar_commands);

/// Returns the static VGA status bar as a sequence of render commands.
///
/// Clones the cached commands parsed from the embedded `status_bar_vga.json`. The order
/// matches the Java reference `StatusBar` initialization: all `images` blits first, then
/// `text` labels, then `bigtext` labels, so text overlays any underlying frame tiles.
pub fn status_bar_commands() -> Vec<RenderCommand> {
    STATUS_BAR_COMMANDS.clone()
}

/// Parses the embedded JSON resources into static status bar render commands.
///
/// Sources three JSON files:
/// - `status_bar_vga.json`: frame/border tiles (`images`), the inventory area
///   background fill (`inventoryArea`), and the "CONTROLS" / "INVENTORY" labels.
///   The `imagesInvenroy` portrait tiles are intentionally skipped - the portrait
///   is a main-menu-only graphic; during gameplay the inventory area is filled by
///   `inventoryArea` and overdrawn by the dynamic inventory overlay.
/// - `inventory_conf.json`: "health", "level", "map", "score" labels drawn in the
///   inventory area.
/// - `control_area.json`: the control-panel text content (movement hint, SHIFT/ALT/F1
///   labels, N/Q/S/R/T key bindings, and the horizontal separator line).
///
/// Returns an empty `Vec` only when `status_bar_vga.json` itself fails to parse.
/// Missing or structurally invalid entries in any of the three files are silently
/// skipped without discarding the other entries.
///
/// Emit order: all `Blit` commands first (frame tiles), then the inventory area
/// `FillRect`, then the control-area separator `FillRect`, then all `DrawText`
/// commands so text always paints over tiles.
fn parse_status_bar_commands() -> Vec<RenderCommand> {
    let value: serde_json::Value = match serde_json::from_str(STATUS_BAR_JSON) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let mut commands = Vec::new();

    // Frame / border tiles (absolute framebuffer coordinates).
    if let Some(images) = value.get("images").and_then(|v| v.as_array()) {
        commands.extend(images.iter().filter_map(parse_blit_entry));
    }

    // Inventory area background fill.
    // The `inventoryArea` entry in status_bar_vga.json carries the geometry and
    // background color; emitted after the frame tiles so the fill sits on top of
    // any overlapping border pixels.
    if let Some(inv) = value.get("inventoryArea")
        && let (Some(x), Some(y), Some(w), Some(h), Some(color)) = (
            inv.get("x")
                .and_then(|v| v.as_i64())
                .and_then(|v| i32::try_from(v).ok()),
            inv.get("y")
                .and_then(|v| v.as_i64())
                .and_then(|v| i32::try_from(v).ok()),
            inv.get("width")
                .and_then(|v| v.as_u64())
                .and_then(|v| u32::try_from(v).ok()),
            inv.get("height")
                .and_then(|v| v.as_u64())
                .and_then(|v| u32::try_from(v).ok()),
            inv.get("color")
                .and_then(|v| v.as_u64())
                .and_then(|v| u8::try_from(v).ok()),
        )
    {
        commands.push(RenderCommand::FillRect {
            x,
            y,
            width: w,
            height: h,
            color,
        });
    }

    // Control-area horizontal separator line (separates controls from key bindings).
    // Rendered before the text commands so the line sits behind any overlapping glyphs.
    // DOS clears the CONTROLS panel (cmdvp) to control_area.json's backgroundColor (grey 8) under the separator and text.
    if let Some(color) = serde_json::from_str::<serde_json::Value>(CONTROL_AREA_JSON).ok()
        .and_then(|c| c.get("backgroundColor")?.as_u64())
        .and_then(|v| u8::try_from(v).ok())
    {
        commands.push(RenderCommand::FillRect { x: CONTROL_AREA_X, y: CONTROL_AREA_Y, width: CONTROL_AREA_W, height: CONTROL_AREA_H, color });
    }
    if let Ok(ctrl) = serde_json::from_str::<serde_json::Value>(CONTROL_AREA_JSON)
        && let Some(lines) = ctrl.get("lines").and_then(|v| v.as_array())
    {
        for line in lines {
            let Some(y_rel) = line
                .get("y")
                .and_then(|v| v.as_i64())
                .and_then(|v| i32::try_from(v).ok())
            else {
                continue;
            };
            let color = line
                .get("color")
                .and_then(|v| v.as_u64())
                .and_then(|v| u8::try_from(v).ok())
                .unwrap_or(0);
            commands.push(RenderCommand::FillRect {
                x: CONTROL_AREA_X,
                y: CONTROL_AREA_Y + y_rel,
                width: CONTROL_AREA_W,
                height: 1,
                color,
            });
        }

        // SHIFT / ALT / F1 key caps - drawn as key-glyph tiles from the
        // special-letter tileset (Java `ControlArea.drawSpecialKey` blits
        // `grapSpecialKey` images), not as plain font text.  Emitted in the
        // blit/fill phase so they sit behind the text labels.
        if let Some(special) = ctrl.get("specialKey").and_then(|v| v.as_array()) {
            commands.extend(special.iter().filter_map(|entry| {
                parse_special_key_entry(entry, CONTROL_AREA_X, CONTROL_AREA_Y)
            }));
        }
    }

    // status_bar_vga.json text labels ("CONTROLS", "INVENTORY") - absolute coords.
    if let Some(text) = value.get("text").and_then(|v| v.as_array()) {
        commands.extend(
            text.iter()
                .filter_map(|entry| parse_text_entry(entry, FontSize::Small)),
        );
    }
    if let Some(bigtext) = value.get("bigtext").and_then(|v| v.as_array()) {
        commands.extend(
            bigtext
                .iter()
                .filter_map(|entry| parse_text_entry(entry, FontSize::Big)),
        );
    }

    // control_area.json text labels - coordinates are relative to the control
    // area origin.  (The SHIFT/ALT/F1 key-cap tiles are emitted earlier, in the
    // blit phase.)
    if let Ok(ctrl) = serde_json::from_str::<serde_json::Value>(CONTROL_AREA_JSON) {
        // Movement hint and key-binding description text (small font).  The
        // SHIFT/ALT rows carry placeholder labels ("-ctrl-"/"-alt-") that the
        // Java reference replaces from `keysControlText`; substitute the
        // default-weapon action labels so the panel reads as actions.
        if let Some(text) = ctrl.get("text").and_then(|v| v.as_array()) {
            commands.extend(text.iter().filter_map(|entry| {
                parse_control_text_entry(entry, CONTROL_AREA_X, CONTROL_AREA_Y)
            }));
        }
        // N / Q / S / R / T single-character bindings (big font).
        if let Some(big) = ctrl.get("bigText").and_then(|v| v.as_array()) {
            commands.extend(big.iter().filter_map(|entry| {
                parse_text_entry_offset(entry, FontSize::Big, CONTROL_AREA_X, CONTROL_AREA_Y)
            }));
        }
    }

    commands
}

/// Parses one `images` array entry into a [`RenderCommand::Blit`]. Returns `None` if any
/// required field is missing, has the wrong JSON type, or carries a numeric value that
/// does not fit the target width (treated as malformed rather than silently truncated).
fn parse_blit_entry(img: &serde_json::Value) -> Option<RenderCommand> {
    let tileset = u8::try_from(img.get("tileset")?.as_u64()?).ok()?;
    let tile = u16::try_from(img.get("tile")?.as_u64()?).ok()?;
    let x = i32::try_from(img.get("x")?.as_i64()?).ok()?;
    let y = i32::try_from(img.get("y")?.as_i64()?).ok()?;
    Some(RenderCommand::Blit {
        tileset,
        tile,
        x,
        y,
        opaque: false,
        clip: None,
    })
}

/// Parses one text entry with a framebuffer coordinate offset applied to `x` and `y`.
///
/// Used for arrays whose coordinates are relative to a sub-area origin (e.g.
/// `inventory_conf.json` text labels are relative to the inventory area top-left,
/// and `control_area.json` labels are relative to the control area top-left).
fn parse_text_entry_offset(
    entry: &serde_json::Value,
    font: FontSize,
    dx: i32,
    dy: i32,
) -> Option<RenderCommand> {
    let text = entry.get("text")?.as_str()?.to_string();
    let color_index = u8::try_from(entry.get("color")?.as_u64()?).ok()?;
    let x = i32::try_from(entry.get("x")?.as_i64()?).ok()? + dx;
    let y = i32::try_from(entry.get("y")?.as_i64()?).ok()? + dy;
    Some(RenderCommand::DrawText {
        text,
        x,
        y,
        color_index,
        font,
    })
}

/// SHA tileset holding the special-key glyphs (Java
/// `TextManagerImpl.SPECIAL_LETTER_TILESET = 6`).
const SPECIAL_KEY_TILESET: u8 = 6;
/// Special-key glyph index for an "off" toggle bullet
/// (`TextManager.SPECIAL_BULLET_OFF = 10`).
const SPECIAL_BULLET_OFF: u16 = 10;
/// Special-key glyph index for an "on" toggle bullet
/// (`TextManager.SPECIAL_BULLET_ON = 11`).
const SPECIAL_BULLET_ON: u16 = 11;

/// Builds the NOISE / TURTLE toggle indicator commands for the control panel,
/// reflecting the current on/off state.
///
/// Mirrors Java `ControlArea`: an "on" or "off" bullet glyph is drawn at the
/// `noiseBullet` / `turtleBullet` positions from `control_area.json`.  The
/// bullets live in the special-key font tileset, so they are emitted as
/// [`RenderCommand::BlitGlyph`] (recolor + background key-out).
pub fn control_toggle_commands(noise_on: bool, turtle_on: bool) -> Vec<RenderCommand> {
    let Ok(ctrl) = serde_json::from_str::<serde_json::Value>(CONTROL_AREA_JSON) else {
        return Vec::new();
    };
    [("noiseBullet", noise_on), ("turtleBullet", turtle_on)]
        .into_iter()
        .filter_map(|(key, on)| toggle_bullet_command(ctrl.get(key)?, on))
        .collect()
}

/// Builds one toggle-bullet [`RenderCommand::BlitGlyph`] from a
/// `noiseBullet`/`turtleBullet` config entry and its on/off state.
fn toggle_bullet_command(entry: &serde_json::Value, on: bool) -> Option<RenderCommand> {
    let color_index = u8::try_from(entry.get("color")?.as_u64()?).ok()?;
    let x = i32::try_from(entry.get("x")?.as_i64()?).ok()? + CONTROL_AREA_X;
    let y = i32::try_from(entry.get("y")?.as_i64()?).ok()? + CONTROL_AREA_Y;
    Some(RenderCommand::BlitGlyph {
        tileset: SPECIAL_KEY_TILESET,
        tile: if on {
            SPECIAL_BULLET_ON
        } else {
            SPECIAL_BULLET_OFF
        },
        x,
        y,
        color_index,
        clip: None,
    })
}

/// Renders a `specialKey` entry as a recolored key-cap glyph (SHIFT/ALT/F1).
///
/// The glyphs live in a SHA *font* tileset, so they must be drawn via
/// [`RenderCommand::BlitGlyph`] (recolor + background key-out), not a raw
/// `Blit` which would show the font's internal pixel values.  Tile indices
/// follow Java `TextManager`: `SPECIAL_KEY_SHIFT = 0`, `SPECIAL_KEY_ALT = 1`,
/// `SPECIAL_KEY_F1 = 9`.
fn parse_special_key_entry(entry: &serde_json::Value, dx: i32, dy: i32) -> Option<RenderCommand> {
    let tile = match entry.get("text")?.as_str()? {
        "SHIFT" => 0,
        "ALT" => 1,
        "F1" => 9,
        _ => return None,
    };
    let color_index = u8::try_from(entry.get("color")?.as_u64()?).ok()?;
    let x = i32::try_from(entry.get("x")?.as_i64()?).ok()? + dx;
    let y = i32::try_from(entry.get("y")?.as_i64()?).ok()? + dy;
    Some(RenderCommand::BlitGlyph {
        tileset: SPECIAL_KEY_TILESET,
        tile,
        x,
        y,
        color_index,
        clip: None,
    })
}

/// Maps a control-area placeholder label to the action it represents.
///
/// `control_area.json` keeps the DOS-era placeholders `-ctrl-` and `-alt-` on
/// the SHIFT and ALT rows; the Java reference overwrites them at runtime from
/// `keysControlText` (for the default knife weapon: SHIFT = jump, ALT = knife).
/// Other labels pass through unchanged.
fn control_action_label(raw: &str) -> &str {
    match raw {
        "-ctrl-" => "jump",
        "-alt-" => "knife",
        other => other,
    }
}

/// Logical text colour of the frame labels and title in episodes 2 and 3:
/// white (bright index 15), as the DOS games draw them on their blue and
/// pink frames. Episode 1 keeps the layout's blue.
const LATER_EPISODE_FRAME_TEXT: u8 = 7;

/// Replaces the Episode 1 title in the top bar with episode `number`'s name
/// and, for episodes 2 and 3, draws the frame labels in white.
pub fn show_episode_title(commands: &mut [RenderCommand], number: u8) {
    // JILL3.EXE draws its top bar as "Jill Saves The Prince"; the story pages keep "the".
    let title = if number == 3 { "Jill Saves The Prince" } else { crate::episode_title(number) };
    for command in commands {
        if let RenderCommand::DrawText { text, x, color_index, .. } = command {
            let frame_label = text == "CONTROLS" || text == "INVENTORY";
            if text == crate::episode_title(1) {
                // Keep the title centred on the same point as Episode 1's.
                *x += (crate::episode_title(1).len() as i32 - title.len() as i32) * 4;
                *text = title.to_owned();
            } else if !frame_label {
                continue;
            }
            if number != 1 {
                *color_index = LATER_EPISODE_FRAME_TEXT;
            }
        }
    }
}

/// Relabels the control panel's ALT row from "knife" to "blade", as the DOS
/// panel does once the spinning blade is collected.
pub fn show_blade_weapon(commands: &mut [RenderCommand]) {
    for command in commands {
        if let RenderCommand::DrawText { text, .. } = command
            && text == control_action_label("-alt-")
        {
            *text = String::from("blade");
        }
    }
}

/// Relabels the control panel's SHIFT and ALT rows for the player's other
/// forms, as the DOS panel does: the firebird reads "flap" / "fire"
/// (probe `bird9`), the fish "swim" / "shoot" in blue (probe `f-fire`) and
/// the frog "hop" / "leap" (probe `f-frog1`). Jill keeps the default labels.
pub fn show_player_form_controls(commands: &mut [RenderCommand], form: jill_core::PlayerForm) {
    use jill_core::PlayerForm;
    let (shift, alt, color) = match form {
        PlayerForm::Jill => return,
        PlayerForm::Firebird => ("flap", "fire", None),
        PlayerForm::Fish => ("swim", "shoot", Some(FISH_CONTROL_TEXT)),
        PlayerForm::Frog => ("hop", "leap", None),
    };
    for command in commands {
        if let RenderCommand::DrawText { text, color_index, .. } = command {
            let label = if text == control_action_label("-ctrl-") {
                shift
            } else if text == control_action_label("-alt-") {
                alt
            } else {
                continue;
            };
            *text = String::from(label);
            if let Some(color) = color {
                *color_index = color;
            }
        }
    }
}

/// Logical colour of the fish's SWIM / SHOOT labels: the same blue as the
/// panel title (DOS probe `f-fire`).
const FISH_CONTROL_TEXT: u8 = 1;

/// Blanks the control panel's ALT action while Jill carries no weapon, as
/// the DOS panel does (`keysControlText.JILL.alt` is blank).
pub fn hide_weapon_action(commands: &mut [RenderCommand]) {
    for command in commands {
        if let RenderCommand::DrawText { text, .. } = command
            && text == control_action_label("-alt-")
        {
            text.clear();
        }
    }
}

/// Like [`parse_text_entry_offset`] but substitutes control-row action labels
/// via [`control_action_label`].
fn parse_control_text_entry(entry: &serde_json::Value, dx: i32, dy: i32) -> Option<RenderCommand> {
    let raw = entry.get("text")?.as_str()?;
    let text = control_action_label(raw).to_string();
    let color_index = u8::try_from(entry.get("color")?.as_u64()?).ok()?;
    let x = i32::try_from(entry.get("x")?.as_i64()?).ok()? + dx;
    let y = i32::try_from(entry.get("y")?.as_i64()?).ok()? + dy;
    Some(RenderCommand::DrawText {
        text,
        x,
        y,
        color_index,
        font: FontSize::Small,
    })
}

/// Parses one `text` or `bigtext` array entry into a [`RenderCommand::DrawText`]. Returns
/// `None` if any required field is missing, has the wrong JSON type, or carries a numeric
/// value that does not fit the target width.
///
/// `font` selects which SHA font tileset the rendered glyphs are drawn from:
/// callers pass [`FontSize::Small`] for `status_bar_vga.json`'s `text` array
/// (body labels rendered with the 6x6 font) and [`FontSize::Big`] for its
/// `bigtext` array (the 8x8 title font).
fn parse_text_entry(entry: &serde_json::Value, font: FontSize) -> Option<RenderCommand> {
    let text = entry.get("text")?.as_str()?.to_string();
    let color_index = u8::try_from(entry.get("color")?.as_u64()?).ok()?;
    let x = i32::try_from(entry.get("x")?.as_i64()?).ok()?;
    let y = i32::try_from(entry.get("y")?.as_i64()?).ok()?;
    Some(RenderCommand::DrawText {
        text,
        x,
        y,
        color_index,
        font,
    })
}

/// Returns a [`RenderCommand::Blit`] with coordinates offset into the game area.
///
/// `game_x` and `game_y` are in game-area space (origin at `(0, 0)` relative to the game area).
/// The returned command adds [`GAME_AREA_X`] and [`GAME_AREA_Y`] so the caller does not need to
/// know the absolute framebuffer layout.
pub fn game_area_blit(
    tileset: u8,
    tile: u16,
    game_x: i32,
    game_y: i32,
    opaque: bool,
) -> RenderCommand {
    RenderCommand::Blit {
        tileset,
        tile,
        x: GAME_AREA_X + game_x,
        y: GAME_AREA_Y + game_y,
        opaque,
        clip: Some(GAME_AREA_CLIP),
    }
}

/// Framebuffer clip rectangle that confines blit pixels to the game area.
///
/// Game-area background tiles emitted via [`game_area_blit`] carry this clip
/// rect so partial-overlap edge tiles do not bleed past the game-area border
/// into the surrounding status-bar frame.  The values mirror `GAME_AREA_*`
/// from `jill_core::layout`.
pub const GAME_AREA_CLIP: jill_core::ClipRect = jill_core::ClipRect {
    x: GAME_AREA_X,
    y: GAME_AREA_Y,
    width: jill_core::layout::GAME_AREA_W,
    height: jill_core::layout::GAME_AREA_H,
};

#[cfg(test)]
mod tests {
    use super::{STATUS_BAR_JSON, game_area_blit, status_bar_commands};
    use jill_core::RenderCommand;
    use jill_core::layout::{GAME_AREA_X, GAME_AREA_Y};

    /// JILL3.EXE's top-bar title reads "Jill Saves The Prince" (capital T; DOSBox frame e3walk1), unlike its story text.
    #[test]
    fn ep3_top_bar_title_matches_dos() {
        let mut commands = status_bar_commands();
        super::show_episode_title(&mut commands, 3);
        assert!(commands.iter().any(|c| matches!(c, RenderCommand::DrawText { text, .. } if text == "Jill Saves The Prince")));
    }

    /// DOS clears the CONTROLS panel (cmdvp) grey, colour 8 (DOSBox frames of Ep1-3); the port left it black.
    #[test]
    fn control_panel_has_the_dos_grey_background() {
        use jill_core::layout::{CONTROL_AREA_H, CONTROL_AREA_W, CONTROL_AREA_X, CONTROL_AREA_Y};
        let commands = status_bar_commands();
        let fill = RenderCommand::FillRect { x: CONTROL_AREA_X, y: CONTROL_AREA_Y, width: CONTROL_AREA_W, height: CONTROL_AREA_H, color: 8 };
        let at = commands.iter().position(|c| *c == fill).expect("grey control panel fill");
        assert!(commands[..at].iter().all(|c| !matches!(c, RenderCommand::DrawText { .. } | RenderCommand::BlitGlyph { .. })), "fill drawn before the panel text");
    }

    /// Without a weapon the ALT action is blank (DOS); the label row is kept.
    #[test]
    fn no_weapon_blanks_the_alt_action() {
        let texts = |commands: &[RenderCommand]| -> Vec<String> {
            commands
                .iter()
                .filter_map(|c| match c {
                    RenderCommand::DrawText { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        let mut commands = status_bar_commands();
        assert!(texts(&commands).iter().any(|t| t == "knife"));
        let before = texts(&commands).len();
        super::hide_weapon_action(&mut commands);
        let after = texts(&commands);
        assert_eq!(after.len(), before);
        assert!(!after.iter().any(|t| t == "knife"));
        assert!(after.iter().any(|t| t == "jump"));
    }

    /// Unit under test: `status_bar_commands` Blit count against the JSON `images` array.
    ///
    /// Preconditions: `STATUS_BAR_JSON` is the embedded `status_bar_vga.json` with a valid
    /// top-level `images` array.
    ///
    /// Invariants asserted: the number of `Blit` commands equals the number of
    /// `images` (frame/border tiles only); the `imagesInvenroy` portrait tiles
    /// are excluded (main-menu-only), and the SHIFT/ALT/F1 key caps are emitted
    /// as `BlitGlyph`, not `Blit`.
    #[test]
    fn status_bar_commands_blit_count_matches_json_images() {
        let commands = status_bar_commands();
        let json: serde_json::Value =
            serde_json::from_str(STATUS_BAR_JSON).expect("STATUS_BAR_JSON must be valid JSON");
        let expected = json["images"]
            .as_array()
            .expect("images must be an array")
            .len();
        let blit_count = commands
            .iter()
            .filter(|cmd| matches!(cmd, RenderCommand::Blit { .. }))
            .count();
        assert_eq!(
            blit_count, expected,
            "Blit count must match images array length (portrait excluded)"
        );
        // The three special-key caps render as recolored font glyphs.
        let glyph_count = commands
            .iter()
            .filter(|cmd| matches!(cmd, RenderCommand::BlitGlyph { .. }))
            .count();
        assert_eq!(glyph_count, 3, "SHIFT/ALT/F1 emit BlitGlyph commands");
    }

    /// Unit under test: `status_bar_commands` `DrawText` count includes `text` + `bigtext` at
    /// minimum, plus additional labels from `inventory_conf.json` and `control_area.json`.
    ///
    /// Preconditions: `STATUS_BAR_JSON` is the embedded `status_bar_vga.json` with `text` and
    /// `bigtext` arrays at the top level.
    ///
    /// Invariants asserted: the total `DrawText` count is at least `text_len + bigtext_len`
    /// (the status-bar labels from `status_bar_vga.json`). Extra commands from the inventory
    /// and control-area JSON files are allowed.
    #[test]
    fn status_bar_commands_drawtext_count_matches_text_arrays() {
        let commands = status_bar_commands();
        let json: serde_json::Value =
            serde_json::from_str(STATUS_BAR_JSON).expect("STATUS_BAR_JSON must be valid JSON");
        let text_len = json["text"]
            .as_array()
            .expect("text must be an array")
            .len();
        let bigtext_len = json["bigtext"]
            .as_array()
            .expect("bigtext must be an array")
            .len();
        let drawtext_count = commands
            .iter()
            .filter(|cmd| matches!(cmd, RenderCommand::DrawText { .. }))
            .count();
        assert!(
            drawtext_count >= text_len + bigtext_len,
            "DrawText count ({drawtext_count}) must be at least text + bigtext lengths ({min})",
            min = text_len + bigtext_len,
        );
    }

    /// Unit under test: `status_bar_commands` ordering — all blits before all `DrawText`
    /// commands, and the first `DrawText` commands are the `text` then `bigtext` entries from
    /// `status_bar_vga.json` in JSON order.
    ///
    /// Preconditions: `STATUS_BAR_JSON` has at least one entry in `images`, `text`, and
    /// `bigtext`.
    ///
    /// Invariants asserted:
    /// - Every `Blit` command appears before every `DrawText` command.
    /// - The first `text_len + bigtext_len` `DrawText` commands match the concatenation
    ///   `text ++ bigtext` from `status_bar_vga.json` in `(text, x, y, color)` order.
    ///   Additional `DrawText` commands from `inventory_conf.json` / `control_area.json`
    ///   are allowed to follow.
    #[test]
    fn status_bar_commands_emit_blits_then_text_then_bigtext() {
        let commands = status_bar_commands();
        let last_blit = commands
            .iter()
            .rposition(|cmd| matches!(cmd, RenderCommand::Blit { .. }))
            .expect("at least one Blit");
        let first_text = commands
            .iter()
            .position(|cmd| matches!(cmd, RenderCommand::DrawText { .. }))
            .expect("at least one DrawText");
        assert!(
            last_blit < first_text,
            "all Blit commands must precede DrawText commands"
        );

        let json: serde_json::Value =
            serde_json::from_str(STATUS_BAR_JSON).expect("STATUS_BAR_JSON must be valid JSON");
        let expected: Vec<(String, i32, i32, u8)> = json["text"]
            .as_array()
            .expect("text must be an array")
            .iter()
            .chain(
                json["bigtext"]
                    .as_array()
                    .expect("bigtext must be an array")
                    .iter(),
            )
            .map(|entry| {
                (
                    entry["text"]
                        .as_str()
                        .expect("text field must be a string")
                        .to_string(),
                    i32::try_from(entry["x"].as_i64().expect("x must be integer"))
                        .expect("x must fit i32"),
                    i32::try_from(entry["y"].as_i64().expect("y must be integer"))
                        .expect("y must fit i32"),
                    u8::try_from(entry["color"].as_u64().expect("color must be integer"))
                        .expect("color must fit u8"),
                )
            })
            .collect();

        let actual: Vec<(String, i32, i32, u8)> = commands
            .iter()
            .filter_map(|cmd| match cmd {
                RenderCommand::DrawText {
                    text,
                    x,
                    y,
                    color_index,
                    ..
                } => Some((text.clone(), *x, *y, *color_index)),
                _ => None,
            })
            .collect();

        assert!(
            actual.len() >= expected.len(),
            "fewer DrawText commands ({}) than expected status-bar labels ({})",
            actual.len(),
            expected.len(),
        );
        assert_eq!(
            &actual[..expected.len()],
            expected.as_slice(),
            "first DrawText commands must be JSON `text` followed by `bigtext`, in order"
        );
    }

    /// Unit under test: `game_area_blit` coordinate offset.
    ///
    /// Preconditions: the game area origin is `(GAME_AREA_X, GAME_AREA_Y)`.
    ///
    /// Invariants asserted: the returned `Blit` has framebuffer coordinates equal to
    /// `(GAME_AREA_X + game_x, GAME_AREA_Y + game_y)`, with tileset, tile, and opaque
    /// values preserved verbatim.
    #[test]
    fn game_area_blit_offsets_by_game_area_origin() {
        let cmd = game_area_blit(2, 5, 10, 20, true);
        assert!(
            matches!(
                cmd,
                RenderCommand::Blit {
                    tileset: 2,
                    tile: 5,
                    x,
                    y,
                    opaque: true,
                    clip: Some(_),
                } if x == GAME_AREA_X + 10 && y == GAME_AREA_Y + 20
            ),
            "game_area_blit must offset x/y by game area origin"
        );
    }
}
