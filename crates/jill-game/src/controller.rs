//! Windows gamepad input sampled independently of the fixed game clock.
//!
//! Two device paths feed one abstract [`PadButton`] layout:
//!
//! * Xbox-family pads (XInput / GIP) through `Windows.Gaming.Input.Gamepad`.
//! * Sony DualSense, DualSense Edge and DualShock 4 (USB and Bluetooth)
//!   through `Windows.Gaming.Input.RawGameController`, which exposes the pad's
//!   generic HID report. Windows does not surface Sony pads as `Gamepad`, so
//!   no extra HID driver or library is needed.
//!
//! Movement (D-pad / left stick) is fixed. The gameplay actions in
//! [`ControllerAction`] are remappable; Menu / Options always opens Settings
//! so a bad mapping can never lock the player out.

use std::time::{Duration, Instant};

use jill_core::{ActiveInput, InputCommand};

#[cfg(windows)]
use windows::Gaming::Input::{
    GameControllerSwitchPosition, Gamepad, GamepadButtons, GamepadReading, RawGameController,
};

/// Poll interval while a pad is connected (120 Hz).
const INPUT_INTERVAL: Duration = Duration::from_micros(8_333);
/// Poll interval while no pad is connected.
const DISCONNECTED_INTERVAL: Duration = Duration::from_millis(250);

/// Sony's USB vendor id.
const SONY_VENDOR_ID: u16 = 0x054C;
/// Sony product ids with the DualSense / DualShock 4 generic HID button order.
const SONY_PRODUCT_IDS: &[u16] = &[0x0CE6, 0x0DF2, 0x05C4, 0x09CC, 0x0BA0];

/// Physical button family, used for on-screen labels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PadFamily {
    /// No pad connected.
    #[default]
    None,
    /// Xbox-compatible pad via `Gamepad`.
    Xbox,
    /// Sony DualSense / DualShock via `RawGameController`.
    PlayStation,
}

/// Device-neutral face, shoulder and system buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PadButton {
    /// A / Cross.
    South,
    /// B / Circle.
    East,
    /// X / Square.
    West,
    /// Y / Triangle.
    North,
    /// LB / L1.
    LeftShoulder,
    /// RB / R1.
    RightShoulder,
    /// LT / L2.
    LeftTrigger,
    /// RT / R2.
    RightTrigger,
    /// View / Create.
    Select,
    /// Menu / Options (reserved for Settings).
    Start,
    /// Left stick click.
    LeftStick,
    /// Right stick click.
    RightStick,
    /// DualSense touchpad click.
    Touchpad,
}

impl PadButton {
    /// Buttons that may be assigned to a [`ControllerAction`].
    const BINDABLE: [Self; 12] = [
        Self::South,
        Self::East,
        Self::West,
        Self::North,
        Self::LeftShoulder,
        Self::RightShoulder,
        Self::LeftTrigger,
        Self::RightTrigger,
        Self::Select,
        Self::LeftStick,
        Self::RightStick,
        Self::Touchpad,
    ];

    /// Bit used in [`PadState::buttons`].
    const fn bit(self) -> u32 {
        1 << self as u32
    }

