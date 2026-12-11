//! Native settings panel (F2 / pad Menu-Options): display, audio,
//! invincibility, controller bindings and a controls reference.

use jill_core::{ActiveInput, FontSize, InputCommand, RenderCommand};

use crate::controller::{ControllerAction, ControllerInput};

/// One row of the options page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Setting {
    /// Display filter: off, VGA scanlines or dark scanlines (both link integer scaling).
    Scanlines,
    /// Integer scaling / sharp fit.
    IntegerScaling,
    /// 16:9 expanded or original 4:3.
    Aspect,
    /// Gameplay view at 100% (original) or 75% (shows 4/3 more of the level).
    Zoom,
    /// VGA / EGA / CGA look, swapped live.
    Video,
    /// Classic / 60 / 120 presentation.
    FrameRate,
    /// FM cymbal filter.
    Cymbals,
    /// Borderless fullscreen.
    Fullscreen,
    /// Player takes no damage (off by default).
    Invincibility,
    /// Opens the controller bindings page.
    Bindings,
    /// Opens the controls reference page.
    Controls,
    /// Closes the panel.
    Resume,
}

/// Options-page rows and labels.
const SETTINGS: &[(Setting, &str)] = &[
    (Setting::Scanlines, "DISPLAY FILTER"),
    (Setting::IntegerScaling, "INTEGER SCALING"),
    (Setting::Aspect, "ASPECT RATIO"),
    (Setting::Zoom, "VIEW ZOOM"),
    (Setting::Video, "VIDEO MODE"),
    (Setting::FrameRate, "FRAME RATE"),
    (Setting::Cymbals, "FM CYMBAL FILTER"),
    (Setting::Fullscreen, "FULLSCREEN"),
    (Setting::Invincibility, "INVINCIBILITY"),
    (Setting::Bindings, "CONTROLLER BINDINGS"),
    (Setting::Controls, "CONTROLS"),
    (Setting::Resume, "RESUME"),
];

/// Visible page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    /// Settings list.
    #[default]
    Options,
    /// Controller bindings.
    Bindings,
    /// Controls reference.
    Controls,
}

/// Request from the panel to the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuAction {
    /// Change a setting; the integer is -1 (left) or 1 (right / confirm).
    Change(Setting, i32),
    /// Capture a new pad button for an action.
    Bind(ControllerAction),
    /// Restore default pad bindings.
    ResetBindings,
    /// Abandon an active capture.
    CancelBinding,
    /// Close the panel.
    Close,
}

/// Panel navigation state.
#[derive(Default)]
pub(crate) struct SettingsMenu {
    /// Visible page.
    page: Page,
    /// Highlighted row on the visible page.
    selected: usize,
    /// Options-page row to return to from a sub-page.
    option_selection: usize,
    /// Pad commands held in the previous sample, for press edges.
    controller_held: ActiveInput,
}

