#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jill_audio::AudioBackend;
use jill_core::{FontSize, InputCommand, Palette, RenderCommand};
use jill_data::DataDirectory;
use jill_data::episode::Episode;
use jill_data::sha::ShaFile;
use jill_render::{Presenter, PresenterError, SurfaceError, VideoMode};
use thiserror::Error;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowAttributes, WindowId};

pub mod asset_cache;
mod controller;
pub mod entities;
pub mod level_config;
pub mod orchestrator;
mod preferences;
pub mod saves;
pub mod screens;
mod launcher;
mod settings;
pub mod status_bar;

use controller::{Bindings, ControllerInput};
use jill_core::ActiveInput;
use orchestrator::GameOrchestrator;
use preferences::Preferences;
use launcher::{Dosbox, EpisodeLauncher, LauncherAction};
use settings::{MenuAction, Setting, SettingsMenu};

/// Default keyboard mapping from physical keys to logical input commands.
///
/// Matches the original DOS Jill of the Jungle bindings and the
/// `keysControlText` entries in `control_area.json`: SHIFT jumps, ALT
/// throws the held inventory item. SPACE is kept as a secondary jump key
/// for Java-port parity (`SimpleGameKeyHandler` maps `VK_SHIFT` to jump),
/// and CTRL is kept as a secondary throw-item key for menu confirmation
/// in [`crate::screens::start_menu::StartMenuScreen`].
static INPUT_COMMAND_KEY_MAP: &[(KeyCode, InputCommand)] = &[
    (KeyCode::ArrowLeft, InputCommand::MoveLeft),
    (KeyCode::ArrowRight, InputCommand::MoveRight),
    (KeyCode::ArrowUp, InputCommand::Up),
    (KeyCode::Enter, InputCommand::Confirm),
    (KeyCode::NumpadEnter, InputCommand::Confirm),
    (KeyCode::Space, InputCommand::Jump),
    (KeyCode::ShiftLeft, InputCommand::Jump),
    (KeyCode::ShiftRight, InputCommand::Jump),
    (KeyCode::AltLeft, InputCommand::ThrowItem),
    (KeyCode::AltRight, InputCommand::ThrowItem),
    (KeyCode::ArrowDown, InputCommand::Duck),
    (KeyCode::ControlLeft, InputCommand::ThrowItem),
    (KeyCode::ControlRight, InputCommand::ThrowItem),
    (KeyCode::Tab, InputCommand::NextInventory),
    (KeyCode::Backspace, InputCommand::PrevInventory),
    (KeyCode::Escape, InputCommand::Pause),
    (KeyCode::KeyQ, InputCommand::Quit),
    (KeyCode::KeyN, InputCommand::ToggleNoise),
    (KeyCode::KeyT, InputCommand::ToggleTurtle),
    (KeyCode::KeyS, InputCommand::Save),
    (KeyCode::KeyR, InputCommand::Restore),
    (KeyCode::F1, InputCommand::Help),
    (KeyCode::KeyG, InputCommand::ToggleGodMode),
];

/// Runs the game event loop for the configured data directory and episode.
pub fn run(data_dir: PathBuf, episode: &'static Episode) -> Result<(), GameError> {
    run_with_launcher(data_dir, episode, false)
}

/// [`run`], optionally opening the episode-select launcher over the title
/// screen first.
pub fn run_with_launcher(
    data_dir: PathBuf,
    episode: &'static Episode,
    launcher: bool,
) -> Result<(), GameError> {
    saves::migrate_legacy_state();
    let event_loop = EventLoop::new()?;
    let mut app = GameApp::new(data_dir, episode);
    if launcher {
        // DOS rows are opt-in (for side-by-side comparison); otherwise every
        // installed episode plays natively.
        if std::env::var_os("JILL_LAUNCH_DOS").is_some_and(|value| !value.is_empty()) {
            app.dosbox = Dosbox::locate();
        }
        app.launcher = Some(EpisodeLauncher::discover(
            &app.data_dir,
            episode,
            app.dosbox.is_some(),
        ));
    }
    event_loop.run_app(&mut app)?;
    app.error.take().map_or(Ok(()), Err)
}

/// Starts this program again on episode `number` in folder `dir` (one folder may hold the whole
/// trilogy), detached, so the launcher can close. The environment (state folder, audio path) is inherited.
fn restart_on(dir: &std::path::Path, number: u8) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    std::process::Command::new(exe)
        .arg("run")
        .arg("--data-dir")
        .arg(dir)
        .arg("--episode")
        .arg(number.to_string())
        .spawn()
        .map(drop)
}

/// Player-facing name of trilogy episode `number`.
pub(crate) fn episode_title(number: u8) -> &'static str {
    match number {
        2 => "Jill Goes Underground",
        3 => "Jill Saves the Prince",
        _ => "Jill of the Jungle",
    }
}

/// Ep1 game tick = one BIOS tick under the WORX timer (PIT divisor 1024, BIOS chained every 60): 61440 / 1193182 s (DOSBox: 19.414 Hz over 71 s).
const TICK_INTERVAL: Duration = Duration::from_nanos(51_492_564);
/// Ep2/Ep3 game tick: their ISR (PIT divisor 196) adds 196 per interrupt to `longclock`, so `myclock` runs at 1193182 / 65536 Hz (DOSBox: ~18.1 Hz).
const TICK_INTERVAL_EP23: Duration = Duration::from_nanos(54_925_401);

/// The game tick length of episode `number`.
pub(crate) fn tick_interval(number: u8) -> Duration {
    if number == 1 { TICK_INTERVAL } else { TICK_INTERVAL_EP23 }
}

/// Display pacing independent of the simulation tick interval.
#[derive(Clone, Copy)]
enum FrameRate {
    /// Upstream tick-stepped presentation.
    Classic,
    /// Smooth presentation targeting sixty frames per second.
    Smooth60,
    /// Smooth presentation targeting one hundred twenty frames per second.
    Smooth120,
}

impl FrameRate {
    /// Returns the next F11 mode.
    fn next(self) -> Self {
        match self {
            Self::Classic => Self::Smooth60,
            Self::Smooth60 => Self::Smooth120,
            Self::Smooth120 => Self::Classic,
        }
    }

    /// Returns the previous mode (settings menu, left arrow).
    fn previous(self) -> Self {
        self.next().next()
    }

    /// Index stored in the preferences file.
    fn index(self) -> u8 {
        match self {
            Self::Classic => 0,
            Self::Smooth60 => 1,
            Self::Smooth120 => 2,
        }
    }

    /// Inverse of [`index`](Self::index); unknown values mean Smooth 120.
    fn from_index(index: u8) -> Self {
        match index {
            0 => Self::Classic,
            1 => Self::Smooth60,
            _ => Self::Smooth120,
        }
    }