    /// Stable name used in the settings file.
    fn key(self) -> &'static str {
        match self {
            Self::South => "south",
            Self::East => "east",
            Self::West => "west",
            Self::North => "north",
            Self::LeftShoulder => "left_shoulder",
            Self::RightShoulder => "right_shoulder",
            Self::LeftTrigger => "left_trigger",
            Self::RightTrigger => "right_trigger",
            Self::Select => "select",
            Self::Start => "start",
            Self::LeftStick => "left_stick",
            Self::RightStick => "right_stick",
            Self::Touchpad => "touchpad",
        }
    }

    /// Parses [`key`](Self::key) output; `Start` is never bindable.
    fn from_key(key: &str) -> Option<Self> {
        Self::BINDABLE.into_iter().find(|button| button.key() == key)
    }

    /// On-screen label for the given pad family.
    fn label(self, family: PadFamily) -> &'static str {
        if family == PadFamily::PlayStation {
            match self {
                Self::South => "CROSS",
                Self::East => "CIRCLE",
                Self::West => "SQUARE",
                Self::North => "TRIANGLE",
                Self::LeftShoulder => "L1",
                Self::RightShoulder => "R1",
                Self::LeftTrigger => "L2",
                Self::RightTrigger => "R2",
                Self::Select => "CREATE",
                Self::Start => "OPTIONS",
                Self::LeftStick => "L3",
                Self::RightStick => "R3",
                Self::Touchpad => "TOUCHPAD",
            }
        } else {
            match self {
                Self::South => "A",
                Self::East => "B",
                Self::West => "X",
                Self::North => "Y",
                Self::LeftShoulder => "LB",
                Self::RightShoulder => "RB",
                Self::LeftTrigger => "LT",
                Self::RightTrigger => "RT",
                Self::Select => "VIEW",
                Self::Start => "MENU",
                Self::LeftStick => "LS",
                Self::RightStick => "RS",
                Self::Touchpad => "TOUCHPAD",
            }
        }
    }
}

/// A remappable gameplay action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControllerAction {
    /// Jump; also confirms in menus.
    Jump,
    /// Throw the held item.
    Throw,
    /// Back / pause.
    Back,
    /// Save game.
    Save,
    /// Restore game.
    Restore,
    /// Previous inventory item.
    PrevItem,
    /// Next inventory item.
    NextItem,
}

impl ControllerAction {
    /// Every action, in settings-page order.
    pub(crate) const ALL: [Self; 7] = [
        Self::Jump,
        Self::Throw,
        Self::Back,
        Self::Save,
        Self::Restore,
        Self::PrevItem,
        Self::NextItem,
    ];

    /// Settings-page label.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Jump => "JUMP / CONFIRM",
            Self::Throw => "THROW",
            Self::Back => "BACK / PAUSE",
            Self::Save => "SAVE",
            Self::Restore => "RESTORE",
            Self::PrevItem => "PREVIOUS ITEM",
            Self::NextItem => "NEXT ITEM",
        }
    }

    /// Stable name used in the settings file.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Jump => "jump",
            Self::Throw => "throw",
            Self::Back => "back",
            Self::Save => "save",
            Self::Restore => "restore",
            Self::PrevItem => "prev_item",
            Self::NextItem => "next_item",
        }
    }

    /// Game command emitted while the bound button is held.
    fn command(self) -> InputCommand {
        match self {
            Self::Jump => InputCommand::Jump,
            Self::Throw => InputCommand::ThrowItem,
            Self::Back => InputCommand::Pause,
            Self::Save => InputCommand::Save,
            Self::Restore => InputCommand::Restore,
            Self::PrevItem => InputCommand::PrevInventory,
            Self::NextItem => InputCommand::NextInventory,
        }
    }

    /// Index into [`Bindings`].
    fn index(self) -> usize {
        self as usize
    }
}

/// One button per [`ControllerAction`], indexed by [`ControllerAction::index`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Bindings([PadButton; 7]);

impl Default for Bindings {
    fn default() -> Self {
        Self([
            PadButton::South,
            PadButton::West,
            PadButton::East,
            PadButton::North,
            PadButton::Select,
            PadButton::LeftShoulder,
            PadButton::RightShoulder,
        ])
    }
}

impl Bindings {
    /// Assigns `button` to `action`. An action already using `button` takes
    /// over `action`'s previous button, so no button is bound twice and no
    /// action is left unbound.
    fn assign(&mut self, action: ControllerAction, button: PadButton) {
        let previous = self.0[action.index()];
        if let Some(other) = self.0.iter_mut().find(|bound| **bound == button) {
            *other = previous;
        }
        self.0[action.index()] = button;
    }

    /// Serializes as `(action key, button key)` pairs.
    pub(crate) fn to_pairs(self) -> Vec<(&'static str, &'static str)> {
        ControllerAction::ALL
            .into_iter()
            .map(|action| (action.key(), self.0[action.index()].key()))
            .collect()
    }

