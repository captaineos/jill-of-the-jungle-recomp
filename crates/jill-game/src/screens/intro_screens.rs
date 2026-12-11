//! INTRO.JN1-backed static screen handlers.
//!
//! These screens draw page backgrounds and authored text from INTRO.JN1.

use crate::screens::intro_background::{render_intro_background, render_intro_page_background};
use jill_core::layout::LEVEL_MESSAGE_TICKS;
use jill_core::runtime::RuntimeState;
use jill_core::{
    ActiveInput, FontSize, InputCommand, RenderCommand, ScreenHandler, ScreenTransition,
    SoundEvent, TickResult,
};
use jill_data::dma::DmaFile;
use jill_data::jn::JnFile;
use jill_data::vcl::VclFile;

/// Ticks before a static intro screen auto-returns to the start menu.
const AUTO_ADVANCE_TICKS: u32 = LEVEL_MESSAGE_TICKS;

/// A fixed view or keyboard-controlled sequence of INTRO.JN1 pages.
pub struct IntroStaticScreen {
    /// Parsed `INTRO.JN1` data used for background rendering.
    intro: JnFile,
    /// Parsed `JILL.DMA` lookup used to resolve map codes to tileset tiles.
    dma: DmaFile,
    /// Horizontal background offset in pixels (OpenJill sign convention:
    /// negative value means "scroll right by `|offset|`").
    offset_x: i32,
    /// Vertical background offset in pixels.
    offset_y: i32,
    /// Number of game ticks elapsed on this screen.
    ticks: u32,
    /// Background offsets of the keyboard-paged views (empty for a fixed
    /// view).
    pages: Vec<(i32, i32)>,
    /// Index of the page on screen.
    page: usize,
    /// Keys held on the previous tick, for edge detection.
    held: ActiveInput,
    /// `true` for an episode's closing pages: no page counter, no paging
    /// back, and the last page ends the episode.
    ending: bool,
}

impl IntroStaticScreen {
    /// Creates a new static INTRO.JN1 screen with the given viewport offset.
    pub fn new(intro: JnFile, dma: DmaFile, offset_x: i32, offset_y: i32) -> Self {
        Self {
            intro,
            dma,
            offset_x,
            offset_y,
            ticks: 0,
            pages: Vec::new(),
            page: 0,
            held: ActiveInput::new(),
            ending: false,
        }
    }

    /// Builds a keyboard-paged screen over `pages` (background offsets).
    fn information_pages(intro: JnFile, dma: DmaFile, pages: &[(i32, i32)]) -> Self {
        let mut screen = Self::new(intro, dma, pages[0].0, pages[0].1);
        screen.pages = pages.to_vec();
        screen
    }

    /// Advances an ending screen on a fresh key press; past the last page
    /// the episode is complete.
    fn tick_ending(&mut self, input: &ActiveInput) -> TickResult {
        let pressed: ActiveInput = input.difference(&self.held).copied().collect();
        self.held.clone_from(input);
        let next = [
            InputCommand::Confirm,
            InputCommand::Jump,
            InputCommand::ThrowItem,
            InputCommand::Pause,
        ]
        .iter()
        .any(|command| pressed.contains(command));
        let mut transition = None;
        if next {
            if self.page + 1 < self.pages.len() {
                self.page += 1;
            } else {
                transition = Some(ScreenTransition::EpisodeComplete);
            }
        }
        TickResult {
            commands: self.render_information_page(),
            transition,
            sound_events: Vec::new(),
        }
    }