    /// Settings-menu value label.
    fn label(self) -> &'static str {
        match self {
            Self::Classic => "CLASSIC",
            Self::Smooth60 => "60 FPS",
            Self::Smooth120 => "120 FPS",
        }
    }

    /// Returns the target time between smooth frames.
    fn interval(self) -> Option<Duration> {
        match self {
            Self::Classic => None,
            Self::Smooth60 => Some(Duration::from_secs_f64(1.0 / 60.0)),
            Self::Smooth120 => Some(Duration::from_secs_f64(1.0 / 120.0)),
        }
    }

    /// Returns the window-title label for this presentation mode.
    fn title(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Smooth60 => "Smooth 60 FPS",
            Self::Smooth120 => "Smooth 120 FPS",
        }
    }
}

/// Event-loop application state that owns the game window and presenter.
pub struct GameApp {
    /// Data directory selected by the CLI.
    data_dir: PathBuf,
    /// Active episode descriptor resolved by the CLI.
    episode: &'static Episode,
    /// Active native window when initialization succeeds.
    window: Option<Arc<Window>>,
    /// Rendering presenter initialized from the native window.
    presenter: Option<Presenter>,
    /// Active palette used to expand indexed frame data during presentation.
    palette: Palette,
    /// Deferred startup/runtime error propagated after event-loop shutdown.
    error: Option<GameError>,
    /// Physical keys currently held down; source of truth for active commands.
    ///
    /// Tracking physical keys (rather than commands directly) keeps multi-key
    /// bindings correct when one of several keys mapped to the same command is
    /// released while another remains held.
    pressed_keys: BTreeSet<KeyCode>,
    /// Discrete presses received between ticks, including taps already released.
    pending_presses: BTreeSet<InputCommand>,
    controller: ControllerInput,
    window_focused: bool,
    /// Printable characters typed since the last tick, captured from keyboard
    /// text events and forwarded to the orchestrator for text entry (save /
    /// high-score names).  Cleared after each tick.
    typed_text: Vec<char>,
    /// Game orchestrator that owns the active screen handler.
    ///
    /// `None` when the required asset files are unavailable at startup, in
    /// which case the event loop continues with no game logic.
    orchestrator: Option<GameOrchestrator>,
    /// Audio backend that plays the original VCL sounds for the orchestrator's
    /// emitted [`jill_core::SoundEvent`]s.  `None` when no orchestrator (and
    /// thus no VCL) is available; a no-op internally when no audio device is
    /// present.
    audio: Option<AudioBackend>,
    /// Latest track name requested by the screen.
    music_request: Option<String>,
    /// Resolved local path for that track, if the installation contains it.
    music_path: Option<PathBuf>,
    /// Timestamp of the last fired game tick, used to enforce [`tick_interval`] regardless of the vsync rate.
    last_tick: Option<Instant>,
    /// Output frame mode selected with F11.
    frame_rate: FrameRate,
    /// Whether gameplay uses the extended 16:9 viewport.
    widescreen: bool,
    /// Whether gameplay is shown at 75% zoom (4/3 more of the level).
    view_zoom: bool,
    /// VGA / EGA / CGA look (F6).
    video_mode: VideoMode,
    /// Tiles and palette for an EGA/CGA `video_mode`, built once per mode; `None` in VGA.
    mode_assets: Option<(VideoMode, ShaFile, Palette)>,
    /// Display filter (F9): 0 off, 1 VGA scanlines, 2 aperture grille, 3 slot mask, 4 shadow mask.
    display_filter: u8,
    /// Whether the presenter uses whole output pixels per source row and column
    /// (the effective value: forced on while scanlines are on).
    integer_scaling: bool,
    /// The user's own integer-scaling choice, restored when scanlines go off.
    integer_preference: bool,
    /// Additional FM treble attenuation for cymbals.
    soft_cymbals: bool,
    /// Borderless fullscreen requested by the user.
    fullscreen: bool,
    /// Brief confirmation after changing a display or audio setting.
    presentation_notice: Option<(&'static str, Instant)>,
    /// Native settings panel opened with F2 or the pad's Menu / Options button.
    /// The simulation is paused while it is open.
    settings: Option<SettingsMenu>,
    /// Episode-select launcher, open at startup when requested.
    launcher: Option<EpisodeLauncher>,
    /// DOSBox used by the launcher for episodes the port cannot play yet.
    dosbox: Option<Dosbox>,
    /// Bindings last written to the preferences file.
    saved_bindings: Bindings,
    /// `JILL_QA_TRACE=1`: print per-tick player position and sound cues.
    qa_trace: bool,
    /// `JILL_QA_BACKGROUND=1`: keep simulating while the window is not
    /// focused, so scripted QA can drive a window that sits behind other
    /// apps (keys are posted straight to the window). Off by default: the
    /// game normally pauses while unfocused.
    qa_background: bool,
    /// Simulation ticks run so far (QA trace only).
    tick_count: u64,
    /// Earliest instant at which another smooth frame should be submitted.
    next_frame: Option<Instant>,
}

impl GameApp {
    /// Combines the current presentation mode with the source data directory label.
    fn window_title(&self) -> String {
        let data_label = self
            .data_dir
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or("data");
        let aspect = if self.widescreen { "16:9" } else { "4:3" };
        let scanlines = match self.display_filter {
            0 => "",
            f => match f { 1 => " | VGA scanlines", _ => " | Dark scanlines" },
        };
        let cymbals = if self.soft_cymbals { "on" } else { "off" };
        let scaling = if self.integer_scaling {
            " | Integer scaling"
        } else {
            ""
        };
        format!(
            "{} | {} | {aspect}{scaling}{scanlines} | FM cymbals filter {cymbals} [{data_label}]",
            episode_title(self.episode.number),
            self.frame_rate.title()
        )
    }