    /// Rebuilds bindings from saved pairs; unknown or conflicting entries fall
    /// back to defaults.
    pub(crate) fn from_pairs<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut bindings = Self::default();
        for (action, button) in pairs {
            let action = ControllerAction::ALL.into_iter().find(|a| a.key() == action);
            if let (Some(action), Some(button)) = (action, PadButton::from_key(button)) {
                bindings.assign(action, button);
            }
        }
        bindings
    }
}

/// One controller sample in device-neutral form.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PadState {
    /// Which family produced the sample.
    family: PadFamily,
    /// Bitset of [`PadButton::bit`].
    buttons: u32,
    /// -1 left, 0 neutral, 1 right (D-pad wins over stick).
    horizontal: i32,
    /// 1 up, 0 neutral, -1 down (D-pad wins over stick).
    vertical: i32,
}

impl PadState {
    /// Whether nothing is pressed or deflected.
    fn is_neutral(&self) -> bool {
        self.buttons == 0 && self.horizontal == 0 && self.vertical == 0
    }
}

/// In-progress remap capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Capture {
    /// Action receiving the next press.
    action: ControllerAction,
    /// The pad must be released fully before a press is accepted.
    waiting_for_neutral: bool,
}

/// Polled controller state, latched presses and remapping.
#[derive(Default)]
pub(crate) struct ControllerInput {
    /// Commands currently held.
    held: ActiveInput,
    /// Commands pressed since the last consumption.
    pending: ActiveInput,
    /// Ignore the pad until it is neutral (after focus loss, reconnect, menus).
    needs_neutral: bool,
    /// Buttons ignored until released (a button that was just bound).
    suppressed: u32,
    /// Start was pressed since the last [`take_settings_press`](Self::take_settings_press).
    settings_pressed: bool,
    /// Whether Start was down in the previous sample.
    start_held: bool,
    /// Family of the active pad.
    family: PadFamily,
    /// Action-to-button bindings.
    bindings: Bindings,
    /// Active remap capture.
    capture: Option<Capture>,
    /// Next instant at which to sample.
    next_poll: Option<Instant>,
    /// Active Xbox pad.
    #[cfg(windows)]
    gamepad: Option<Gamepad>,
    /// Active Sony pad.
    #[cfg(windows)]
    raw: Option<RawGameController>,
}

impl ControllerInput {
    /// Samples the pad when due.
    pub(crate) fn poll(&mut self, now: Instant, menu_navigation: bool) {
        if self.next_poll.is_some_and(|next| next > now) {
            return;
        }
        let reading = self.read_state();
        let interval = if reading.is_some() {
            INPUT_INTERVAL
        } else {
            DISCONNECTED_INTERVAL
        };
        self.next_poll = Some(now + interval);
        self.update(reading, menu_navigation);
    }

    /// Applies one sample.
    fn update(&mut self, reading: Option<PadState>, menu_navigation: bool) {
        let Some(mut state) = reading else {
            self.family = PadFamily::None;
            self.clear_commands();
            self.start_held = false;
            return;
        };
        self.family = state.family;
        let start = state.buttons & PadButton::Start.bit() != 0;
        let start_edge = start && !self.start_held;
        self.start_held = start;
        state.buttons &= !PadButton::Start.bit();

        if let Some(capture) = self.capture.as_mut() {
            if start_edge {
                self.capture = None;
                self.needs_neutral = true;
                return;
            }
            if capture.waiting_for_neutral {
                capture.waiting_for_neutral = state.buttons != 0;
                return;
            }
            if let Some(button) = PadButton::BINDABLE
                .into_iter()
                .find(|button| state.buttons & button.bit() != 0)
            {
                self.bindings.assign(capture.action, button);
                self.capture = None;
                self.suppressed |= button.bit();
                self.needs_neutral = true;
            }
            return;
        }

        if start_edge {
            self.settings_pressed = true;
        }
        self.suppressed &= state.buttons;
        state.buttons &= !self.suppressed;
        if self.needs_neutral {
            self.needs_neutral = !state.is_neutral();
            return;
        }
        let commands = self.commands_from_state(&state);
        self.pending
            .extend(commands.difference(&self.held).copied().filter(|command| {
                !matches!(command, InputCommand::MoveLeft | InputCommand::MoveRight)
                    || menu_navigation
            }));
        self.held = commands;
    }