    fn render_information_page(&self) -> Vec<RenderCommand> {
        let (offset_x, offset_y) = self.pages[self.page];
        let mut commands = vec![RenderCommand::Clear { color: 0 }];
        commands.extend(render_intro_page_background(
            &self.intro,
            &self.dma,
            offset_x,
            offset_y,
        ));
        for object in self.intro.objects() {
            let x = i32::from(object.x()) + offset_x;
            let y = i32::from(object.y()) + offset_y;
            if !matches!(object.object_type(), 20 | 21)
                || !(0..320).contains(&x)
                || !(0..200).contains(&y)
            {
                continue;
            }
            let Some(text) = object
                .string_index()
                .and_then(|index| self.intro.strings().get(index))
            else {
                continue;
            };
            if text.value().is_empty() {
                continue;
            }
            commands.push(RenderCommand::DrawText {
                text: text.value().to_owned(),
                x,
                y,
                color_index: object.x_speed().clamp(0, 7) as u8,
                font: if object.object_type() == 21 {
                    FontSize::Big
                } else {
                    FontSize::Small
                },
            });
        }
        if self.pages.len() > 1 && !self.ending {
            commands.push(RenderCommand::FillRect {
                x: 4,
                y: 188,
                width: 312,
                height: 12,
                color: 0,
            });
            commands.push(RenderCommand::DrawText {
                text: format!(
                    "{} / {}   ARROWS PAGE   ESC BACK",
                    self.page + 1,
                    self.pages.len()
                ),
                x: 12,
                y: 190,
                color_index: 7,
                font: FontSize::Small,
            });
        }
        commands
    }
}

impl ScreenHandler for IntroStaticScreen {
    /// Requests the soundtrack declared in the intro board.
    fn music_track(&self) -> Option<&str> {
        super::first_music_track(&self.intro)
    }

    fn accepts_buffered_navigation(&self) -> bool {
        !self.pages.is_empty()
    }

    /// Renders the viewport and transitions to the start menu on key press or
    /// after [`AUTO_ADVANCE_TICKS`] ticks.
    fn tick(&mut self, input: &ActiveInput, _state: &mut RuntimeState) -> TickResult {
        if self.ending {
            return self.tick_ending(input);
        }
        if !self.pages.is_empty() {
            let pressed: ActiveInput = input.difference(&self.held).copied().collect();
            self.held.clone_from(input);
            let next =
                pressed.contains(&InputCommand::Confirm) || pressed.contains(&InputCommand::Jump);
            let back =
                pressed.contains(&InputCommand::Pause) || pressed.contains(&InputCommand::Quit);
            let transition = (back || (next && self.page + 1 == self.pages.len()))
                .then_some(ScreenTransition::StartMenu);
            if transition.is_none() {
                if next
                    || pressed.contains(&InputCommand::MoveRight)
                    || pressed.contains(&InputCommand::Duck)
                {
                    self.page = (self.page + 1).min(self.pages.len() - 1);
                } else if pressed.contains(&InputCommand::MoveLeft)
                    || pressed.contains(&InputCommand::Up)
                {
                    self.page = self.page.saturating_sub(1);
                }
            }
            return TickResult {
                commands: self.render_information_page(),
                transition,
                sound_events: Vec::new(),
            };
        }
        self.ticks = self.ticks.saturating_add(1);
        let commands =
            render_intro_background(&self.intro, &self.dma, self.offset_x, self.offset_y);
        let transition = if !input.is_empty() || self.ticks >= AUTO_ADVANCE_TICKS {
            Some(ScreenTransition::StartMenu)
        } else {
            None
        };
        TickResult {
            commands,
            transition,
            sound_events: Vec::new(),
        }
    }
}

/// Creates the story screen.
///
/// Viewport offset `(-36 * 16, -2 * 16)` = `(-576, -32)` from
/// `StoryScreenJill1Handler::centerScreen` in the Java reference.
pub fn story_screen(intro: JnFile, dma: DmaFile) -> IntroStaticScreen {
    IntroStaticScreen::information_pages(intro, dma, &[(-576, -32)])
}

/// Creates an episode's closing pages from `board` (the ending board just
/// finished). Each page is the 320 x 200 view whose top-left world pixel is
/// the given origin: DOS draws page 1 of Episode 2 with board 20's
/// checkpoint c200 at (0, 256) in the screen's top-left corner (probe
/// `a2-endk`). A fresh SHIFT / ALT / ENTER / ESC turns the page; after the
/// last one the episode is complete.
///
/// Sprites placed on the pages (DOS shows Jill and some creatures there)
/// are not drawn; only the tiles and the authored text are.
pub fn ending_screen(board: JnFile, dma: DmaFile, origins: Vec<(i32, i32)>) -> IntroStaticScreen {
    let pages: Vec<(i32, i32)> = origins.iter().map(|&(x, y)| (-x, -y)).collect();
    let first = pages.first().copied().unwrap_or((0, 0));
    let mut screen = IntroStaticScreen::new(board, dma, first.0, first.1);
    screen.pages = if pages.is_empty() { vec![first] } else { pages };
    screen.ending = true;
    screen
}