    /// Creates a new game app shell before the event loop enters `resumed`.
    ///
    /// Loads the startup palette from the first non-empty SHA color map found in
    /// the active episode's SHA file ([`Episode::sha`]), or falls back to a
    /// greyscale ramp when no color map is available. Also constructs the
    /// [`GameOrchestrator`] if the required asset files are present; logs a
    /// warning to stderr and continues without game logic if they are not.
    pub fn new(data_dir: PathBuf, episode: &'static Episode) -> Self {
        let startup_assets = load_startup_assets_from_data_dir(&data_dir, episode);
        let orchestrator = match GameOrchestrator::new(
            DataDirectory::new(data_dir.clone()),
            episode,
        ) {
            Ok(mut orch) => {
                println!("game orchestrator initialized");
                // The ported DOS engine is the default; JILL_ENGINE=legacy keeps the old screens.
                orch.set_dos_engine(!std::env::var("JILL_ENGINE").is_ok_and(|v| v.eq_ignore_ascii_case("legacy")));
                Some(orch)
            }
            Err(err) => {
                eprintln!(
                    "orchestrator init failed ({err}); running without game logic"
                );
                None
            }
        };
        // Build the audio backend from the loaded VCL sounds. Opens the default
        // output device (a silent no-op if none is available).
        let audio = orchestrator
            .as_ref()
            .map(|orch| AudioBackend::with_format(&orch.cache().vcl, jill_audio::VocFormat::for_episode(episode.number)));
        let prefs = Preferences::load();
        if let Some(audio) = &audio {
            audio.set_soft_cymbals(prefs.soft_cymbals);
        }
        let mut controller = ControllerInput::default();
        controller.set_bindings(prefs.bindings);
        Self {
            data_dir,
            episode,
            window: None,
            presenter: None,
            palette: startup_assets.palette,
            error: None,
            pressed_keys: BTreeSet::new(),
            pending_presses: BTreeSet::new(),
            controller,
            window_focused: false,
            typed_text: Vec::new(),
            orchestrator,
            audio,
            music_request: None,
            music_path: None,
            last_tick: None,
            frame_rate: FrameRate::from_index(prefs.frame_rate),
            widescreen: prefs.widescreen,
            view_zoom: prefs.view_zoom,
            video_mode: VideoMode::from_index(prefs.video_mode),
            mode_assets: None,
            display_filter: prefs.display_filter,
            integer_scaling: prefs.integer_scaling || prefs.display_filter >= 1,
            integer_preference: prefs.integer_scaling,
            soft_cymbals: prefs.soft_cymbals,
            fullscreen: prefs.fullscreen,
            presentation_notice: None,
            settings: None,
            launcher: None,
            dosbox: None,
            saved_bindings: prefs.bindings,
            qa_trace: std::env::var_os("JILL_QA_TRACE").is_some_and(|value| value == "1"),
            qa_background: std::env::var_os("JILL_QA_BACKGROUND")
                .is_some_and(|value| value == "1"),
            tick_count: 0,
            next_frame: None,
        }
    }

    /// Writes the current preferences.
    fn persist(&mut self) {
        self.saved_bindings = self.controller.bindings();
        Preferences {
            frame_rate: self.frame_rate.index(),
            widescreen: self.widescreen,
            view_zoom: self.view_zoom,
            video_mode: self.video_mode.index(),
            display_filter: self.display_filter,
            integer_scaling: self.integer_preference,
            soft_cymbals: self.soft_cymbals,
            fullscreen: self.fullscreen,
            bindings: self.saved_bindings,
        }
        .save();
    }

    /// Shows a short confirmation banner.
    fn notice(&mut self, label: &'static str) {
        self.presentation_notice = Some((label, Instant::now() + Duration::from_secs(2)));
    }

    /// Pushes display state to the presenter and window title.
    fn apply_display(&mut self) {
        self.integer_scaling = self.integer_preference || self.display_filter >= 1;
        if let Some(orch) = self.orchestrator.as_mut() {
            orch.set_cga_display(self.video_mode == VideoMode::Cga);
            orch.set_view(self.view_zoom, self.widescreen);
            if self.video_mode == VideoMode::Vga {
                self.mode_assets = None;
            } else if self.mode_assets.as_ref().is_none_or(|(mode, ..)| *mode != self.video_mode) {
                let (sha, palette) = jill_render::mode_assets(&orch.cache().sha, &self.palette, self.video_mode);
                self.mode_assets = Some((self.video_mode, sha, palette));
            }
        }
        if let Some(presenter) = &mut self.presenter {
            presenter.set_display_filter(self.display_filter);
            presenter.set_integer_scaling(self.integer_scaling);
        }
        if let Some(window) = &self.window {
            window.set_title(&self.window_title());
            let fullscreen = self
                .fullscreen
                .then(|| winit::window::Fullscreen::Borderless(window.current_monitor()));
            if window.fullscreen().is_some() != self.fullscreen {
                window.set_fullscreen(fullscreen);
            }
            // DOS has no pointer: hide it over the fullscreen picture, show it again in a window.
            window.set_cursor_visible(!self.fullscreen);
        }
        self.next_frame = None;
    }

    /// Changes one setting (F-keys and the settings panel share this path).
    ///
    /// Scanlines and integer scaling are linked: turning scanlines on forces
    /// integer scaling so every VGA row gets the same number of output rows;
    /// turning them off restores the user's own integer choice. Integer
    /// scaling cannot be turned off while scanlines are on.
    fn change_setting(&mut self, setting: Setting, direction: i32) {
        match setting {
            Setting::Scanlines => {
                self.display_filter = (self.display_filter + if direction < 0 { 2 } else { 1 }) % 3;
                self.notice(match (self.display_filter, self.integer_preference) {
                    (0, false) => "FILTER OFF - SHARP FIT RESTORED",
                    (0, true) => "DISPLAY FILTER OFF",
                    (1, false) => "VGA SCANLINES - INTEGER SCALING LINKED",
                    (1, true) => "VGA SCANLINES",
                    (_, false) => "DARK SCANLINES - INTEGER SCALING LINKED",
                    _ => "DARK SCANLINES",
                });
            }
            Setting::IntegerScaling => {
                if self.display_filter >= 1 {
                    self.notice("INTEGER SCALING STAYS ON WITH SCANLINES");
                } else {
                    self.integer_preference = !self.integer_preference;
                    self.notice(if self.integer_preference {
                        "INTEGER SCALING"
                    } else {
                        "SHARP FIT"
                    });
                }
            }
            Setting::Aspect => {
                self.widescreen = !self.widescreen;
                self.notice(if self.widescreen {
                    "WIDESCREEN 16:9"
                } else {
                    "ORIGINAL 4:3"
                });
            }
            Setting::Zoom => {
                self.view_zoom = !self.view_zoom;
                self.notice(if self.view_zoom { "VIEW ZOOM 75%" } else { "VIEW ZOOM 100% - ORIGINAL" });
            }
            Setting::Video => {
                self.video_mode = if direction < 0 {
                    self.video_mode.next().next()
                } else {
                    self.video_mode.next()
                };
                self.notice(match self.video_mode {
                    VideoMode::Vga => "VGA 256 COLORS",
                    VideoMode::Ega => "EGA 16 COLORS",
                    VideoMode::Cga => "CGA 4 COLORS",
                });
            }
            Setting::FrameRate => {
                self.frame_rate = if direction < 0 {
                    self.frame_rate.previous()
                } else {
                    self.frame_rate.next()
                };
                self.notice(match self.frame_rate {
                    FrameRate::Classic => "CLASSIC FRAME RATE",
                    FrameRate::Smooth60 => "SMOOTH 60 FPS",
                    FrameRate::Smooth120 => "SMOOTH 120 FPS",
                });
            }
            Setting::Cymbals => {
                self.soft_cymbals = !self.soft_cymbals;
                if let Some(audio) = &self.audio {
                    audio.set_soft_cymbals(self.soft_cymbals);
                }
                self.notice(if self.soft_cymbals {
                    "FM CYMBAL FILTER ON"
                } else {
                    "FM CYMBAL FILTER OFF"
                });
            }
            Setting::Fullscreen => {
                self.fullscreen = !self.fullscreen;
                self.notice(if self.fullscreen {
                    "FULLSCREEN"
                } else {
                    "WINDOWED"
                });
            }
            Setting::Invincibility => {
                if let Some(orch) = self.orchestrator.as_mut() {
                    let enabled = !orch.invincibility_enabled();
                    orch.set_invincibility(enabled);
                    self.notice(if enabled {
                        "INVINCIBILITY ON"
                    } else {
                        "INVINCIBILITY OFF - NORMAL DIFFICULTY"
                    });
                }
                self.next_frame = None;
                return;
            }
            Setting::Bindings | Setting::Controls | Setting::Resume => return,
        }
        self.apply_display();
        self.persist();
    }