    /// Converts a sample into game commands through the bindings.
    fn commands_from_state(&self, state: &PadState) -> ActiveInput {
        use InputCommand::*;
        let mut commands: ActiveInput = [
            (MoveLeft, state.horizontal < 0),
            (MoveRight, state.horizontal > 0),
            (Up, state.vertical > 0),
            (Duck, state.vertical < 0),
        ]
        .into_iter()
        .filter_map(|(command, on)| on.then_some(command))
        .collect();
        for action in ControllerAction::ALL {
            if state.buttons & self.bindings.0[action.index()].bit() != 0 {
                commands.insert(action.command());
            }
        }
        commands
    }

    /// Drops held and pending commands and waits for a neutral pad.
    fn clear_commands(&mut self) {
        self.held.clear();
        self.pending.clear();
        self.needs_neutral = true;
    }

    /// Drops input on focus loss or menu transitions.
    pub(crate) fn suspend(&mut self) {
        self.clear_commands();
        self.next_poll = None;
    }

    /// Earliest instant the event loop must wake for the next poll.
    pub(crate) fn wake_by(&self, deadline: Instant) -> Instant {
        self.next_poll.map_or(deadline, |poll| poll.min(deadline))
    }

    /// Whether `command` is held or pending.
    pub(crate) fn controls(&self, command: InputCommand) -> bool {
        self.held.contains(&command) || self.pending.contains(&command)
    }

    /// Adds held commands and consumes pending ones.
    pub(crate) fn merge_into(&mut self, active: &mut ActiveInput) {
        active.extend(self.held.iter().copied());
        active.append(&mut self.pending);
    }

    /// Consumes a Menu / Options press.
    pub(crate) fn take_settings_press(&mut self) -> bool {
        std::mem::take(&mut self.settings_pressed)
    }

    /// Connected pad description for the settings page.
    pub(crate) fn device_label(&self) -> &'static str {
        match self.family {
            PadFamily::None => "NO CONTROLLER",
            PadFamily::Xbox => "XBOX CONTROLLER",
            PadFamily::PlayStation => "DUALSENSE / DUALSHOCK",
        }
    }

    /// Label of the button bound to `action`, in the active pad's naming.
    pub(crate) fn binding_label(&self, action: ControllerAction) -> &'static str {
        if self.capture.is_some_and(|capture| capture.action == action) {
            return "...";
        }
        self.bindings.0[action.index()].label(self.family)
    }

    /// Starts capturing a new button for `action`.
    pub(crate) fn begin_binding(&mut self, action: ControllerAction) {
        self.capture = Some(Capture {
            action,
            waiting_for_neutral: true,
        });
        self.held.clear();
        self.pending.clear();
    }

    /// Whether a remap capture is active.
    pub(crate) fn binding_in_progress(&self) -> bool {
        self.capture.is_some()
    }

    /// Abandons a remap capture, keeping the old binding.
    pub(crate) fn cancel_binding(&mut self) {
        self.capture = None;
        self.needs_neutral = true;
    }

    /// Restores default bindings.
    pub(crate) fn reset_bindings(&mut self) {
        self.bindings = Bindings::default();
    }

    /// Current bindings, for persistence.
    pub(crate) fn bindings(&self) -> Bindings {
        self.bindings
    }

    /// Replaces bindings, e.g. from the settings file.
    pub(crate) fn set_bindings(&mut self, bindings: Bindings) {
        self.bindings = bindings;
    }

    /// Reads the first Xbox pad, otherwise the first Sony pad.
    #[cfg(windows)]
    fn read_state(&mut self) -> Option<PadState> {
        let gamepad = Gamepad::Gamepads().ok().and_then(|pads| pads.GetAt(0).ok());
        if gamepad != self.gamepad {
            self.clear_commands();
            self.gamepad = gamepad;
        }
        if let Some(pad) = &self.gamepad {
            self.raw = None;
            return pad.GetCurrentReading().ok().map(state_from_gamepad);
        }
        let raw = RawGameController::RawGameControllers().ok().and_then(|pads| {
            pads.into_iter().find(|pad| {
                pad.HardwareVendorId().ok() == Some(SONY_VENDOR_ID)
                    && pad
                        .HardwareProductId()
                        .is_ok_and(|id| SONY_PRODUCT_IDS.contains(&id))
            })
        });
        if raw != self.raw {
            self.clear_commands();
            self.raw = raw;
        }
        let pad = self.raw.as_ref()?;
        let buttons = usize::try_from(pad.ButtonCount().ok()?).ok()?;
        let switches = usize::try_from(pad.SwitchCount().ok()?).ok()?;
        let axes = usize::try_from(pad.AxisCount().ok()?).ok()?;
        let mut button_values = vec![false; buttons];
        let mut switch_values = vec![GameControllerSwitchPosition::Center; switches];
        let mut axis_values = vec![0.5; axes];
        pad.GetCurrentReading(&mut button_values, &mut switch_values, &mut axis_values)
            .ok()?;
        Some(state_from_sony(
            &button_values,
            switch_values.first().map(|s| s.0),
            &axis_values,
        ))
    }

    /// Non-Windows builds have no pad support.
    #[cfg(not(windows))]
    fn read_state(&mut self) -> Option<PadState> {
        None
    }
}