/// Creates the credits screen.
///
/// Viewport offset `(-15 * 16, 0)` = `(-240, 0)` from
/// `CreditScreenJill1Handler::centerScreen` in the Java reference.
pub fn credits_screen(intro: JnFile, dma: DmaFile) -> IntroStaticScreen {
    IntroStaticScreen::information_pages(intro, dma, &[(-240, 0)])
}

/// Creates the ordering-info screen.
///
/// Viewport offset `(-14 * 16, -15 * 16)` = `(-224, -240)` from
/// `OrderingInfoScreenJill1Handler::newScreen(14, 15)` in the Java reference.
pub fn ordering_info_screen(intro: JnFile, dma: DmaFile) -> IntroStaticScreen {
    IntroStaticScreen::information_pages(
        intro,
        dma,
        &[(-224, -240), (-16, -560), (-320, -560), (-576, -240)],
    )
}

/// Creates the noisemaker screen.
///
/// Viewport offset `(-62 * 16, 0)` = `(-992, 0)` from
/// `NoisemakerScreenJill1Handler::centerScreen` in the Java reference.
pub fn noisemaker_screen(intro: JnFile, dma: DmaFile, sounds: &VclFile) -> NoisemakerScreen {
    NoisemakerScreen {
        background: IntroStaticScreen::new(intro, dma, -992, 0),
        slots: sounds
            .sounds()
            .iter()
            .enumerate()
            .filter_map(|(index, sound)| sound.as_ref().map(|_| index))
            .collect(),
        selection: 0,
        held: ActiveInput::new(),
    }
}

/// A persistent browser for the original episode's digitized effects.
pub struct NoisemakerScreen {
    /// Existing Noisemaker backdrop.
    background: IntroStaticScreen,
    /// Available sample indices in bank order, excluding empty slots.
    slots: Vec<usize>,
    /// Currently selected populated slot.
    selection: usize,
    /// Last input state for one-shot navigation and playback.
    held: ActiveInput,
}