    /// Settings-panel value text.
    fn setting_value(&self, setting: Setting) -> &'static str {
        let on_off = |on: bool| if on { "ON" } else { "OFF" };
        match setting {
            Setting::Scanlines => match self.display_filter { 0 => "OFF", 1 => "VGA SCANLINES", _ => "DARK SCANLINES" },
            Setting::IntegerScaling if self.display_filter >= 1 => "ON (SCANLINES)",
            Setting::IntegerScaling => on_off(self.integer_preference),
            Setting::Aspect if self.widescreen => "16:9 WIDE",
            Setting::Aspect => "4:3",
            Setting::Zoom if self.view_zoom => "75%",
            Setting::Zoom => "100%",
            Setting::Video => self.video_mode.label(),
            Setting::FrameRate => self.frame_rate.label(),
            Setting::Cymbals => on_off(self.soft_cymbals),
            Setting::Fullscreen => on_off(self.fullscreen),
            Setting::Invincibility => on_off(
                self.orchestrator
                    .as_ref()
                    .is_some_and(GameOrchestrator::invincibility_enabled),
            ),
            Setting::Bindings | Setting::Controls | Setting::Resume => "",
        }
    }

    /// Opens or closes the settings panel. Both directions drop held and
    /// pending input so nothing leaks between the panel and the game.
    fn toggle_settings(&mut self) {
        self.settings = match self.settings.take() {
            Some(_) => {
                if self.controller.binding_in_progress() {
                    self.controller.cancel_binding();
                }
                None
            }
            None => Some(SettingsMenu::default()),
        };
        if let Some(audio) = self.audio.as_mut() {
            audio.set_ducked(self.settings.is_some());
        }
        self.pressed_keys.clear();
        self.pending_presses.clear();
        self.controller.suspend();
        self.typed_text.clear();
        self.next_frame = None;
    }

    /// Applies a launcher choice. Returns `true` when the app should exit.
    fn handle_launcher_action(&mut self, action: LauncherAction) -> bool {
        self.pressed_keys.clear();
        self.pending_presses.clear();
        self.controller.suspend();
        self.next_frame = None;
        match action {
            LauncherAction::PlayNative => {
                self.launcher = None;
                false
            }
            LauncherAction::SwitchEpisode { dir, number } => match restart_on(&dir, number) {
                Ok(()) => true,
                Err(error) => {
                    eprintln!("could not start {} ({error})", dir.display());
                    self.notice("EPISODE COULD NOT START");
                    false
                }
            },
            LauncherAction::RunDos { dir, exe } => {
                let Some(dosbox) = &self.dosbox else { return false };
                match dosbox.spawn(&dir, &exe) {
                    Ok(()) => true,
                    Err(error) => {
                        eprintln!("could not start DOSBox ({error})");
                        self.notice("DOSBOX COULD NOT START");
                        false
                    }
                }
            }
            LauncherAction::Settings => {
                self.toggle_settings();
                false
            }
            LauncherAction::Quit => true,
        }
    }

    /// Applies a settings-panel action.
    fn handle_menu_action(&mut self, action: MenuAction) {
        match action {
            MenuAction::Change(setting, direction) => self.change_setting(setting, direction),
            MenuAction::Bind(action) => self.controller.begin_binding(action),
            MenuAction::ResetBindings => {
                self.controller.reset_bindings();
                self.notice("CONTROLLER DEFAULTS RESTORED");
                self.persist();
            }
            MenuAction::CancelBinding => self.controller.cancel_binding(),
            MenuAction::Close => self.toggle_settings(),
        }
        self.next_frame = None;
    }

    /// Translates one physical key code into its mapped logical command.
    ///
    /// Returns `None` when no default binding exists for the key.
    fn map_key_to_input_command(key_code: KeyCode) -> Option<InputCommand> {
        INPUT_COMMAND_KEY_MAP
            .iter()
            .find_map(|(mapped_key, command)| (*mapped_key == key_code).then_some(*command))
    }

    /// Returns `true` for keys that are tracked in the pressed-keys set despite
    /// having no standalone command binding, because they form a modifier chord.
    ///
    /// `P` and `E`, the second keys of the `Ctrl+P` intro-play and `Ctrl+E`
    /// level-editor title-screen cheats ([`active_commands`](Self::active_commands)
    /// emits [`InputCommand::PlayIntro`] / [`InputCommand::EnterEditor`] only when
    /// `Ctrl` is also held).
    const fn is_chord_key(key_code: KeyCode) -> bool {
        matches!(key_code, KeyCode::KeyP | KeyCode::KeyE)
    }

    /// Applies one key press or release to the pressed-keys set.
    ///
    /// Unmapped keys are silently ignored and leave the set unchanged, except for
    /// chord-component keys ([`is_chord_key`](Self::is_chord_key)), which are
    /// tracked so modifier chords can be detected.
    fn update_pressed_keys(
        pressed_keys: &mut BTreeSet<KeyCode>,
        key_code: KeyCode,
        state: ElementState,
    ) {
        if Self::map_key_to_input_command(key_code).is_none() && !Self::is_chord_key(key_code) {
            return;
        }
        match state {
            ElementState::Pressed => {
                pressed_keys.insert(key_code);
            }
            ElementState::Released => {
                pressed_keys.remove(&key_code);
            }
        }
    }

    /// Derives the set of logical commands currently active from held keys.
    ///
    /// Multiple held keys mapped to the same command collapse to a single entry,
    /// and a command remains active as long as at least one bound key is held.
    /// Modifier chords are resolved here: `Ctrl+P` adds
    /// [`InputCommand::PlayIntro`] (the start-menu intro-play cheat).
    fn active_commands(pressed_keys: &BTreeSet<KeyCode>) -> BTreeSet<InputCommand> {
        let mut commands: BTreeSet<InputCommand> = pressed_keys
            .iter()
            .filter_map(|key| Self::map_key_to_input_command(*key))
            .collect();

        let ctrl_held = pressed_keys.contains(&KeyCode::ControlLeft)
            || pressed_keys.contains(&KeyCode::ControlRight);
        if ctrl_held && pressed_keys.contains(&KeyCode::KeyP) {
            commands.insert(InputCommand::PlayIntro);
        }
        if ctrl_held && pressed_keys.contains(&KeyCode::KeyE) {
            commands.insert(InputCommand::EnterEditor);
        }

        commands
    }