/// Analog stick dead zone for the Xbox `[-1, 1]` range.
const STICK_DEAD_ZONE: f64 = 0.35;

/// Resolves D-pad first, then stick.
fn direction(negative: bool, positive: bool, stick: f64) -> i32 {
    if negative {
        -1
    } else if positive {
        1
    } else {
        i32::from(stick > STICK_DEAD_ZONE) - i32::from(stick < -STICK_DEAD_ZONE)
    }
}

/// Converts an Xbox `GamepadReading`.
#[cfg(windows)]
fn state_from_gamepad(reading: GamepadReading) -> PadState {
    let b = reading.Buttons;
    let has = |button: GamepadButtons| b.contains(button);
    let mut buttons = 0;
    for (on, button) in [
        (has(GamepadButtons::A), PadButton::South),
        (has(GamepadButtons::B), PadButton::East),
        (has(GamepadButtons::X), PadButton::West),
        (has(GamepadButtons::Y), PadButton::North),
        (has(GamepadButtons::LeftShoulder), PadButton::LeftShoulder),
        (has(GamepadButtons::RightShoulder), PadButton::RightShoulder),
        (reading.LeftTrigger > 0.5, PadButton::LeftTrigger),
        (reading.RightTrigger > 0.5, PadButton::RightTrigger),
        (has(GamepadButtons::View), PadButton::Select),
        (has(GamepadButtons::Menu), PadButton::Start),
        (has(GamepadButtons::LeftThumbstick), PadButton::LeftStick),
        (has(GamepadButtons::RightThumbstick), PadButton::RightStick),
    ] {
        if on {
            buttons |= button.bit();
        }
    }
    PadState {
        family: PadFamily::Xbox,
        buttons,
        horizontal: direction(
            has(GamepadButtons::DPadLeft),
            has(GamepadButtons::DPadRight),
            reading.LeftThumbstickX,
        ),
        vertical: direction(
            has(GamepadButtons::DPadDown),
            has(GamepadButtons::DPadUp),
            reading.LeftThumbstickY,
        ),
    }
}

