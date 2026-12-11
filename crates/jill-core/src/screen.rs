//! Screen handler trait, tick result, and screen transition types.

use crate::ActiveInput;
use crate::render::RenderCommand;
use crate::runtime::RuntimeState;

/// A semantic sound cue emitted by gameplay during one tick.
///
/// This is the rodio-free boundary of the audio runtime (epic #8): gameplay and
/// the orchestrator only produce `SoundEvent`s; the audio backend maps each to a
/// VCL sound index and plays it. Variants are added as their emit points are
/// wired, so the enum only ever names sounds the game can actually trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SoundEvent {
    /// The player started a jump.
    PlayerJump,
    /// The player threw a knife / fired a weapon.
    PlayerFire,
    /// The player took a hit but survived.
    PlayerHurt,
    /// The player lost their last health point and died.
    PlayerDie,
    /// Audition a populated VCL slot from the Noisemaker menu.
    PreviewSample(usize),
    /// A VCL sound from the DOS engine's `snd_play`: one channel, replaced only by an equal or higher `pri`.
    Vcl {
        /// VCL sound slot.
        index: usize,
        /// DOS priority.
        pri: i16,
    },
}

/// Result produced by one call to [`ScreenHandler::tick`].
pub struct TickResult {
    /// Render commands to execute in order this tick.
    pub commands: Vec<RenderCommand>,
    /// Optional transition to a different screen, applied after rendering.
    pub transition: Option<ScreenTransition>,
    /// Sound events to play this tick.
    pub sound_events: Vec<SoundEvent>,
}

impl TickResult {
    /// Creates a tick result with no render commands, no transition, and no sound events.
    pub fn empty() -> Self {
        Self {
            commands: Vec::new(),
            transition: None,
            sound_events: Vec::new(),
        }
    }
}

/// Identifies the next screen to display after a screen transition.
///
/// Returned by [`ScreenHandler::tick`] inside [`TickResult::transition`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScreenTransition {
    /// Return to the main start menu.
    StartMenu,
    /// Play the episode's recorded demos in a loop until a key is pressed (DOS `dodemo`).
    Demo,
    /// Show the world map.
    Map,
    /// Load and play a specific level.
    Level {
        /// JN filename for the level, e.g. `"JN1L01.JN1"`.
        file: String,
        /// Level index.
        number: i32,
    },
    /// Advance the stage number on the current board without reloading it.
    AdvanceStage {
        /// Stage index recorded by the checkpoint.
        number: i32,
    },
    /// Restart the current level from the beginning.
    RestartLevel,
    /// Show the story screen (backed by `INTRO.JN1`).
    Story,
    /// Show the credits screen (backed by `INTRO.JN1`).
    Credits,
    /// Show the ordering information screen (backed by `INTRO.JN1`).
    OrderingInfo,
    /// Show the noisemaker screen (backed by `INTRO.JN1`).
    Noisemaker,
    /// Show an episode's closing pages: full-screen 320 x 200 views of the
    /// board just finished, one per world origin `(x, y)`, in order (the
    /// checkpoint chain that starts at counter 200).
    EndingPages {
        /// World-pixel top-left corner of each page.
        pages: Vec<(i32, i32)>,
    },
    /// The episode is finished: record a qualifying high score, then return
    /// to the start menu.
    EpisodeComplete,
    /// Save the live game into `slot` under `name`, then resume play.
    ///
    /// Emitted by an active level/map screen when the player triggers the
    /// control-panel SAVE option. The orchestrator performs the save against
    /// the still-active screen and does **not** swap handlers.
    PerformSave {
        /// Save-slot index.
        slot: usize,
        /// Player-entered (or default) save name.
        name: String,
    },
    /// Restore the saved game in `slot`, replacing the active screen.
    PerformLoad {
        /// Save-slot index.
        slot: usize,
    },
    /// Record a finished run's high score under `name`, then return to the
    /// start menu.
    ///
    /// Emitted by the high-score name-entry screen on game over once the player
    /// has entered a name.
    RecordHighScore {
        /// Player-entered high-score name.
        name: String,
        /// Final score to record.
        score: i32,
    },
    /// Open the in-game level editor (the `Ctrl+E` title-screen cheat).
    Editor,
    /// Exit the application.
    Quit,
}

/// One loaded screen; advances state and emits render commands on each tick.
///
/// The `ScreenHandler::tick` signature is stable after issue 44 and must not
/// change once the gameplay epic begins.
/// Whole output pixels per source pixel in a 75% zoom picture: `hud` for the panel, `play` (about 3/4 of it) for the playfield.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZoomScale {
    /// Output pixels per HUD pixel (x, y).
    pub hud: (u32, u32),
    /// Output pixels per world pixel (x, y).
    pub play: (u32, u32),
}

impl Default for ZoomScale {
    /// 4x4 HUD pixels and 3x3 world pixels: exactly 75%.
    fn default() -> Self {
        Self { hud: (4, 4), play: (3, 3) }
    }
}

impl ZoomScale {
    /// Scales for HUD pixels `hud`; world pixels are 3/4 of them, rounded to whole pixels.
    pub fn for_hud(hud: (u32, u32)) -> Self {
        let q = |v: u32| ((v * 3 + 2) / 4).max(1);
        Self { hud, play: (q(hud.0), q(hud.1)) }
    }