impl SettingsMenu {
    /// Handles one keyboard or pad press.
    pub(crate) fn input(
        &mut self,
        command: InputCommand,
        capturing: bool,
    ) -> Option<MenuAction> {
        use InputCommand::{Confirm, Duck, Jump, MoveLeft, MoveRight, Pause, Up};
        if capturing {
            return (command == Pause).then_some(MenuAction::CancelBinding);
        }
        if command == Pause {
            return self.back();
        }
        let count = match self.page {
            Page::Options => SETTINGS.len(),
            Page::Bindings => ControllerAction::ALL.len() + 2,
            Page::Controls => return matches!(command, Confirm | Jump).then(|| self.back()).flatten(),
        };
        match command {
            Up => self.selected = (self.selected + count - 1) % count,
            Duck => self.selected = (self.selected + 1) % count,
            Confirm | Jump | MoveLeft | MoveRight => {
                let confirm = matches!(command, Confirm | Jump);
                match self.page {
                    Page::Options => {
                        let option = SETTINGS[self.selected].0;
                        match option {
                            Setting::Bindings | Setting::Controls if confirm => {
                                self.option_selection = self.selected;
                                self.selected = 0;
                                self.page = if option == Setting::Bindings {
                                    Page::Bindings
                                } else {
                                    Page::Controls
                                };
                            }
                            Setting::Resume if confirm => return Some(MenuAction::Close),
                            Setting::Bindings | Setting::Controls | Setting::Resume => {}
                            _ => return Some(MenuAction::Change(option, if command == MoveLeft { -1 } else { 1 })),
                        }
                    }
                    Page::Bindings if confirm => {
                        if let Some(&action) = ControllerAction::ALL.get(self.selected) {
                            return Some(MenuAction::Bind(action));
                        }
                        if self.selected == ControllerAction::ALL.len() {
                            return Some(MenuAction::ResetBindings);
                        }
                        return self.back();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        None
    }

    /// Handles a pad sample, acting on newly pressed commands only.
    pub(crate) fn controller_input(
        &mut self,
        active: ActiveInput,
        capturing: bool,
    ) -> Option<MenuAction> {
        let press = [
            InputCommand::Pause,
            InputCommand::Confirm,
            InputCommand::Jump,
            InputCommand::Up,
            InputCommand::Duck,
            InputCommand::MoveLeft,
            InputCommand::MoveRight,
        ]
        .into_iter()
        .find(|input| active.contains(input) && !self.controller_held.contains(input));
        self.controller_held = active;
        self.input(press?, capturing)
    }

    /// Returns to the options page, or closes from it.
    fn back(&mut self) -> Option<MenuAction> {
        if self.page == Page::Options {
            return Some(MenuAction::Close);
        }
        self.page = Page::Options;
        self.selected = self.option_selection;
        None
    }

    /// Draws the panel with its left edge at `x` in 320-wide coordinates.
    pub(crate) fn draw(
        &self,
        x: i32,
        controller: &ControllerInput,
        value: impl Fn(Setting) -> &'static str,
    ) -> Vec<RenderCommand> {
        const WIDTH: u32 = 236;
        let mut commands = vec![
            RenderCommand::FillRect { x: x + 3, y: 23, width: WIDTH, height: 162, color: 0 },
            RenderCommand::FillRect { x, y: 20, width: WIDTH, height: 162, color: 7 },
            RenderCommand::FillRect { x: x + 2, y: 22, width: WIDTH - 4, height: 158, color: 1 },
            RenderCommand::FillRect { x: x + 9, y: 42, width: WIDTH - 18, height: 1, color: 9 },
        ];
        let mut header = match self.page {
            Page::Options => "SETTINGS",
            Page::Bindings => "CONTROLLER BINDINGS",
            Page::Controls => "CONTROLS",
        };
        let title_font = if self.page == Page::Bindings { FontSize::Small } else { FontSize::Big };
        if self.page == Page::Bindings && controller.binding_in_progress() {
            header = "PRESS A CONTROL";
        }
        commands.push(text(header, x + 12, 29, 7, title_font));
        let mut row = |index: usize, name: &str, value: &str, spacing: i32| {
            let y = 49 + index as i32 * spacing;
            let selected = index == self.selected;
            if selected {
                commands.push(RenderCommand::FillRect {
                    x: x + 8, y: y - 2, width: WIDTH - 16,
                    height: spacing as u32, color: 9,
                });
            }
            commands.push(text(name, x + 13, y, 7, FontSize::Small));
            if !value.is_empty() {
                let right = x + WIDTH as i32 - 13 - value.len() as i32 * 6;
                commands.push(text(value, right, y, if selected { 7 } else { 3 }, FontSize::Small));
            }
        };
        let footer = match self.page {
            Page::Options => {
                for (index, &(setting, name)) in SETTINGS.iter().enumerate() {
                    row(index, name, value(setting), 10);
                }
                "ARROWS / PAD    ENTER / A    ESC"
            }
            Page::Bindings => {
                for (index, action) in ControllerAction::ALL.into_iter().enumerate() {
                    row(index, action.label(), controller.binding_label(action), 8);
                }
                row(ControllerAction::ALL.len(), "RESET DEFAULTS", "", 8);
                row(ControllerAction::ALL.len() + 1, "BACK", "", 8);
                commands.push(text(controller.device_label(), x + 13, 129, 9, FontSize::Small));
                commands.push(text("MENU / OPTIONS OPENS SETTINGS", x + 13, 139, 3, FontSize::Small));
                if controller.binding_in_progress() {
                    "RELEASE THEN PRESS    ESC CANCEL"
                } else {
                    "ENTER / CROSS TO BIND    ESC BACK"
                }
            }
            Page::Controls => {
                for (index, line) in [
                    "ARROWS / STICK   MOVE / CLIMB",
                    "SHIFT / SPACE    JUMP",
                    "ALT / CTRL       THROW",
                    "S SAVE           R RESTORE",
                    "N SOUND          T TURTLE",
                    "F2 SETTINGS      ESC BACK",
                    "F7 SCALING       F8 FM FILTER",
                    "F9 SCANLINES     F10 ASPECT",
                    "F11 FRAME RATE   F12 FULLSCREEN",
                    "F6 VIDEO MODE    ALT+ENTER FULL",
                ].into_iter().enumerate() {
                    commands.push(text(line, x + 13, 49 + index as i32 * 11, 7, FontSize::Small));
                }
                "ESC / CIRCLE TO GO BACK"
            }
        };
        commands.push(text(footer, x + 13, 168, 3, FontSize::Small));
        commands
    }
}

/// Builds a text command.
fn text(value: &str, x: i32, y: i32, color_index: u8, font: FontSize) -> RenderCommand {
    RenderCommand::DrawText { text: value.to_owned(), x, y, color_index, font }
}

#[cfg(test)]
mod tests {
    use super::*;
    use InputCommand::*;

    /// Navigation wraps, left/right change values, sub-pages return to
    /// their row, and Escape closes from the options page.
    #[test]
    fn navigation_changes_settings_and_returns_from_sub_pages() {
        let mut menu = SettingsMenu::default();
        assert_eq!(menu.input(Confirm, false), Some(MenuAction::Change(Setting::Scanlines, 1)));
        menu.input(Up, false);
        assert_eq!(menu.input(Confirm, false), Some(MenuAction::Close));
        menu.input(Up, false);
        menu.input(Up, false);
        assert_eq!(menu.input(Confirm, false), None);
        assert_eq!(menu.page, Page::Bindings);
        assert_eq!(menu.input(Confirm, false), Some(MenuAction::Bind(ControllerAction::Jump)));
        assert_eq!(menu.input(Pause, false), None);
        assert_eq!((menu.page, menu.selected), (Page::Options, 9));
        menu.input(Up, false);
        assert_eq!(
            menu.input(MoveLeft, false),
            Some(MenuAction::Change(Setting::Invincibility, -1))
        );
        assert_eq!(menu.input(Pause, false), Some(MenuAction::Close));
    }

    /// During capture only Escape acts, as a cancel.
    #[test]
    fn capture_ignores_everything_but_cancel() {
        let mut menu = SettingsMenu::default();
        assert_eq!(menu.input(Confirm, true), None);
        assert_eq!(menu.input(Pause, true), Some(MenuAction::CancelBinding));
    }

    /// Held pad commands act once.
    #[test]
    fn pad_presses_act_on_edges_only() {
        let mut menu = SettingsMenu::default();
        menu.controller_input(ActiveInput::from([Duck]), false);
        menu.controller_input(ActiveInput::from([Duck]), false);
        assert_eq!(menu.selected, 1);
    }
}