    /// Commands whose presses must survive a release before the next game tick.
    fn latched_command(key: KeyCode, menu_navigation: bool) -> Option<InputCommand> {
        Self::map_key_to_input_command(key).filter(|command| {
            matches!(
                command,
                InputCommand::Jump
                    | InputCommand::Up
                    | InputCommand::Duck
                    | InputCommand::Confirm
                    | InputCommand::Quit
                    | InputCommand::Pause
                    | InputCommand::Save
                    | InputCommand::Restore
                    | InputCommand::Help
                    | InputCommand::ToggleNoise
                    | InputCommand::ToggleTurtle
            ) || (menu_navigation
                && matches!(
                    command,
                    InputCommand::MoveLeft
                        | InputCommand::MoveRight
                        | InputCommand::PrevInventory
                        | InputCommand::NextInventory
                ))
        })
    }

    /// Samples held keys and consumes discrete presses exactly once.
    fn sample_commands(
        held: &BTreeSet<KeyCode>,
        pending: &mut BTreeSet<InputCommand>,
    ) -> BTreeSet<InputCommand> {
        let mut commands = Self::active_commands(held);
        commands.append(pending);
        commands
    }

    /// Dispatches debug-only level-transition hotkeys (debug builds only).
    ///
    /// Wired so a developer can exercise the level-transition pipeline
    /// without gameplay (epic 6) having attached real checkpoint objects to
    /// the world map yet. Single-fire on key down: edge-triggered by the
    /// caller via `event.state == Pressed && !event.repeat`.
    ///
    /// | Key | Action |
    /// |-----|--------|
    /// | `L` | Force-transition into level 1 of the active episode |
    /// | `K` | Send `CheckpointChangeLevelPrevious` (return to map) |
    /// | `J` | Send `DieRestartLevel` |
    ///
    /// Level files are named `<level_number>.<jn_ext>` on disk where
    /// `jn_ext` is the active episode's JN extension (for example
    /// `1.JN1`, `2.JN1`, ..., `50.JN1` in episode 1). `L` calls
    /// [`GameOrchestrator::force_transition`] directly: the dispatcher route
    /// requires a subscriber, and [`crate::screens::map_screen::MapScreen`]
    /// does not subscribe to `CheckpointChangeLevel`, so a queued message
    /// would never fire a transition. `K` and `J` use the dispatcher because
    /// they target [`crate::screens::level_screen::LevelScreen`], which
    /// subscribes for both. (`R` is a gameplay key - control-panel RESTORE -
    /// so the debug restart moved to `J`.)
    #[cfg(debug_assertions)]
    fn handle_debug_hotkey(&mut self, key_code: KeyCode) {
        let Some(orch) = self.orchestrator.as_mut() else {
            return;
        };
        match key_code {
            KeyCode::KeyL => {
                let level_file = self.episode.level_jn(1);
                orch.force_transition(jill_core::ScreenTransition::Level {
                    file: level_file.clone(),
                    number: 1,
                });
                eprintln!("debug: force-transition -> LevelScreen {level_file}");
            }
            KeyCode::KeyK => {
                orch.dispatcher_mut().send(
                    jill_core::MessageType::CheckpointChangeLevelPrevious,
                    jill_core::MessagePayload::None,
                );
                eprintln!("debug: dispatched CheckpointChangeLevelPrevious");
            }
            KeyCode::KeyJ => {
                orch.dispatcher_mut().send(
                    jill_core::MessageType::DieRestartLevel,
                    jill_core::MessagePayload::None,
                );
                eprintln!("debug: dispatched DieRestartLevel");
            }
            _ => {}
        }
    }
}

/// Moves overlay commands horizontally (to centre them on a wider frame).
fn shift_commands(commands: &mut [RenderCommand], dx: i32) {
    for command in commands {
        match command {
            RenderCommand::FillRect { x, .. } | RenderCommand::DrawText { x, .. } => *x += dx,
            _ => {}
        }
    }
}

/// A centred banner for setting confirmations at row `y` of a `frame_width`-wide frame.
fn notice_commands(label: &str, frame_width: i32, y: i32) -> [RenderCommand; 2] {
    let width = label.len() as i32 * 6 + 8;
    let x = (frame_width - width) / 2;
    [
        RenderCommand::FillRect {
            x,
            y,
            width: width as u32,
            height: 12,
            color: 0,
        },
        RenderCommand::DrawText {
            text: label.into(),
            x: x + 4,
            y: y + 3,
            color_index: 7,
            font: FontSize::Small,
        },
    ]
}

/// Startup rendering assets loaded from the active episode's SHA file.
struct StartupAssets {
    /// Palette used to present indexed frames.
    palette: Palette,
}

/// Loads startup rendering assets from the active episode's SHA file
/// ([`Episode::sha`]).
///
/// The VGA palette is always the hardcoded `Palette::jill_vga()` - it does not come from
/// the SHA file. SHA is opened here only for diagnostic logging (font tileset index).
fn load_startup_assets_from_data_dir(
    data_dir: &std::path::Path,
    episode: &Episode,
) -> StartupAssets {
    let directory = DataDirectory::new(data_dir.to_path_buf());
    let sha_name = episode.sha;
    match directory.open_reader(sha_name) {
        Ok(mut reader) => match ShaFile::parse(&mut reader) {
            Ok(sha) => {
                if let Some(font_tileset) = sha.tilesets().iter().find(|ts| ts.is_font()) {
                    println!(
                        "first SHA font tileset index: {}",
                        font_tileset.entry_index()
                    );
                } else {
                    eprintln!("no SHA tileset with is_font=true was found");
                }
            }
            Err(error) => {
                eprintln!("failed to parse {sha_name} ({error})");
            }
        },
        Err(error) => {
            eprintln!("{sha_name} unavailable ({error})");
        }
    }
    StartupAssets {
        palette: Palette::jill_vga(),
    }
}