    /// World pixels a `w` x `h` HUD area shows, rounded up so the area is filled.
    pub fn view(&self, w: u32, h: u32) -> (u32, u32) {
        ((w * self.hud.0).div_ceil(self.play.0), (h * self.hud.1).div_ceil(self.play.1))
    }
}

/// A 75% zoom picture in three layers: HUD under and over the playfield (in `base_width` x 200 coordinates),
/// and the playfield (world pixels, its top left at 0,0) shown in `play_rect`, each at `scale`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ZoomFrame {
    /// Panel and frame drawn before the playfield.
    pub under: Vec<RenderCommand>,
    /// The playfield, drawn from (0, 0).
    pub playfield: Vec<RenderCommand>,
    /// Message boxes and bottom line drawn after the playfield; only the pixels they draw cover it.
    pub over: Vec<RenderCommand>,
    /// Width of the 200-row picture the HUD layers use (320, or 427 when wide).
    pub base_width: u32,
    /// The HUD's playfield area (x, y, w, h) in HUD pixels.
    pub play_rect: (i32, i32, u32, u32),
    /// Output pixels per HUD and per world pixel.
    pub scale: ZoomScale,
}

pub trait ScreenHandler {
    /// Advance the screen state by one fixed tick.
    ///
    /// Returns render commands for this tick and an optional transition to a
    /// new screen. The orchestrator applies the transition after capturing the
    /// commands from this result; the commands themselves come from the
    /// outgoing handler and are presented by the caller before the next tick
    /// uses the new handler.
    fn tick(&mut self, input: &ActiveInput, state: &mut RuntimeState) -> TickResult;

    /// Returns the local background track requested by the current screen.
    fn music_track(&self) -> Option<&str> {
        None
    }

    /// Board label and player bounding-box origin, for the opt-in QA trace.
    fn qa_player_position(&self) -> Option<(String, i32, i32)> {
        None
    }

    /// Whether short navigation presses should be retained between ticks.
    fn accepts_buffered_navigation(&self) -> bool {
        true
    }

    /// Compose an intermediate picture from the latest tick without changing screen state.
    /// `phase` runs from the previous tick's position (0) to the current one (1).
    fn intermediate_frame(
        &self,
        _commands: &[RenderCommand],
        _phase: f64,
        _run_direction: i32,
    ) -> Option<Vec<RenderCommand>> {
        None
    }

    /// Composes a 75% zoom picture (4:3, or 16:9 when `wide`) at `scale`; `None` keeps the normal picture.
    fn zoom_frame(&self, _commands: &[RenderCommand], _phase: f64, _wide: bool, _scale: ZoomScale) -> Option<ZoomFrame> {
        None
    }

    /// Composes a wider gameplay picture from the existing world state.
    fn widescreen_frame(
        &self,
        _commands: &[RenderCommand],
        _phase: f64,
        _run_direction: i32,
    ) -> Option<Vec<RenderCommand>> {
        None
    }

    /// Serializes the handler's current world-map JN bytes to an in-memory
    /// buffer for save and restore operations.
    ///
    /// Returns `None` for screens that do not own the map JN file (the start
    /// menu, intro screens, and level screens). Only `MapScreen` overrides
    /// this method, mirroring the `putCurrentLevelInFileMemory` semantics from
    /// the Java reference for the world-map round-trip.
    fn map_jn_bytes(&self) -> Option<Vec<u8>> {
        None
    }

    /// Serializes the handler's current level JN bytes to an in-memory buffer
    /// for restart-level operations.
    ///
    /// Returns `None` for screens that do not own a level JN file. Only
    /// `LevelScreen` overrides this method, allowing the orchestrator to
    /// reload the same level from memory when a `DieRestartLevel` message
    /// fires.
    fn level_jn_bytes(&self) -> Option<Vec<u8>> {
        None
    }

    /// Serializes a **live** save-game snapshot of this screen's JN file:
    /// the current background layer, the live object entities, and a save-data
    /// block built from `state` (level/health/inventory/score).
    ///
    /// Differs from [`map_jn_bytes`] / [`level_jn_bytes`], which return the
    /// load-time bytes for restart purposes. Only `LevelScreen` (acting as a
    /// regular level or the world map) overrides this; menus and intro screens
    /// return `None`, meaning "nothing to snapshot".
    ///
    /// [`map_jn_bytes`]: ScreenHandler::map_jn_bytes
    /// [`level_jn_bytes`]: ScreenHandler::level_jn_bytes
    fn snapshot_jn_bytes(&self, _state: &RuntimeState) -> Option<Vec<u8>> {
        None
    }

    /// Returns `true` when this screen is the world map (rather than a regular
    /// level).
    ///
    /// Lets the orchestrator decide, without cloning a JN buffer, whether a
    /// live [`snapshot_jn_bytes`] belongs in the map or level half of a save.
    /// Only `LevelScreen` acting as the world map overrides this.
    ///
    /// [`snapshot_jn_bytes`]: ScreenHandler::snapshot_jn_bytes
    fn is_world_map(&self) -> bool {
        false
    }

    /// Supplies the current save-slot names so an in-screen save / load menu
    /// can label its slots.
    ///
    /// The orchestrator pushes the runtime config's save-slot names after every
    /// screen transition and after each save. Only `LevelScreen` (which hosts
    /// the control-panel slot picker) overrides this; other screens ignore it.
    fn set_save_slot_names(&mut self, _names: Vec<String>) {}
}