impl ScreenHandler for NoisemakerScreen {
    /// Browses and plays samples, returning to the title on Escape or Q.
    fn tick(&mut self, input: &ActiveInput, _state: &mut RuntimeState) -> TickResult {
        let pressed: ActiveInput = input.difference(&self.held).copied().collect();
        self.held.clone_from(input);
        let mut sound_events = Vec::new();
        let transition = (pressed.contains(&InputCommand::Pause)
            || pressed.contains(&InputCommand::Quit))
        .then_some(ScreenTransition::StartMenu);
        if transition.is_none() && !self.slots.is_empty() {
            if pressed.contains(&InputCommand::MoveLeft) || pressed.contains(&InputCommand::Up) {
                self.selection = (self.selection + self.slots.len() - 1) % self.slots.len();
            } else if pressed.contains(&InputCommand::MoveRight)
                || pressed.contains(&InputCommand::Duck)
            {
                self.selection = (self.selection + 1) % self.slots.len();
            }
            if pressed.contains(&InputCommand::Confirm) || pressed.contains(&InputCommand::Jump) {
                sound_events.push(SoundEvent::PreviewSample(self.slots[self.selection]));
            }
        }
        let background = &self.background;
        let mut commands = render_intro_background(
            &background.intro,
            &background.dma,
            background.offset_x,
            background.offset_y,
        );
        let label = self.slots.get(self.selection).map_or_else(
            || "NO SAMPLES AVAILABLE".to_owned(),
            |slot| {
                format!(
                    "SOUND {slot:02}   {}/{}",
                    self.selection + 1,
                    self.slots.len()
                )
            },
        );
        commands.push(RenderCommand::FillRect {
            x: 86,
            y: 128,
            width: 214,
            height: 34,
            color: 0,
        });
        commands.push(RenderCommand::DrawText {
            text: label,
            x: 94,
            y: 134,
            color_index: 7,
            font: FontSize::Big,
        });
        commands.push(RenderCommand::DrawText {
            text: "ARROWS SELECT  ENTER PLAYS  ESC BACK".to_owned(),
            x: 92,
            y: 149,
            color_index: 7,
            font: FontSize::Small,
        });
        TickResult {
            commands,
            transition,
            sound_events,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AUTO_ADVANCE_TICKS, IntroStaticScreen};
    use jill_core::runtime::RuntimeState;
    use jill_core::{ActiveInput, InputCommand, ScreenHandler, ScreenTransition};
    use jill_data::dma::DmaFile;
    use jill_data::jn::JnFile;

    /// Minimal `JnFile` byte count: 128×64 background (u16 each) + u16 object
    /// count (0) + 70-byte save-data block.
    const JN_MIN_BYTES: usize = 128 * 64 * 2 + 2 + 70;

    /// Builds a minimal all-zero `JnFile` for use in unit tests.
    fn zero_jn() -> JnFile {
        JnFile::from_bytes(vec![0u8; JN_MIN_BYTES]).expect("zero JN should parse")
    }

    /// Builds a minimal empty `DmaFile` for use in unit tests.
    fn empty_dma() -> DmaFile {
        DmaFile::from_bytes(vec![]).expect("empty DMA should parse")
    }

    /// Navigates populated sample slots, plays once per press, and stays open until Escape.
    #[test]
    fn noisemaker_previews_populated_slots_without_leaving_the_screen() {
        let mut screen = super::NoisemakerScreen {
            background: IntroStaticScreen::new(zero_jn(), empty_dma(), 0, 0),
            slots: vec![1, 5],
            selection: 0,
            held: ActiveInput::new(),
        };
        let mut state = RuntimeState::new();
        screen.tick(&ActiveInput::from([InputCommand::MoveRight]), &mut state);
        let enter = ActiveInput::from([InputCommand::Confirm]);
        let preview = screen.tick(&enter, &mut state);
        assert_eq!(preview.transition, None);
        assert_eq!(
            preview.sound_events,
            vec![jill_core::SoundEvent::PreviewSample(5)]
        );
        assert!(screen.tick(&enter, &mut state).sound_events.is_empty());
        let close = screen.tick(&ActiveInput::from([InputCommand::Pause]), &mut state);
        assert_eq!(close.transition, Some(ScreenTransition::StartMenu));
    }

    /// Unit under test: `IntroStaticScreen::tick` transitions to start menu on
    /// any key press regardless of elapsed ticks.
    #[test]
    fn any_key_press_transitions_to_start_menu() {
        let mut screen = IntroStaticScreen::new(zero_jn(), empty_dma(), 0, 0);
        let mut input = ActiveInput::new();
        input.insert(InputCommand::Jump);
        let result = screen.tick(&input, &mut RuntimeState::new());
        assert_eq!(result.transition, Some(ScreenTransition::StartMenu));
    }

    /// Unit under test: `IntroStaticScreen::tick` does not transition before
    /// the auto-advance threshold when no key is pressed.
    #[test]
    fn no_transition_before_auto_advance_threshold() {
        let mut screen = IntroStaticScreen::new(zero_jn(), empty_dma(), 0, 0);
        let input = ActiveInput::new();
        // Tick up to one before the threshold; no transition expected yet.
        for _ in 0..(AUTO_ADVANCE_TICKS - 1) {
            let result = screen.tick(&input, &mut RuntimeState::new());
            assert_eq!(
                result.transition, None,
                "must not transition before threshold"
            );
        }
    }

    /// Unit under test: `IntroStaticScreen::tick` auto-transitions at the
    /// auto-advance threshold when no key is pressed.
    #[test]
    fn auto_advances_to_start_menu_at_threshold() {
        let mut screen = IntroStaticScreen::new(zero_jn(), empty_dma(), 0, 0);
        let input = ActiveInput::new();
        // Exhaust the ticks until the threshold fires.
        for _ in 0..AUTO_ADVANCE_TICKS {
            screen.tick(&input, &mut RuntimeState::new());
        }
        let result = screen.tick(&input, &mut RuntimeState::new());
        assert_eq!(result.transition, Some(ScreenTransition::StartMenu));
    }
}