/// Converts a Sony generic-HID reading.
///
/// Button order (DualSense and DualShock 4, USB and Bluetooth): Square,
/// Cross, Circle, Triangle, L1, R1, L2, R2, Create/Share, Options, L3, R3,
/// PS, Touchpad. The hat switch uses `GameControllerSwitchPosition` values
/// (1 = Up, clockwise to 8 = UpLeft). Axes are `[0, 1]` with 0.5 centered;
/// axis 0 is left-stick X and axis 1 left-stick Y (increasing downward).
fn state_from_sony(buttons: &[bool], hat: Option<i32>, axes: &[f64]) -> PadState {
    const ORDER: [Option<PadButton>; 14] = [
        Some(PadButton::West),
        Some(PadButton::South),
        Some(PadButton::East),
        Some(PadButton::North),
        Some(PadButton::LeftShoulder),
        Some(PadButton::RightShoulder),
        Some(PadButton::LeftTrigger),
        Some(PadButton::RightTrigger),
        Some(PadButton::Select),
        Some(PadButton::Start),
        Some(PadButton::LeftStick),
        Some(PadButton::RightStick),
        None,
        Some(PadButton::Touchpad),
    ];
    let mut bits = 0;
    for (pressed, button) in buttons.iter().zip(ORDER) {
        if let (true, Some(button)) = (*pressed, button) {
            bits |= button.bit();
        }
    }
    // Switch positions: 0 Center, 1 Up, 2 UpRight, 3 Right, 4 DownRight,
    // 5 Down, 6 DownLeft, 7 Left, 8 UpLeft.
    let hat = hat.unwrap_or(0);
    let hat_up = matches!(hat, 1 | 2 | 8);
    let hat_right = matches!(hat, 2..=4);
    let hat_down = matches!(hat, 4..=6);
    let hat_left = matches!(hat, 6..=8);
    let stick = |index: usize| axes.get(index).map_or(0.0, |value| (value - 0.5) * 2.0);
    PadState {
        family: PadFamily::PlayStation,
        buttons: bits,
        horizontal: direction(hat_left, hat_right, stick(0)),
        vertical: direction(hat_down, hat_up, -stick(1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use InputCommand::*;

    /// Builds an Xbox-family sample with the given buttons.
    fn pad(buttons: &[PadButton], horizontal: i32) -> Option<PadState> {
        Some(PadState {
            family: PadFamily::Xbox,
            buttons: buttons.iter().fold(0, |bits, b| bits | b.bit()),
            horizontal,
            vertical: 0,
        })
    }

    /// A tap between ticks is latched once; keyboard input merges in.
    #[test]
    fn brief_jump_is_latched_and_keyboard_controls_coexist() {
        let mut input = ControllerInput::default();
        input.update(pad(&[PadButton::South], 1), false);
        input.update(pad(&[], 0), false);
        let mut keyboard = ActiveInput::from([MoveLeft]);
        input.merge_into(&mut keyboard);
        assert_eq!(keyboard, ActiveInput::from([Jump, MoveLeft]));
        keyboard.clear();
        input.merge_into(&mut keyboard);
        assert!(keyboard.is_empty());
    }

    /// Menus keep short left/right taps.
    #[test]
    fn menus_retain_short_navigation_and_confirmation_taps() {
        let mut input = ControllerInput::default();
        input.update(pad(&[PadButton::South], 1), true);
        input.update(pad(&[], 0), true);
        let mut commands = ActiveInput::new();
        input.merge_into(&mut commands);
        assert_eq!(commands, ActiveInput::from([MoveRight, Jump]));
    }

    /// Focus loss and disconnect wait for a neutral pad.
    #[test]
    fn focus_and_disconnect_discard_presses_until_the_pad_is_neutral() {
        let mut input = ControllerInput::default();
        input.update(pad(&[PadButton::South], 0), false);
        input.suspend();
        input.update(pad(&[PadButton::South], 0), false);
        assert!(!input.controls(Jump));
        input.update(pad(&[], 0), false);
        input.update(pad(&[PadButton::South], 0), false);
        assert!(input.controls(Jump));
        input.update(None, false);
        assert!(!input.controls(Jump));
        assert_eq!(input.device_label(), "NO CONTROLLER");
    }

    /// Menu / Options opens settings, never a game command.
    #[test]
    fn start_button_requests_settings_only_on_its_press_edge() {
        let mut input = ControllerInput::default();
        input.update(pad(&[PadButton::Start], 0), false);
        assert!(input.take_settings_press());
        input.update(pad(&[PadButton::Start], 0), false);
        assert!(!input.take_settings_press());
        assert!(!input.controls(Pause));
    }

    /// Capture waits for release, binds the next press, swaps the old
    /// button onto the displaced action, and suppresses the new button until
    /// it is released.
    #[test]
    fn remap_capture_swaps_duplicates_and_suppresses_the_mapped_button() {
        let mut input = ControllerInput::default();
        input.update(pad(&[PadButton::South], 0), true);
        input.begin_binding(ControllerAction::Jump);
        assert!(input.binding_in_progress());
        // Still holding the button that confirmed the menu entry: ignored.
        input.update(pad(&[PadButton::South], 0), true);
        assert!(input.binding_in_progress());
        input.update(pad(&[], 0), true);
        input.update(pad(&[PadButton::West], 0), true);
        assert!(!input.binding_in_progress());
        assert_eq!(input.binding_label(ControllerAction::Jump), "X");
        assert_eq!(input.binding_label(ControllerAction::Throw), "A");
        // The just-mapped button stays silent until released.
        input.update(pad(&[PadButton::West], 0), false);
        assert!(!input.controls(Jump));
        input.update(pad(&[], 0), false);
        input.update(pad(&[PadButton::West], 0), false);
        assert!(input.controls(Jump));
        input.reset_bindings();
        assert_eq!(input.bindings(), Bindings::default());
    }

    /// Start cancels a capture and keeps the old binding.
    #[test]
    fn start_cancels_capture() {
        let mut input = ControllerInput::default();
        input.begin_binding(ControllerAction::Save);
        input.update(pad(&[], 0), true);
        input.update(pad(&[PadButton::Start], 0), true);
        assert!(!input.binding_in_progress());
        assert!(!input.take_settings_press());
        assert_eq!(input.bindings(), Bindings::default());
    }

    /// Saved bindings round-trip; junk falls back to defaults.
    #[test]
    fn bindings_round_trip_through_pairs() {
        let mut bindings = Bindings::default();
        bindings.assign(ControllerAction::Save, PadButton::RightTrigger);
        let pairs = bindings.to_pairs();
        assert_eq!(Bindings::from_pairs(pairs), bindings);
        assert_eq!(
            Bindings::from_pairs([("jump", "start"), ("nope", "south")]),
            Bindings::default()
        );
    }

    /// Sony report order, hat switch, and stick axes.
    #[test]
    fn sony_reports_map_to_the_shared_layout() {
        let mut buttons = [false; 15];
        buttons[1] = true; // Cross
        buttons[9] = true; // Options
        buttons[13] = true; // Touchpad
        let state = state_from_sony(&buttons, Some(7), &[0.5, 0.5]);
        assert_eq!(state.family, PadFamily::PlayStation);
        assert_eq!(
            state.buttons,
            PadButton::South.bit() | PadButton::Start.bit() | PadButton::Touchpad.bit()
        );
        assert_eq!((state.horizontal, state.vertical), (-1, 0));
        let stick = state_from_sony(&[], Some(0), &[0.95, 0.05]);
        assert_eq!((stick.horizontal, stick.vertical), (1, 1));
        assert!(state_from_sony(&[], None, &[0.55, 0.45]).is_neutral());
        assert_eq!(PadButton::South.label(PadFamily::PlayStation), "CROSS");
    }

    /// Xbox readings map through the default bindings.
    #[cfg(windows)]
    #[test]
    fn windows_readings_map_gameplay_and_menu_controls() {
        let buttons = GamepadButtons::DPadLeft
            | GamepadButtons::A
            | GamepadButtons::X
            | GamepadButtons::B
            | GamepadButtons::Y
            | GamepadButtons::View
            | GamepadButtons::LeftShoulder
            | GamepadButtons::RightShoulder;
        let state = state_from_gamepad(GamepadReading {
            Buttons: buttons,
            LeftThumbstickX: 1.0,
            LeftThumbstickY: 0.75,
            ..GamepadReading::default()
        });
        let input = ControllerInput::default();
        assert_eq!(
            input.commands_from_state(&state),
            ActiveInput::from([
                MoveLeft,
                Up,
                Jump,
                ThrowItem,
                Pause,
                Save,
                Restore,
                PrevInventory,
                NextInventory,
            ])
        );
        assert!(
            state_from_gamepad(GamepadReading {
                LeftThumbstickX: 0.2,
                LeftThumbstickY: -0.1,
                ..GamepadReading::default()
            })
            .is_neutral()
        );
    }
}