impl ApplicationHandler for GameApp {
    /// Initializes the native window and renderer when the app resumes.
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let attributes = WindowAttributes::default()
            .with_title(self.window_title())
            .with_inner_size(winit::dpi::LogicalSize::new(960.0, 540.0));
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => {
                self.error = Some(GameError::WindowCreation(error));
                event_loop.exit();
                return;
            }
        };
        let mut presenter = match pollster::block_on(Presenter::new(window.clone())) {
            Ok(presenter) => presenter,
            Err(error) => {
                self.error = Some(GameError::Presenter(error));
                event_loop.exit();
                return;
            }
        };
        let size = window.inner_size();
        presenter.resize(size.width, size.height);
        self.window_focused = window.has_focus();
        self.window = Some(window);
        self.presenter = Some(presenter);
        self.apply_display();
    }

    /// Handles window events required for the initial render/input integration.
    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self
            .window
            .as_ref()
            .map(|window| window.id())
            .is_some_and(|active_id| active_id != window_id)
        {
            return;
        }

        match event {
            WindowEvent::Resized(size) => {
                if let Some(presenter) = self.presenter.as_mut() {
                    presenter.resize(size.width, size.height);
                }
                self.next_frame = None;
            }
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(key_code) = event.physical_key else {
                    return;
                };
                let press = event.state == ElementState::Pressed && !event.repeat;
                let alt_held = self.pressed_keys.contains(&KeyCode::AltLeft)
                    || self.pressed_keys.contains(&KeyCode::AltRight);
                // Presentation hotkeys work everywhere, including the panel.
                let hotkey = match key_code {
                    KeyCode::F6 => Some(Setting::Video),
                    KeyCode::F7 => Some(Setting::IntegerScaling),
                    KeyCode::F8 => Some(Setting::Cymbals),
                    KeyCode::F9 => Some(Setting::Scanlines),
                    KeyCode::F10 => Some(Setting::Aspect),
                    KeyCode::F11 => Some(Setting::FrameRate),
                    KeyCode::F12 => Some(Setting::Fullscreen),
                    KeyCode::Enter | KeyCode::NumpadEnter if alt_held => {
                        // Alt+Enter: forget the held Alt so it does not throw.
                        self.pressed_keys.remove(&KeyCode::AltLeft);
                        self.pressed_keys.remove(&KeyCode::AltRight);
                        Some(Setting::Fullscreen)
                    }
                    _ => None,
                };
                if let Some(setting) = hotkey {
                    if press {
                        self.change_setting(setting, 1);
                    }
                    return;
                }
                if key_code == KeyCode::F2 {
                    if press {
                        self.toggle_settings();
                    }
                    return;
                }
                if let Some(menu) = self.settings.as_mut() {
                    // The panel owns the keyboard; nothing reaches the game.
                    if press
                        && let Some(command) = Self::map_key_to_input_command(key_code)
                        && let Some(action) =
                            menu.input(command, self.controller.binding_in_progress())
                    {
                        self.handle_menu_action(action);
                    }
                    self.next_frame = None;
                    return;
                }
                if let Some(launcher) = self.launcher.as_mut() {
                    // The loader owns the keyboard until an episode starts.
                    if press
                        && let Some(command) = Self::map_key_to_input_command(key_code)
                        && let Some(action) = launcher.input(command)
                        && self.handle_launcher_action(action)
                    {
                        event_loop.exit();
                    }
                    self.next_frame = None;
                    return;
                }
                // Accumulate printable typed characters for text entry; winit
                // surfaces them in `event.text` (e.g. "a", "A", " ").  Repeats
                // are included so holding a key keeps typing.
                if event.state == ElementState::Pressed
                    && let Some(text) = event.text.as_ref()
                {
                    self.typed_text
                        .extend(text.chars().filter(|ch| !ch.is_control()));
                }
                if press {
                    let menu_navigation = self
                        .orchestrator
                        .as_ref()
                        .is_some_and(GameOrchestrator::accepts_buffered_navigation);
                    if let Some(command) = Self::latched_command(key_code, menu_navigation) {
                        self.pending_presses.insert(command);
                    }
                }
                Self::update_pressed_keys(&mut self.pressed_keys, key_code, event.state);
                #[cfg(debug_assertions)]
                if press {
                    self.handle_debug_hotkey(key_code);
                }
            }
            WindowEvent::Focused(focused) => {
                self.window_focused = focused;
                if !focused {
                    // Release events may be lost when switching windows.
                    self.pressed_keys.clear();
                    self.pending_presses.clear();
                    self.controller.suspend();
                }
            }
            _ => {}
        }
    }

    /// Advances the fixed simulation clock and presents frames on an independent clock.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if self.window_focused || self.qa_background {
            let menu_navigation = self.settings.is_some()
                || self.launcher.is_some()
                || self
                    .orchestrator
                    .as_ref()
                    .is_some_and(GameOrchestrator::accepts_buffered_navigation);
            self.controller.poll(now, menu_navigation);
            if self.settings.is_none()
                && let Some(launcher) = self.launcher.as_mut()
            {
                let _ = self.controller.take_settings_press();
                let mut pad = ActiveInput::new();
                self.controller.merge_into(&mut pad);
                if let Some(action) = launcher.controller_input(pad)
                    && self.handle_launcher_action(action)
                {
                    event_loop.exit();
                    return;
                }
            } else if self.controller.take_settings_press() {
                self.toggle_settings();
            } else if let Some(menu) = self.settings.as_mut() {
                let mut pad = ActiveInput::new();
                self.controller.merge_into(&mut pad);
                if let Some(action) =
                    menu.controller_input(pad, self.controller.binding_in_progress())
                {
                    self.handle_menu_action(action);
                }
            }
            if self.controller.bindings() != self.saved_bindings {
                self.notice("CONTROLLER BINDING SAVED");
                self.persist();
                self.next_frame = None;
            }
        }
        let tick_len = tick_interval(self.episode.number);
        let mut tick = self.last_tick.map_or(now, |last| last + tick_len);
        // Keep normal scheduling jitter from shifting the tick cadence, but avoid
        // fast-forwarding the game after a long suspension or debugger pause.
        if now.saturating_duration_since(tick) >= tick_len * 3 {
            tick = now;
        }
        let should_tick = tick <= now;
        while tick <= now {
            if self.settings.is_none()
                && let Some(orch) = self.orchestrator.as_mut()
            {
                let mut active =
                    Self::sample_commands(&self.pressed_keys, &mut self.pending_presses);
                self.controller.merge_into(&mut active);
                if self.launcher.is_some() {
                    // The title keeps animating under the launcher, without input.
                    active.clear();
                }
                orch.set_text_input(&self.typed_text);
                self.typed_text.clear();
                orch.tick(&active);
                // Apply the NOISE toggle, then play this tick's sound cues.
                if let Some(audio) = self.audio.as_mut() {
                    audio.set_muted(!orch.noise_enabled());
                    let requested = orch.music_track();
                    if self.music_request.as_deref() != requested {
                        self.music_request = requested.map(str::to_owned);
                        self.music_path = requested.and_then(|name| {
                            DataDirectory::new(self.data_dir.clone())
                                .resolve_path_case_insensitive(name)
                                .ok()
                        });
                    }
                    audio.update_music(self.music_path.as_deref());
                    for event in orch.take_sound_events() {
                        if self.qa_trace {
                            println!("qa-sound tick={} {event:?}", self.tick_count);
                        }
                        audio.play(event);
                    }
                }
                if self.qa_trace
                    && let Some((board, x, y)) = orch.qa_player_position()
                {
                    println!("qa-pos tick={} {board} x={x} y={y}", self.tick_count);
                }
                self.tick_count += 1;
                if orch.is_quitting() {
                    event_loop.exit();
                    return;
                }
            }
            self.last_tick = Some(tick);
            tick += tick_len;
        }

        let frame_interval = self.frame_rate.interval();
        let due = match frame_interval {
            Some(_) => self.next_frame.is_none_or(|at| now >= at),
            None => should_tick || self.next_frame.is_none(),
        };
        let jump = self.controller.controls(InputCommand::Jump)
            || self.pending_presses.contains(&InputCommand::Jump)
            || [KeyCode::Space, KeyCode::ShiftLeft, KeyCode::ShiftRight]
                .iter()
                .any(|key| self.pressed_keys.contains(key));
        let paused = self.settings.is_some();
        let run_direction = if jump || paused || frame_interval.is_none() {
            0
        } else {
            let right = self.pressed_keys.contains(&KeyCode::ArrowRight)
                || self.controller.controls(InputCommand::MoveRight);
            let left = self.pressed_keys.contains(&KeyCode::ArrowLeft)
                || self.controller.controls(InputCommand::MoveLeft);
            i32::from(right) - i32::from(left)
        };
        // Overlays are built before the presenter is borrowed, at 4:3
        // coordinates, and shifted onto a wide frame below.
        let mut overlay = Vec::new();
        if let Some((label, until)) = self.presentation_notice
            && now < until
        {
            // Below the settings panel while it is open, otherwise at the top.
            let y = if self.settings.is_some() { 186 } else { 18 };
            overlay.extend(notice_commands(label, 320, y));
        }
        // The loader is a full 4:3 screen drawn instead of the game frame.
        let loader_frame = self.launcher.as_ref().map(EpisodeLauncher::draw);
        if let Some(menu) = &self.settings {
            overlay.extend(menu.draw(42, &self.controller, |setting| {
                self.setting_value(setting)
            }));
        }
        if self.view_zoom
            && let (Some(orch), Some(presenter)) = (self.orchestrator.as_mut(), self.presenter.as_ref())
        {
            // Whole-pixel zoom scales for this window; the game sizes its view from them on the next tick.
            orch.set_view_scale(presenter.zoom_scale(self.widescreen));
        }
        if due && let Some(presenter) = self.presenter.as_mut() {
            // While paused the world is frozen at the last tick; a cycling
            // phase would make interpolated sprites judder.
            let phase = if paused {
                1.0
            } else {
                self.last_tick.map_or(1.0, |tick| {
                    now.duration_since(tick).as_secs_f64() / tick_len.as_secs_f64()
                })
            };
            let result = match &self.orchestrator {
                Some(orch) if loader_frame.is_some() => {
                    let (sha, palette) = self.mode_assets.as_ref().map_or((&orch.cache().sha, &self.palette), |(_, s, p)| (s, p));
                    presenter.set_widescreen(false);
                    let mut frame = loader_frame.unwrap_or_default();
                    frame.append(&mut overlay);
                    presenter.execute_and_present(&frame, sha, palette)
                }
                Some(orch) if self.view_zoom && overlay.is_empty() && let Some(zoom) = orch.zoom_frame(if frame_interval.is_some() { phase } else { 1.0 }, self.widescreen) => {
                    // 75% zoom, drawn at output scale: HUD and world pixels both whole (host overlays use the normal path).
                    let (sha, palette) = self.mode_assets.as_ref().map_or((&orch.cache().sha, &self.palette), |(_, s, p)| (s, p));
                    presenter.execute_zoom_and_present(&zoom, sha, palette)
                }
                Some(orch) => {
                    let (sha, palette) = self.mode_assets.as_ref().map_or((&orch.cache().sha, &self.palette), |(_, s, p)| (s, p));
                    let wide = self
                        .widescreen
                        .then(|| {
                            orch.widescreen_frame(
                                if frame_interval.is_some() { phase } else { 1.0 },
                                run_direction,
                            )
                        })
                        .flatten();
                    let is_wide = wide.is_some();
                    presenter.set_widescreen(is_wide);
                    let mut frame = wide.or_else(|| {
                        frame_interval.and_then(|_| orch.intermediate_frame(phase, run_direction))
                    });
                    if !overlay.is_empty() {
                        if is_wide {
                            shift_commands(
                                &mut overlay,
                                (jill_render::WIDE_FRAMEBUFFER_WIDTH as i32 - 320) / 2,
                            );
                        }
                        frame
                            .get_or_insert_with(|| orch.last_commands().to_vec())
                            .append(&mut overlay);
                    }
                    let commands = frame.as_deref().unwrap_or_else(|| orch.last_commands());
                    presenter.execute_and_present(commands, sha, palette)
                }
                None => {
                    presenter.clear(0);
                    presenter.present(self.mode_assets.as_ref().map_or(&self.palette, |(_, _, p)| p))
                }
            };
            match result {
                Ok(()) => {}
                Err(PresenterError::SurfaceError(SurfaceError::Lost))
                | Err(PresenterError::SurfaceError(SurfaceError::Outdated)) => {
                    presenter.reconfigure();
                }
                Err(PresenterError::SurfaceError(SurfaceError::Timeout))
                | Err(PresenterError::SurfaceError(SurfaceError::Occluded)) => {}
                Err(error) => {
                    self.error = Some(GameError::Presenter(error));
                    event_loop.exit();
                    return;
                }
            }
        }
        let next_frame = if let Some(interval) = frame_interval {
            if due {
                let scheduled = self.next_frame.unwrap_or(now);
                self.next_frame = Some(if now.duration_since(scheduled) >= interval {
                    now + interval
                } else {
                    scheduled + interval
                });
            }
            self.next_frame.unwrap_or(tick)
        } else {
            self.next_frame = Some(tick);
            tick
        };
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            self.controller.wake_by(tick.min(next_frame)),
        ));
    }
}

/// Errors returned while running the game event loop.
#[derive(Debug, Error)]
pub enum GameError {
    /// Winit event-loop setup failed.
    #[error("failed to create or run window event loop: {0}")]
    EventLoop(#[from] winit::error::EventLoopError),
    /// Native window creation failed during `resumed`.
    #[error("failed to create native game window: {0}")]
    WindowCreation(#[source] winit::error::OsError),
    /// Renderer setup or frame presentation failed.
    #[error(transparent)]
    Presenter(#[from] PresenterError),
}

#[cfg(test)]
mod tests {
    use super::GameApp;
    use jill_core::InputCommand;
    use std::collections::BTreeSet;
    use winit::event::ElementState;
    use winit::keyboard::KeyCode;

    /// Unit under test: `GameApp::map_key_to_input_command`.
    ///
    /// Preconditions: representative keys from the default control mapping are provided,
    /// including keys that intentionally share the same command (jump and throw item).
    ///
    /// Invariants asserted: each mapped key resolves to the expected `InputCommand`, and
    /// shared bindings map to the same command consistently.
    #[test]
    fn map_key_to_input_command_resolves_default_bindings() {
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::ArrowLeft),
            Some(InputCommand::MoveLeft)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::ArrowRight),
            Some(InputCommand::MoveRight)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::ArrowUp),
            Some(InputCommand::Up)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::Space),
            Some(InputCommand::Jump)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::ShiftLeft),
            Some(InputCommand::Jump)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::AltLeft),
            Some(InputCommand::ThrowItem)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::ArrowDown),
            Some(InputCommand::Duck)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::ControlLeft),
            Some(InputCommand::ThrowItem)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::Tab),
            Some(InputCommand::NextInventory)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::Backspace),
            Some(InputCommand::PrevInventory)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::Escape),
            Some(InputCommand::Pause)
        );
        assert_eq!(
            GameApp::map_key_to_input_command(KeyCode::KeyQ),
            Some(InputCommand::Quit)
        );
    }

    /// Unit under test: `GameApp::map_key_to_input_command`.
    ///
    /// Preconditions: an unmapped key code is provided.
    ///
    /// Invariants asserted: unmapped keys are ignored and return `None`.
    #[test]
    fn map_key_to_input_command_ignores_unmapped_keys() {
        assert_eq!(GameApp::map_key_to_input_command(KeyCode::KeyZ), None);
    }

    /// Unit under test: `GameApp::update_pressed_keys` and `GameApp::active_commands`.
    ///
    /// Preconditions: an empty pressed-keys set receives mapped and unmapped key events,
    /// with both pressed and released states.
    ///
    /// Invariants asserted: mapped presses are tracked, mapped releases are removed,
    /// the derived active-command set reflects held keys, and unmapped keys leave both
    /// the pressed-key set and the derived command set unchanged.
    #[test]
    fn update_pressed_keys_tracks_press_release_and_ignores_unmapped_keys() {
        let mut pressed = BTreeSet::new();
        GameApp::update_pressed_keys(&mut pressed, KeyCode::ArrowLeft, ElementState::Pressed);
        GameApp::update_pressed_keys(&mut pressed, KeyCode::Space, ElementState::Pressed);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::MoveLeft, InputCommand::Jump])
        );

        GameApp::update_pressed_keys(&mut pressed, KeyCode::ArrowLeft, ElementState::Released);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::Jump])
        );

        GameApp::update_pressed_keys(&mut pressed, KeyCode::KeyZ, ElementState::Pressed);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::Jump])
        );
    }

    /// Unit under test: `GameApp::active_commands` resolves the `Ctrl+P` chord.
    ///
    /// Preconditions: the chord-component key `P` (tracked despite no standalone
    /// binding) is held with and without a `Ctrl` key.
    ///
    /// Invariants asserted: `P` alone produces no command; with `Ctrl` held the
    /// set gains [`InputCommand::PlayIntro`] (alongside the `ThrowItem` that
    /// `Ctrl` itself maps to), and `P` is tracked / released in the set.
    #[test]
    fn active_commands_resolves_ctrl_p_intro_chord() {
        let mut pressed = BTreeSet::new();

        // P alone: tracked, but no standalone command and no chord.
        GameApp::update_pressed_keys(&mut pressed, KeyCode::KeyP, ElementState::Pressed);
        assert!(pressed.contains(&KeyCode::KeyP));
        assert_eq!(GameApp::active_commands(&pressed), BTreeSet::new());

        // Ctrl+P: PlayIntro appears alongside Ctrl's ThrowItem.
        GameApp::update_pressed_keys(&mut pressed, KeyCode::ControlLeft, ElementState::Pressed);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::ThrowItem, InputCommand::PlayIntro])
        );

        // Releasing P drops the chord (Ctrl's ThrowItem remains).
        GameApp::update_pressed_keys(&mut pressed, KeyCode::KeyP, ElementState::Released);
        assert!(!pressed.contains(&KeyCode::KeyP));
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::ThrowItem])
        );
    }

    /// Unit under test: `GameApp::active_commands` resolves the `Ctrl+E` chord.
    ///
    /// Preconditions: the chord-component key `E` is held with and without
    /// `Ctrl`.
    ///
    /// Invariants asserted: `E` alone produces no command; with `Ctrl` held the
    /// set gains [`InputCommand::EnterEditor`] alongside Ctrl's `ThrowItem`.
    #[test]
    fn active_commands_resolves_ctrl_e_editor_chord() {
        let mut pressed = BTreeSet::new();

        GameApp::update_pressed_keys(&mut pressed, KeyCode::KeyE, ElementState::Pressed);
        assert!(pressed.contains(&KeyCode::KeyE));
        assert_eq!(GameApp::active_commands(&pressed), BTreeSet::new());

        GameApp::update_pressed_keys(&mut pressed, KeyCode::ControlRight, ElementState::Pressed);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::ThrowItem, InputCommand::EnterEditor])
        );
    }

    /// Unit under test: `GameApp::active_commands`.
    ///
    /// Preconditions: multiple physical keys mapped to the same logical command are held,
    /// then released one at a time.
    ///
    /// Invariants asserted: a command stays active while any of its bound keys is held,
    /// and clears only after the last bound key is released.
    #[test]
    fn active_commands_persist_until_last_bound_key_released() {
        let mut pressed = BTreeSet::new();
        GameApp::update_pressed_keys(&mut pressed, KeyCode::Space, ElementState::Pressed);
        GameApp::update_pressed_keys(&mut pressed, KeyCode::ShiftLeft, ElementState::Pressed);
        GameApp::update_pressed_keys(&mut pressed, KeyCode::ShiftRight, ElementState::Pressed);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::Jump])
        );

        GameApp::update_pressed_keys(&mut pressed, KeyCode::Space, ElementState::Released);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::Jump])
        );

        GameApp::update_pressed_keys(&mut pressed, KeyCode::ShiftLeft, ElementState::Released);
        assert_eq!(
            GameApp::active_commands(&pressed),
            BTreeSet::from([InputCommand::Jump])
        );

        GameApp::update_pressed_keys(&mut pressed, KeyCode::ShiftRight, ElementState::Released);
        assert!(GameApp::active_commands(&pressed).is_empty());
    }

    /// Unit under test: focus-loss handling clears the pressed-keys set.
    ///
    /// Preconditions: keys are held when focus is lost; release events for them never arrive.
    ///
    /// Invariants asserted: clearing `pressed_keys` (as the focus-loss handler does)
    /// drops all derived active commands so inputs do not stick across alt-tab.
    #[test]
    fn clearing_pressed_keys_drops_all_active_commands() {
        let mut pressed = BTreeSet::new();
        GameApp::update_pressed_keys(&mut pressed, KeyCode::ArrowLeft, ElementState::Pressed);
        GameApp::update_pressed_keys(&mut pressed, KeyCode::Space, ElementState::Pressed);
        assert!(!GameApp::active_commands(&pressed).is_empty());

        pressed.clear();
        assert!(GameApp::active_commands(&pressed).is_empty());
    }
}
#[test]
fn quick_jump_and_enter_taps_survive_one_tick_without_sticking() {
    let held = BTreeSet::new();
    let mut taps = BTreeSet::from([
        GameApp::latched_command(KeyCode::ShiftLeft, false).unwrap(),
        GameApp::latched_command(KeyCode::Enter, true).unwrap(),
    ]);
    assert_eq!(
        GameApp::sample_commands(&held, &mut taps),
        BTreeSet::from([InputCommand::Jump, InputCommand::Confirm])
    );
    assert!(GameApp::sample_commands(&held, &mut taps).is_empty());
    assert!(GameApp::latched_command(KeyCode::ArrowRight, false).is_none());
    assert_eq!(
        GameApp::latched_command(KeyCode::ArrowRight, true),
        Some(InputCommand::MoveRight)
    );
}
