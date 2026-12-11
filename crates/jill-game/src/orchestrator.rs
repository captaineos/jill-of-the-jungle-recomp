//! Game orchestrator: owns the active screen handler and drives the tick and
//! transition loop.

use jill_core::{
    ActiveInput, InventoryObject, MAP_LEVEL, MessageDispatcher, RenderCommand, RuntimeState,
    ScreenHandler, ScreenTransition, SoundEvent,
};
use jill_data::cfg::{CfgFile, CfgHighScore, CfgSaveSlot};
use jill_data::episode::Episode;
use jill_data::jn::{BACKGROUND_HEIGHT, BACKGROUND_WIDTH, JnFile, JnObject, JnReadError, JnSaveData};
use jill_data::{DataDirectory, DataDirectoryError};
use thiserror::Error;

use crate::asset_cache::{AssetCache, AssetError};
use crate::entities::backgrounds::is_water_name;
use crate::entities::objects::checkpoint::board_filename;
use crate::saves::{RuntimeDir, SaveStore, SaveStoreError};
use crate::screens::editor_screen::EditorScreen;
use crate::screens::high_score_entry::HighScoreEntryScreen;
use crate::screens::intro_screens::{
    credits_screen, ending_screen, noisemaker_screen, ordering_info_screen, story_screen,
};
use crate::screens::level_screen::{LevelScreen, checkpoint_strings, sky_color_for};
use crate::screens::start_menu::StartMenuScreen;

/// Constructs a fresh [`StartMenuScreen`] from the given asset cache and the
/// runtime config.
///
/// `cfg` is the live runtime config (from the [`SaveStore`]) so the start
/// menu's high-score panel and load-game overlay reflect recorded scores and
/// saved games rather than the original shipped episode CFG (e.g. `JILL1.CFG`).
fn make_start_menu(cache: &AssetCache, cfg: &CfgFile, episode: &Episode) -> StartMenuScreen {
    StartMenuScreen::new(
        cache.intro_jn.clone(),
        episode.intro_jn(),
        cache.dma.clone(),
        cache.vcl.clone(),
        cfg.clone(),
        &cache.sha,
    )
}

/// Returns `true` when a transition installs a menu / passive screen that
/// should ignore keys held over from the previous screen until they are
/// released.
///
/// These screens act on a single key press (the start menu confirms a
/// selection; the story / credits / ordering / noisemaker screens dismiss on
/// any key), so a key still held from the screen that triggered the transition
/// would otherwise fire an unintended action on the first tick.  Gameplay
/// destinations ([`ScreenTransition::Level`] / [`ScreenTransition::Map`] /
/// [`ScreenTransition::RestartLevel`]) are excluded so a movement key held
/// through a level-change door keeps the player moving, matching the original.
fn transition_resets_input(transition: &ScreenTransition) -> bool {
    matches!(
        transition,
        ScreenTransition::StartMenu
            | ScreenTransition::Demo
            | ScreenTransition::Story
            | ScreenTransition::Credits
            | ScreenTransition::OrderingInfo
            | ScreenTransition::Noisemaker
            // The ending pages advance on a key press, so the key that ended
            // the macro or the previous page must not skip a page.
            | ScreenTransition::EndingPages { .. }
            | ScreenTransition::EpisodeComplete
            // The editor is entered via the Ctrl+E chord, so the held Ctrl/E
            // must not bleed into the editor's first tick as a paint/move.
            | ScreenTransition::Editor
            // RecordHighScore resets to the start menu via reset_to_start_menu,
            // so a held confirm key would bleed into it the same way.
            | ScreenTransition::RecordHighScore { .. }
    )
}

/// Loads the active episode's world-map JN file ([`Episode::map_jn`]) from
/// `data_dir` and constructs a [`LevelScreen`] with [`MAP_LEVEL`] as the level
/// number.
///
/// Using `LevelScreen` for the map matches the Java reference `MapLevelHandler`
/// which inherits `AbstractExecutingStdLevel` - the same entity update loop as
/// regular levels, giving the map full player physics and input.
fn load_map_screen(
    data_dir: &DataDirectory,
    episode: &Episode,
    cache: &AssetCache,
    dispatcher: &mut MessageDispatcher,
) -> Result<LevelScreen, LevelLoadError> {
    let map_file = episode.map_jn();
    let path = data_dir
        .resolve_path_case_insensitive(&map_file)
        .map_err(LevelLoadError::Resolve)?;
    let bytes = std::fs::read(&path).map_err(LevelLoadError::Read)?;
    LevelScreen::from_bytes(bytes, cache, MAP_LEVEL, dispatcher, sky_color_for(cache.jn_ext))
        .map_err(LevelLoadError::Parse)
}

/// Loads a level JN file from `data_dir` and constructs a [`LevelScreen`].
///
/// Used by [`GameOrchestrator::apply_transition`] on
/// [`ScreenTransition::Level`] when no in-memory bytes are available for the
/// requested level file.  `cache` supplies the shared episode assets (DMA,
/// SHA) consumed by the object and background entity factories.
fn load_level_screen(
    data_dir: &DataDirectory,
    cache: &AssetCache,
    file: &str,
    level_number: i32,
    dispatcher: &mut MessageDispatcher,
) -> Result<LevelScreen, LevelLoadError> {
    let path = data_dir
        .resolve_path_case_insensitive(file)
        .map_err(LevelLoadError::Resolve)?;
    let bytes = std::fs::read(&path).map_err(LevelLoadError::Read)?;
    LevelScreen::from_stage_entry(bytes, cache, level_number, dispatcher)
        .map_err(LevelLoadError::Parse)
}

/// Owns the current screen handler and drives the game tick and transition loop.
///
/// Constructed once at application start from a [`DataDirectory`]. The winit
/// event loop calls [`GameOrchestrator::tick`] at approximately 18 Hz (every
/// 55 ms) and passes the returned render commands to the presenter.
pub struct GameOrchestrator {
    /// Pre-loaded game assets shared across all screens.
    cache: AssetCache,
    /// Persistent game state carried across screen transitions.
    state: RuntimeState,
    /// Currently active screen handler.
    handler: Box<dyn ScreenHandler>,
    /// Data directory used to open JN files on screen transitions.
    ///
    /// Used in child issues 4-6 when `apply_transition` constructs `MapScreen`
    /// and `LevelScreen`, which must load their respective JN files from disk.
    #[allow(dead_code)]
    data_dir: DataDirectory,
    /// Active episode descriptor used to address per-episode JN filenames
    /// during screen transitions.
    episode: &'static Episode,
    /// Serialized world-map JN bytes preserved for save and restore operations.
    ///
    /// Populated from the outgoing handler's [`ScreenHandler::map_jn_bytes`]
    /// before each transition, mirroring `putCurrentLevelInFileMemory` from the
    /// Java reference implementation.
    map_jn_bytes: Option<Vec<u8>>,
    /// Gameplay runs through `jill-dos` (the ported DOS code) instead of the legacy screens.
    dos_engine: bool,
    /// Picture imitates CGA; copied into the runtime state every tick.
    cga_display: bool,
    /// Host display: 75% view zoom, and whether the picture is 16:9 (copied into the state each tick).
    view: (bool, bool, jill_core::ZoomScale),
    /// Serialized current-level JN bytes preserved for restart-level operations.
    ///
    /// Populated from the outgoing handler's
    /// [`ScreenHandler::level_jn_bytes`] whenever a level screen is replaced.
    /// Used to satisfy `ScreenTransition::RestartLevel` and to fall back to
    /// in-memory bytes for the previously visited level.
    level_jn_bytes: Option<Vec<u8>>,
    /// File name of the level currently held in [`level_jn_bytes`], when one
    /// is cached.  Used so [`apply_transition`] can decide whether the
    /// preserved bytes can be reused for an incoming
    /// [`ScreenTransition::Level`].
    ///
    /// [`apply_transition`]: GameOrchestrator::apply_transition
    /// [`level_jn_bytes`]: GameOrchestrator::level_jn_bytes
    level_jn_file: Option<String>,
    /// Level number associated with [`level_jn_bytes`], when one is cached.
    ///
    /// [`level_jn_bytes`]: GameOrchestrator::level_jn_bytes
    level_jn_number: Option<i32>,
    /// Shared message dispatcher used by level screens to receive
    /// `CheckpointChangeLevel`, `CheckpointChangeLevelPrevious`, and
    /// `DieRestartLevel` messages from gameplay subsystems.
    ///
    /// The orchestrator clears the dispatcher before constructing a new
    /// [`LevelScreen`] so stale handlers from a previous level do not survive
    /// the transition.
    dispatcher: MessageDispatcher,
    /// Render commands from the most recent game tick.
    ///
    /// Cached here for the event loop to re-present on vsync ticks that do not
    /// fire a game tick. Actual command execution via `execute_and_present` is
    /// wired in child issue 3.
    last_commands: Vec<RenderCommand>,
    /// Snapshot of [`RuntimeState`] taken the moment a new level is entered.
    ///
    /// Used by `RestartLevel` to restore health and inventory to their
    /// level-entry values while preserving accumulated score.  Mirrors the
    /// Java reference behavior where dying resets inventory to the pre-level
    /// state rather than the game-start state.
    level_entry_state: Option<RuntimeState>,
    /// Set to `true` when the active handler requests [`ScreenTransition::Quit`].
    quitting: bool,
    /// Sound cues emitted by the active handler on the most recent tick, drained
    /// by the host via [`GameOrchestrator::take_sound_events`] and forwarded to
    /// the audio backend. The gameplay/orchestrator layer never links `rodio`;
    /// this `Vec<SoundEvent>` is the rodio-free boundary.
    sound_events: Vec<SoundEvent>,
    /// Set after a transition installs a menu / passive screen so keys still
    /// held from the previous screen are ignored until released.  Prevents a
    /// confirm key (e.g. the in-level "really quit?" YES press) from bleeding
    /// into the freshly built start menu and immediately re-triggering its
    /// default action (auto-selecting PLAY -> world map).  Mirrors the Java
    /// reference, which calls `keyboard.clear()` before switching screens from
    /// a menu (`AbstractMenuJillLevel.validateMenu`).
    suppress_input_until_release: bool,
    /// Writable runtime storage for save games, high scores, and the working
    /// config copy.  Seeded from the original (read-only) `JILL1.CFG` on first
    /// launch; the save/restore and high-score menu layer drives this.
    saves: SaveStore,
}

impl GameOrchestrator {
    /// Constructs the orchestrator, loads assets, and boots [`StartMenuScreen`]
    /// for `episode`.
    ///
    /// Returns [`OrchestratorError`] if any required asset file is missing or
    /// fails to parse.
    pub fn new(
        data_dir: DataDirectory,
        episode: &'static Episode,
    ) -> Result<Self, OrchestratorError> {
        let runtime = RuntimeDir::for_episode(episode.jn_ext);
        Self::with_runtime(data_dir, episode, runtime)
    }

    /// Boots into the title screen with an explicitly chosen writable state directory.
    fn with_runtime(
        data_dir: DataDirectory,
        episode: &'static Episode,
        runtime: RuntimeDir,
    ) -> Result<Self, OrchestratorError> {
        let cache = AssetCache::load(&data_dir, episode)?;
        // Open the writable runtime store before moving `data_dir` into `Self`;
        // this seeds the per-user config copy from the original on first launch.
        let saves = SaveStore::open_with_runtime(runtime, &data_dir, episode)?;
        let handler: Box<dyn ScreenHandler> =
            Box::new(make_start_menu(&cache, saves.cfg(), episode));
        Ok(Self {
            cache,
            state: RuntimeState::new(),
            handler,
            data_dir,
            episode,
            map_jn_bytes: None,
            dos_engine: crate::screens::dos_play::enabled(),
            cga_display: false,
            view: (false, false, jill_core::ZoomScale::default()),
            level_jn_bytes: None,
            level_jn_file: None,
            level_jn_number: None,
            dispatcher: MessageDispatcher::new(),
            last_commands: Vec::new(),
            level_entry_state: None,
            quitting: false,
            sound_events: Vec::new(),
            suppress_input_until_release: false,
            saves,
        })
    }

    /// Returns a mutable reference to the orchestrator's shared message
    /// dispatcher.
    ///
    /// Gameplay subsystems publish level-transition messages
    /// (`CheckpointChangeLevel`, `CheckpointChangeLevelPrevious`,
    /// `DieRestartLevel`) here; an active [`LevelScreen`] is registered as a
    /// subscriber.  Tests use this accessor to dispatch synthetic messages.
    pub fn dispatcher_mut(&mut self) -> &mut MessageDispatcher {
        &mut self.dispatcher
    }

    /// Applies `transition` immediately, bypassing the message-dispatcher
    /// pipeline.
    ///
    /// Intended for developer tooling (e.g. the debug `L` key) that needs to
    /// drop the orchestrator into a specific screen without standing up a full
    /// gameplay loop first.
    pub fn force_transition(&mut self, transition: ScreenTransition) {
        self.apply_transition(transition);
    }

    /// Advances the active screen handler by one fixed game tick.
    ///
    /// Applies any [`ScreenTransition`] returned by the handler, then prepends the static
    /// status bar commands before the handler's commands. The returned command list begins with
    /// the status bar so renderers always draw it first without each screen needing to emit it.
    pub fn tick(&mut self, input: &ActiveInput) -> Vec<RenderCommand> {
        // After switching to a menu / passive screen, ignore keys held over
        // from the previous screen until they are released, then resume normal
        // input.  A held key is not a fresh press, so it must not drive the new
        // screen's per-key rising-edge logic (which would, for example, treat a
        // held confirm key as an immediate menu selection).
        let empty_input = ActiveInput::new();
        if self.suppress_input_until_release && input.is_empty() {
            self.suppress_input_until_release = false;
        }
        let effective_input = if self.suppress_input_until_release {
            &empty_input
        } else {
            input
        };

        self.state.cga_display = self.cga_display;
        (self.state.view_zoom, self.state.view_wide, self.state.view_scale) = self.view;
        let result = self.handler.tick(effective_input, &mut self.state);
        // Capture the sounds this handler emitted before any transition swap, so
        // the host can forward them to the audio backend after the tick.
        self.sound_events = result.sound_events;
        if let Some(transition) = result.transition {
            // Only arm the guard when keys are actually held: a screen that
            // auto-advances on a timer (e.g. the intro -> start menu) transitions
            // with empty input, and arming then would swallow the user's first
            // fresh key press on the new screen.
            let guard_input = !input.is_empty() && transition_resets_input(&transition);
            self.apply_transition(transition);
            if guard_input {
                self.suppress_input_until_release = true;
            }
        }
        // The typed-text channel is single-tick: clear it once the handler has
        // had its chance to consume it for text entry.
        self.state.text_input.clear();
        let mut commands = crate::status_bar::status_bar_commands();
        if self.episode.number != 1 {
            crate::status_bar::show_episode_title(&mut commands, self.episode.number);
        }
        if self.state.player_form != jill_core::PlayerForm::Jill {
            crate::status_bar::show_player_form_controls(&mut commands, self.state.player_form);
        } else if self.state.inventory.contains(&InventoryObject::Blade) {
            crate::status_bar::show_blade_weapon(&mut commands);
        } else if !self.state.inventory.contains(&InventoryObject::Knife) {
            crate::status_bar::hide_weapon_action(&mut commands);
        }
        commands.extend(result.commands);
        self.last_commands = commands.clone();
        commands
    }

    /// Removes and returns the sound cues emitted on the most recent [`tick`],
    /// leaving the buffer empty.
    ///
    /// The host (the winit `GameApp`) calls this after each tick and forwards
    /// the cues to the audio backend, keeping the gameplay layer `rodio`-free.
    ///
    /// [`tick`]: GameOrchestrator::tick
    pub fn take_sound_events(&mut self) -> Vec<SoundEvent> {
        std::mem::take(&mut self.sound_events)
    }

    /// Selects the ported DOS engine (true) or the legacy screens for new games and restores.
    pub fn set_dos_engine(&mut self, on: bool) {
        self.dos_engine = on;
    }

    /// Returns whether in-game sound is enabled (the NOISE toggle).
    ///
    /// The host mutes the audio backend when this is `false`.
    pub fn noise_enabled(&self) -> bool {
        self.state.noise_enabled
    }

    pub fn invincibility_enabled(&self) -> bool {
        self.state.invincible
    }

    pub fn set_invincibility(&mut self, enabled: bool) {
        self.state.invincible = enabled;
    }

    /// Sets the 75% view zoom and the 16:9 picture flag the screens see from the next tick.
    pub fn set_view(&mut self, zoom: bool, wide: bool) {
        (self.view.0, self.view.1) = (zoom, wide);
    }

    /// Sets the whole-pixel scales of the 75% zoom picture (they set how much world it shows) from the next tick.
    pub fn set_view_scale(&mut self, scale: jill_core::ZoomScale) {
        self.view.2 = scale;
    }

    /// Tells the screens the picture imitates CGA (kept across state resets).
    pub fn set_cga_display(&mut self, on: bool) {
        self.cga_display = on;
    }

    /// Returns the selected screen's background track name, when available.
    pub fn music_track(&self) -> Option<&str> {
        self.handler.music_track()
    }

    /// Board label and player position, for the opt-in `JILL_QA_TRACE` log.
    pub fn qa_player_position(&self) -> Option<(String, i32, i32)> {
        self.handler.qa_player_position()
    }

    /// Reports whether navigation taps are discrete menu inputs on this screen.
    pub fn accepts_buffered_navigation(&self) -> bool {
        self.handler.accepts_buffered_navigation()
    }

    /// Sets the printable characters typed since the previous tick, for text
    /// entry (save / high-score names).
    ///
    /// The host calls this before [`tick`], which clears the buffer after the
    /// active screen has consumed it.
    ///
    /// [`tick`]: GameOrchestrator::tick
    pub fn set_text_input(&mut self, text: &[char]) {
        self.state.text_input.clear();
        self.state.text_input.extend_from_slice(text);
    }

    /// Returns `true` when the active handler has requested
    /// [`ScreenTransition::Quit`].
    pub fn is_quitting(&self) -> bool {
        self.quitting
    }

    /// Returns a reference to the pre-loaded asset cache.
    pub fn cache(&self) -> &AssetCache {
        &self.cache
    }

    /// Returns the render commands produced by the most recent game tick.
    pub fn last_commands(&self) -> &[RenderCommand] {
        &self.last_commands
    }

    /// Returns a freshly composed render-only frame when the active screen supports it.
    pub fn intermediate_frame(&self, phase: f64, run_direction: i32) -> Option<Vec<RenderCommand>> {
        self.handler
            .intermediate_frame(&self.last_commands, phase, run_direction)
    }

    /// Composes the 75% zoom picture when the screen supports it (4:3, or 16:9 when `wide`), at the scale last set.
    pub fn zoom_frame(&self, phase: f64, wide: bool) -> Option<jill_core::ZoomFrame> {
        self.handler.zoom_frame(&self.last_commands, phase, wide, self.view.2)
    }

    /// Composes the expanded viewport when a map or level is active.
    pub fn widescreen_frame(&self, phase: f64, run_direction: i32) -> Option<Vec<RenderCommand>> {
        self.handler
            .widescreen_frame(&self.last_commands, phase, run_direction)
    }

    /// Returns the current high-score table from the runtime config.
    pub fn high_scores(&self) -> &[CfgHighScore] {
        self.saves.high_scores()
    }

    /// Returns the current save slots from the runtime config.
    pub fn save_slots(&self) -> &[CfgSaveSlot] {
        self.saves.save_slots()
    }

    /// Records a new high score (sorted, capped) and persists the config.
    pub fn record_high_score(&mut self, name: &str, score: i32) -> Result<(), SaveStoreError> {
        self.saves.record_high_score(name, score)
    }

    /// Snapshots the current game into `slot` under `name`.
    ///
    /// Captures a **live** JN snapshot of the active screen
    /// ([`ScreenHandler::snapshot_jn_bytes`]) - the current background, object
    /// entities, and runtime save-data - and pairs it with the orchestrator's
    /// map bytes when saving inside a level. A world-map save uses the live map
    /// as the active snapshot so it can be restored before any level is entered.
    /// Returns [`SaveError::NothingToSave`] on screens without a live game.
    pub fn save_to_slot(&mut self, slot: usize, name: &str) -> Result<(), SaveError> {
        // A save requires an active game screen producing a live snapshot;
        // the start menu / intro screens return `None`.
        let Some(live) = self.handler.snapshot_jn_bytes(&self.state) else {
            return Err(SaveError::NothingToSave);
        };
        // The DOS-engine screen keeps its own map snapshot (`tempname`).
        let handler_map = self.handler.map_jn_bytes();
        // Restore uses the active snapshot's level marker to select its screen.
        // The map snapshot has the map marker even when no level has been played.
        let map = if self.handler.is_world_map() {
            live.as_slice()
        } else {
            handler_map.as_deref()
                .or(self.map_jn_bytes.as_deref())
                .ok_or(SaveError::NothingToSave)?
        };
        self.saves.save_game(slot, name, map, &live)?;
        Ok(())
    }

    /// Restores a saved game from `slot`, replacing the active screen and
    /// seeding [`RuntimeState`] from the saved snapshot's save-data block.
    ///
    /// Reads back the `(map, level)` JN snapshots, caches the map bytes for the
    /// next `Map` transition, and reconstructs the saved screen: the world map
    /// when the saved level number is [`MAP_LEVEL`], otherwise the level.
    /// Health / score / inventory are restored from the reconstructed screen's
    /// save-data block; `lives` is not in the DOS save block and is carried
    /// as-is.
    ///
    /// The restore is **transactional**: every fallible step (parsing the
    /// snapshots, constructing the replacement screen into a fresh dispatcher)
    /// runs into locals before any field of `self` is mutated, so a corrupt or
    /// incomplete save leaves the current game fully intact.
    pub fn restore_from_slot(&mut self, slot: usize) -> Result<(), SaveError> {
        let (map_bytes, level_bytes) = self.saves.load_game(slot)?;
        if self.dos_engine {
            return self.restore_dos(&map_bytes, &level_bytes);
        }
        let mut level_jn = JnFile::from_bytes(level_bytes.clone()).map_err(SaveError::Parse)?;
        let level_number = i32::from(level_jn.save_data().level() as i16);

        // Build the replacement screen into a fresh dispatcher and recover the
        // runtime state, all in locals; nothing on `self` is touched yet.
        let mut new_dispatcher = MessageDispatcher::new();
        if level_number == MAP_LEVEL {
            // Saved on the world map: reconstruct the map; its (live) save-data
            // block carries the runtime state.
            let map_jn = JnFile::from_bytes(map_bytes.clone()).map_err(SaveError::Parse)?;
            let restored_state = self.runtime_state_from(map_jn.save_data());
            let screen = LevelScreen::from_bytes(
                map_bytes.clone(),
                &self.cache,
                MAP_LEVEL,
                &mut new_dispatcher,
                sky_color_for(self.cache.jn_ext),
            )
            .map_err(SaveError::Parse)?;

            // Commit (infallible): swap in the new dispatcher, state, and screen.
            self.dispatcher = new_dispatcher;
            self.state = restored_state;
            self.map_jn_bytes = Some(map_bytes);
            // No level context for a map restore (the player re-enters a level
            // from the map, which loads it fresh).
            self.level_jn_bytes = None;
            self.level_jn_file = None;
            self.level_jn_number = None;
            self.level_entry_state = Some(self.state.clone());
            self.handler = Box::new(screen);
        } else {
            let mut restored_state = self.runtime_state_from(level_jn.save_data());
            // Earlier builds put the firebird token in the inventory; DOS
            // never does (probe `bird9`), so a restored save drops it.
            restored_state.inventory.retain(|item| *item != InventoryObject::Firebird);
            let file = self.restored_level_file(level_number);
            let authored = self.source_board(&file);
            let level_bytes = if let Some(original) = &authored
                && (self.restore_legacy_water(&mut level_jn, original)
                    | Self::restore_lost_door_triggers(&mut level_jn, original)
                    | Self::restore_lost_transform_tokens(&mut level_jn, original))
            {
                level_jn.to_bytes()
            } else {
                level_bytes
            };
            let restart_bytes = authored
                .as_ref()
                .and_then(|original| Self::respawn_at_stage_entry(&level_bytes, original, level_number))
                .unwrap_or(level_bytes);
            let mut screen = LevelScreen::new(
                level_jn,
                restart_bytes,
                &self.cache,
                level_number,
                &mut new_dispatcher,
                sky_color_for(self.cache.jn_ext),
            );
            if let Some(original) = &authored {
                screen.use_authored_music(original);
            }
            let level_jn_bytes = screen.level_jn_bytes();

            // Commit (infallible).
            self.dispatcher = new_dispatcher;
            self.state = restored_state;
            self.map_jn_bytes = Some(map_bytes);
            self.level_jn_bytes = level_jn_bytes;
            self.level_jn_file = Some(file);
            self.level_jn_number = Some(level_number);
            self.level_entry_state = Some(self.state.clone());
            self.handler = Box::new(screen);
        }
        Ok(())
    }

    /// Restores a save into the DOS-engine screen; the saved map is `tempname` unless the save was made on the map.
    fn restore_dos(&mut self, map_bytes: &[u8], level_bytes: &[u8]) -> Result<(), SaveError> {
        let map = (map_bytes != level_bytes).then(|| map_bytes.to_vec());
        let level_bytes = &if map.is_some() { self.repair_old_save(level_bytes) } else { level_bytes.to_vec() };
        let jn = JnFile::from_bytes(level_bytes.to_vec()).map_err(SaveError::Parse)?;
        let state = self.runtime_state_from(jn.save_data());
        // In play (R key) or from the start menu: DOS takes different paths.
        let in_game = self.handler.snapshot_jn_bytes(&self.state).is_some();
        let screen = crate::screens::dos_play::DosPlayScreen::restore(self.data_dir.as_path().to_path_buf(), &self.cache, level_bytes, map, in_game)
            .ok_or(SaveError::NothingToSave)?;
        self.dispatcher.clear();
        self.state = state;
        self.map_jn_bytes = None;
        self.level_jn_bytes = None;
        self.level_jn_file = None;
        self.level_jn_number = None;
        self.level_entry_state = Some(self.state.clone());
        self.handler = Box::new(screen);
        Ok(())
    }

    /// Level saves from older builds lost transform tokens, door triggers or water and held the firebird (Ep1 item 5); DOS boards keep them.
    /// Repairs only when the saved board is the stage's own file (>= 90% of background cells match).
    fn repair_old_save(&self, level_bytes: &[u8]) -> Vec<u8> {
        let Ok(mut jn) = JnFile::from_bytes(level_bytes.to_vec()) else { return level_bytes.to_vec() };
        let stage = i32::from(jn.save_data().level() as i16);
        let Some(original) = self.source_board(&self.restored_level_file(stage)) else { return level_bytes.to_vec() };
        let cells: Vec<(usize, usize)> = (0..BACKGROUND_WIDTH).flat_map(|x| (0..BACKGROUND_HEIGHT).map(move |y| (x, y))).collect();
        let same = cells.iter().filter(|&&(x, y)| jn.background().map_code(x, y) == original.background().map_code(x, y)).count();
        if same * 10 < cells.len() * 9 {
            return level_bytes.to_vec();
        }
        let fixed = self.restore_legacy_water(&mut jn, &original)
            | Self::restore_lost_door_triggers(&mut jn, &original)
            | Self::restore_lost_transform_tokens(&mut jn, &original);
        let bird = self.episode.number == 1 && jn.save_data().inventory().contains(&5);
        if bird {
            jn.retain_inventory(|i| i != 5);
        }
        if fixed || bird { jn.to_bytes() } else { level_bytes.to_vec() }
    }

    /// Returns `save` with Jill moved onto the stage's entrance checkpoint
    /// (counter `level_number` on the authored board `original`), feet on its
    /// bottom edge, or `None` when the board has no such checkpoint.
    ///
    /// A restored level restarts from these bytes after a death. DOS respawns
    /// a restored game at the stage entrance, not where the save was made
    /// (probes `a2-water2`, `a3-b4water`, `a3-s0C`); respawning at the save
    /// point looped deaths when a save was made mid-air or beside a hazard.
    /// The rest of the board stays as saved.
    fn respawn_at_stage_entry(save: &[u8], original: &JnFile, level_number: i32) -> Option<Vec<u8>> {
        let counter = i16::try_from(level_number).ok()?;
        let entrance = original
            .objects()
            .iter()
            .find(|object| object.object_type() == 12 && object.counter() == counter)?;
        let mut board = JnFile::from_bytes(save.to_vec()).ok()?;
        let player = board.objects().iter().position(|object| object.object_type() == 0)?;
        let jill = board.object_mut(player)?;
        let feet = entrance.y().saturating_add(entrance.height());
        jill.set_position(entrance.x(), feet.saturating_sub(jill.height()));
        Some(board.to_bytes())
    }

    fn source_board(&self, file: &str) -> Option<JnFile> {
        let reader = self.data_dir.open_reader(file).ok()?;
        JnFile::from_bytes(reader.as_bytes().to_vec()).ok()
    }

    /// Older OpenJill saves serialized water cells as empty. Recover their
    /// authored tiles while preserving player state, pickups and opened doors.
    fn restore_legacy_water(&self, saved: &mut JnFile, original: &JnFile) -> bool {
        let mut restored = false;
        for x in 0..BACKGROUND_WIDTH {
            for y in 0..BACKGROUND_HEIGHT {
                if saved.background().map_code(x, y) != Some(0) {
                    continue;
                }
                let Some(code) = original.background().map_code(x, y) else {
                    continue;
                };
                if self
                    .cache
                    .dma
                    .get_by_map_code(code)
                    .is_some_and(|tile| is_water_name(tile.name()))
                {
                    saved.set_background_code(x, y, code);
                    restored = true;
                }
            }
        }
        restored
    }

    /// Earlier OpenJill builds used up a locked door's touch trigger on the
    /// first touch, even without the key, and saved the level without it. Puts
    /// back the authored triggers (object 15) of every door (object 24) that is
    /// still shut in `saved` but has lost all of its triggers. Returns `true`
    /// when any was restored.
    fn restore_lost_door_triggers(saved: &mut JnFile, original: &JnFile) -> bool {
        const DOOR: u8 = 24;
        const TRIGGER: u8 = 15;
        let has = |jn: &JnFile, kind: u8, link: i16| {
            jn.objects().iter().any(|obj| obj.object_type() == kind && obj.counter() == link)
        };
        let lost: Vec<JnObject> = original
            .objects()
            .iter()
            .filter(|obj| obj.object_type() == TRIGGER)
            .filter(|obj| has(saved, DOOR, obj.counter()) && !has(saved, TRIGGER, obj.counter()))
            .cloned()
            .collect();
        for trigger in &lost {
            saved.push_object(trigger.clone());
        }
        !lost.is_empty()
    }

    /// Earlier OpenJill builds used up the firebird and Jill transform tokens
    /// (type 28, counter 5 or 0) as inventory pickups and saved the level
    /// without them, which left stage 9 unfinishable (a playtester's slot 1). DOS
    /// leaves them on the board (probe `bird9`). Puts back every authored
    /// transform token missing from `saved`; returns `true` when any was.
    fn restore_lost_transform_tokens(saved: &mut JnFile, original: &JnFile) -> bool {
        const TOKEN: u8 = 28;
        let lost: Vec<JnObject> = original
            .objects()
            .iter()
            .filter(|obj| obj.object_type() == TOKEN && matches!(obj.counter(), 0 | 5))
            .filter(|obj| {
                !saved.objects().iter().any(|kept| {
                    kept.object_type() == TOKEN
                        && kept.counter() == obj.counter()
                        && (kept.x(), kept.y()) == (obj.x(), obj.y())
                })
            })
            .cloned()
            .collect();
        for token in &lost {
            saved.push_object(token.clone());
        }
        !lost.is_empty()
    }

    /// A DOS save records the stage number, which can differ from its board's filename.
    fn restored_level_file(&self, stage: i32) -> String {
        use std::collections::{HashSet, VecDeque};
        let map = self.episode.map_jn();
        let mut boards = VecDeque::from([map.clone()]);
        let mut seen = HashSet::from([map.to_ascii_lowercase()]);
        let mut local_board = None;
        while let Some(file) = boards.pop_front() {
            let Some(board) = self.source_board(&file) else {
                continue;
            };
            for (number, route) in checkpoint_strings(&board) {
                let route = route.trim();
                if board_filename(route, self.episode.jn_ext) {
                    if number == stage {
                        return route.to_owned();
                    }
                    if seen.insert(route.to_ascii_lowercase()) {
                        boards.push_back(route.to_owned());
                    }
                } else if number == stage && route.is_empty() && local_board.is_none() {
                    local_board = Some(file.clone());
                }
            }
        }
        local_board.unwrap_or_else(|| self.episode.level_jn(stage))
    }

    /// Builds a fresh [`RuntimeState`] from a saved JN save-data block,
    /// carrying the current `lives` (which the DOS save block omits).
    fn runtime_state_from(&self, save_data: &JnSaveData) -> RuntimeState {
        let mut state = self.state.clone();
        state.level = i32::from(save_data.level() as i16);
        state.health = i32::from(save_data.health());
        state.score = save_data.score() as i32;
        state.inventory = save_data
            .inventory()
            .iter()
            .filter_map(|&code| InventoryObject::from_index(code))
            .collect();
        state
    }

    /// Applies a screen transition returned by the active handler.
    ///
    /// When the outgoing handler owns map JN bytes, captures them into
    /// [`map_jn_bytes`] before swapping (mirroring `putCurrentLevelInFileMemory`
    /// from the Java reference). Handlers that do not own a JN file return
    /// `None`, and the stored bytes are left intact so map state survives
    /// trips through the intro/credits screens. The [`ScreenTransition::StartMenu`]
    /// arm is the exception: returning to the title menu abandons the run, so it
    /// resets the runtime state and clears the cached bytes.
    ///
    /// [`map_jn_bytes`]: GameOrchestrator::map_jn_bytes
    fn apply_transition(&mut self, transition: ScreenTransition) {
        // Capture the outgoing screen's JN bytes before swapping. For the world
        // map, capture a *live* snapshot (current player position + the already
        // -used level entrances dropped, since a fired checkpoint snapshots to
        // `None`) so progress survives the trip into and back out of a level.
        // Re-using the authored MAP.JN1 bytes would respawn Jill at the start
        // every time, stranding her at the first level.
        let captured_map = if self.handler.is_world_map() {
            self.handler.snapshot_jn_bytes(&self.state)
        } else {
            self.handler.map_jn_bytes()
        };
        if let Some(bytes) = captured_map {
            self.map_jn_bytes = Some(bytes);
        }
        if let Some(bytes) = self.handler.level_jn_bytes() {
            self.level_jn_bytes = Some(bytes);
        }

        match transition {
            ScreenTransition::StartMenu => {
                // Returning to the title menu abandons any game in progress, so
                // reset the runtime state (inventory, score, lives) and the
                // cached level/map bytes. Without this, leaving a level to the
                // main menu kept the inventory, letting the player re-collect
                // the same pickups on the next run.
                self.reset_to_start_menu();
            }
            ScreenTransition::Story => {
                self.dispatcher.clear();
                self.handler = Box::new(story_screen(
                    self.cache.intro_jn.clone(),
                    self.cache.dma.clone(),
                ));
            }
            ScreenTransition::Credits => {
                self.dispatcher.clear();
                self.handler = Box::new(credits_screen(
                    self.cache.intro_jn.clone(),
                    self.cache.dma.clone(),
                ));
            }
            ScreenTransition::OrderingInfo => {
                self.dispatcher.clear();
                self.handler = Box::new(ordering_info_screen(
                    self.cache.intro_jn.clone(),
                    self.cache.dma.clone(),
                ));
            }
            ScreenTransition::Demo => {
                self.dispatcher.clear();
                match self.dos_engine.then(|| crate::screens::dos_play::DosPlayScreen::new_demo(self.data_dir.as_path().to_path_buf(), &self.cache)).flatten() {
                    Some(screen) => self.handler = Box::new(screen),
                    None => self.reset_to_start_menu(),
                }
            }
            ScreenTransition::Noisemaker => {
                self.dispatcher.clear();
                self.handler = Box::new(noisemaker_screen(
                    self.cache.intro_jn.clone(),
                    self.cache.dma.clone(),
                    &self.cache.vcl,
                ));
            }
            ScreenTransition::EndingPages { pages } => {
                // The pages are drawn from the board just finished; its bytes
                // were captured into `level_jn_bytes` above.
                let board = self
                    .level_jn_bytes
                    .as_deref()
                    .and_then(|bytes| JnFile::from_bytes(bytes.to_vec()).ok());
                self.dispatcher.clear();
                match board {
                    Some(board) => {
                        self.handler =
                            Box::new(ending_screen(board, self.cache.dma.clone(), pages));
                    }
                    None => self.game_over(),
                }
            }
            ScreenTransition::EpisodeComplete => self.game_over(),
            ScreenTransition::Editor => {
                self.dispatcher.clear();
                let levels = RuntimeDir::with_root(self.saves.dir_path().join("levels"));
                self.handler = Box::new(EditorScreen::new(
                    JnFile::blank(),
                    self.cache.dma.clone(),
                    levels,
                ));
            }
            ScreenTransition::Quit => {
                self.quitting = true;
            }
            ScreenTransition::PerformSave { slot, name } => {
                // Snapshot the still-active screen into the slot; the handler is
                // intentionally not swapped so play resumes on the next tick.
                if let Err(err) = self.save_to_slot(slot, &name) {
                    eprintln!("save to slot {slot} failed: {err}");
                }
            }
            ScreenTransition::PerformLoad { slot } => {
                // `restore_from_slot` reconstructs the saved screen on success;
                // on failure the current screen is left untouched.
                if let Err(err) = self.restore_from_slot(slot) {
                    eprintln!("restore from slot {slot} failed: {err}");
                }
            }
            ScreenTransition::RecordHighScore { name, score } => {
                // From the high-score name-entry screen: record the run's score
                // then start a fresh game at the menu.
                if let Err(err) = self.record_high_score(&name, score) {
                    eprintln!("failed to record high score: {err}");
                }
                self.reset_to_start_menu();
            }
            ScreenTransition::Map => {
                self.dispatcher.clear();
                // Opt-in DOS engine (jill-dos): one screen runs the map and all levels.
                if self.dos_engine
                    && let Some(screen) = crate::screens::dos_play::DosPlayScreen::new_game(
                        self.data_dir.as_path().to_path_buf(),
                        &self.cache,
                    )
                {
                    self.handler = Box::new(screen);
                    self.push_save_slot_names();
                    return;
                }
                let map_file = self.episode.map_jn();
                // Prefer the in-memory map JN bytes captured from a previous
                // visit; only reach to disk on the first transition to Map.
                // LevelScreen with MAP_LEVEL gives the map the full entity
                // update loop (player physics, input, viewport scrolling),
                // matching the Java reference MapLevelHandler.
                let map_result = match self.map_jn_bytes.clone() {
                    Some(bytes) => LevelScreen::from_bytes(
                        bytes,
                        &self.cache,
                        MAP_LEVEL,
                        &mut self.dispatcher,
                        sky_color_for(self.cache.jn_ext),
                    )
                    .map_err(LevelLoadError::Parse),
                    None => load_map_screen(
                        &self.data_dir,
                        self.episode,
                        &self.cache,
                        &mut self.dispatcher,
                    ),
                };
                match map_result {
                    Ok(screen) => {
                        self.handler = Box::new(screen);
                    }
                    Err(err) => {
                        eprintln!(
                            "failed to load {map_file} ({err}); falling back to start menu"
                        );
                        self.handler =
                            Box::new(make_start_menu(&self.cache, self.saves.cfg(), self.episode));
                    }
                }
            }
            ScreenTransition::AdvanceStage { number } => {
                self.level_jn_number = Some(number);
                self.level_entry_state = Some(self.state.clone());
            }
            ScreenTransition::Level { file, number } => {
                let mut dispatcher = MessageDispatcher::new();
                // Several stages can share a board file. Cached bytes carry
                // the previous stage's player position and entity state.
                let cached = self
                    .level_jn_bytes
                    .as_ref()
                    .zip(self.level_jn_file.as_ref())
                    .filter(|(_, cached_file)| {
                        self.level_jn_number == Some(number)
                            && cached_file.eq_ignore_ascii_case(file.as_str())
                    })
                    .map(|(bytes, _)| bytes.clone());
                let level_result = match cached {
                    Some(bytes) => LevelScreen::from_bytes(
                        bytes,
                        &self.cache,
                        number,
                        &mut dispatcher,
                        sky_color_for(self.cache.jn_ext),
                    )
                    .map(|mut screen| {
                        if let Some(original) = self.source_board(&file) {
                            screen.use_authored_music(&original);
                        }
                        screen
                    })
                    .map_err(LevelLoadError::Parse),
                    None => load_level_screen(
                        &self.data_dir,
                        &self.cache,
                        &file,
                        number,
                        &mut dispatcher,
                    ),
                };
                match level_result {
                    Ok(screen) => {
                        self.dispatcher = dispatcher;
                        self.state.level = number;
                        self.level_jn_bytes = screen.level_jn_bytes();
                        self.level_jn_file = Some(file);
                        self.level_jn_number = Some(number);
                        self.level_entry_state = Some(self.state.clone());
                        self.handler = Box::new(screen);
                    }
                    Err(err) => {
                        eprintln!(
                            "failed to load level {file} ({err}); keeping the current game"
                        );
                    }
                }
            }
            ScreenTransition::RestartLevel => {
                // A death consumes one life. When the last one is spent the run
                // is over; otherwise the level restarts from its entry state.
                // God mode keeps the life count (so a playtest fall-out respawns
                // indefinitely without burning through lives).
                if !self.state.invincible {
                    self.state.lives -= 1;
                }
                if self.state.lives <= 0 {
                    self.game_over();
                } else if let Some(bytes) = self.level_jn_bytes.clone() {
                    self.dispatcher.clear();
                    let level_number = self.level_jn_number.unwrap_or(0);
                    match LevelScreen::from_bytes(
                        bytes,
                        &self.cache,
                        level_number,
                        &mut self.dispatcher,
                        sky_color_for(self.cache.jn_ext),
                    ) {
                        Ok(mut screen) => {
                            if let Some(original) = self
                                .level_jn_file
                                .as_deref()
                                .and_then(|file| self.source_board(file))
                            {
                                screen.use_authored_music(&original);
                            }
                            if let Some(entry) = &self.level_entry_state {
                                self.state.health = entry.health;
                                self.state.inventory = entry.inventory.clone();
                            }
                            self.handler = Box::new(screen);
                        }
                        Err(err) => {
                            eprintln!(
                                "failed to restart level ({err}); falling back to start menu"
                            );
                            self.handler = Box::new(make_start_menu(
                                &self.cache,
                                self.saves.cfg(),
                                self.episode,
                            ));
                        }
                    }
                } else {
                    eprintln!(
                        "RestartLevel requested without cached level bytes; falling back to start menu"
                    );
                    // Clear the dispatcher before the swap so no stale level
                    // subscribers or pending messages survive into the menu.
                    self.dispatcher.clear();
                    self.handler =
                        Box::new(make_start_menu(&self.cache, self.saves.cfg(), self.episode));
                }
            }
        }

        // Refresh the (possibly new) handler's save-slot labels: a transition
        // may have built a new screen, and a `PerformSave` changed the names.
        self.push_save_slot_names();
    }

    /// Ends the current run.
    ///
    /// When the final score qualifies for the high-score table, installs the
    /// [`HighScoreEntryScreen`] so the player can enter a name (recording and
    /// the reset then happen on the resulting
    /// [`ScreenTransition::RecordHighScore`]); otherwise resets straight to the
    /// start menu.
    fn game_over(&mut self) {
        if self.score_qualifies(self.state.score) {
            self.dispatcher.clear();
            self.handler = Box::new(HighScoreEntryScreen::new(self.state.score));
        } else {
            self.reset_to_start_menu();
        }
    }

    /// Returns `true` when `score` would make the high-score table (it is
    /// positive and beats at least one existing entry, including empty slots).
    fn score_qualifies(&self, score: i32) -> bool {
        score > 0
            && self
                .saves
                .high_scores()
                .iter()
                .any(|entry| score > entry.score())
    }

    /// Resets the runtime state and cached level/map bytes for a fresh game and
    /// returns to the start menu (built from the runtime config).
    fn reset_to_start_menu(&mut self) {
        let invincibility = self.state.invincible;
        self.state = RuntimeState::new();
        self.state.invincible = invincibility;
        self.map_jn_bytes = None;
        self.level_jn_bytes = None;
        self.level_jn_file = None;
        self.level_jn_number = None;
        self.level_entry_state = None;
        self.dispatcher.clear();
        self.handler = Box::new(make_start_menu(&self.cache, self.saves.cfg(), self.episode));
    }

    /// Pushes the current CFG save-slot names into the active handler so an
    /// in-screen save / load menu can label its slots.
    fn push_save_slot_names(&mut self) {
        let names: Vec<String> = self
            .saves
            .save_slots()
            .iter()
            .map(|slot| slot.name().to_string())
            .collect();
        self.handler.set_save_slot_names(names);
    }
}

/// Error returned when constructing [`GameOrchestrator`] fails.
#[derive(Debug, Error)]
pub enum OrchestratorError {
    /// Asset loading from the data directory failed.
    #[error("failed to load game assets: {0}")]
    AssetLoad(#[from] AssetError),
    /// Opening the writable runtime store (config seed) failed.
    #[error("failed to open save store: {0}")]
    SaveStore(#[from] SaveStoreError),
}

/// Error returned when saving the current game to a slot fails.
#[derive(Debug, Error)]
pub enum SaveError {
    /// A save-store operation (slot bounds, I/O, config) failed.
    #[error(transparent)]
    Store(#[from] SaveStoreError),
    /// No level has been entered yet, so there is nothing to snapshot.
    #[error("no game in progress to save")]
    NothingToSave,
    /// A saved JN snapshot could not be parsed during a restore.
    #[error("failed to parse saved level: {0}")]
    Parse(#[source] JnReadError),
}

/// Error returned when loading a map or level JN file during a screen transition fails.
#[derive(Debug, Error)]
enum LevelLoadError {
    /// Case-insensitive lookup of the level file failed.
    #[error("failed to resolve level file: {0}")]
    Resolve(#[source] DataDirectoryError),
    /// Reading the resolved level bytes from disk failed.
    #[error("failed to read level file: {0}")]
    Read(#[source] std::io::Error),
    /// Parsing the level bytes into a `JnFile` failed.
    #[error("failed to parse level file: {0}")]
    Parse(#[source] JnReadError),
}

#[cfg(test)]
mod tests {
    use super::{GameOrchestrator, SaveError};
    use crate::asset_cache::AssetCache;
    use crate::saves::SaveStore;
    use jill_core::runtime::RuntimeState;
    use jill_core::{
        ActiveInput, InputCommand, InventoryObject, RenderCommand, ScreenHandler, ScreenTransition,
        SoundEvent, TickResult,
    };
    use jill_data::DataDirectory;
    use jill_data::cfg::CfgFile;
    use jill_data::dma::DmaFile;
    use jill_data::episode;
    use jill_data::jn::JnFile;
    use jill_data::sha::ShaFile;
    use jill_data::vcl::VclFile;

    /// Byte count for a minimal valid SHA header (128 u32 offsets + 128 u16 sizes).
    ///
    /// All zeros: every entry has offset=0 and size=0, so `is_valid()` returns
    /// false for all entries and no tilesets are parsed.
    const SHA_HEADER_BYTES: usize = 128 * 4 + 128 * 2;

    /// Byte count for a minimal valid VCL file.
    ///
    /// 400-byte sound-entry skip + 40 u32 text offsets + 40 u16 text lengths,
    /// all zeros: no text entries are parsed.
    const VCL_MIN_BYTES: usize = 400 + 40 * 4 + 40 * 2;

    /// Byte count for a minimal valid CFG file with all-zero fields.
    ///
    /// 10 high-score names (10 bytes each) + 20-byte hole + 10 i32 scores +
    /// 6 save names (12 bytes each) + setup/joystick/display/music/sound flags.
    const CFG_MIN_BYTES: usize = 10 * 10 + 20 + 10 * 4 + 6 * 12 + 2 + 2 + 6 * 2 + 2 + 2 + 2;

    /// Byte count for a minimal valid `JnFile` with all-zero background and save data.
    ///
    /// 128Ã—64 background cells (u16 each) + 0-object count (u16) + save data block.
    const JN_MIN_BYTES: usize = 128 * 64 * 2 + 2 + 70;

    /// Creates a minimal valid [`AssetCache`] from synthetic zero-byte buffers.
    ///
    /// Used by orchestrator tests to avoid loading real game files.
    fn synthetic_cache() -> AssetCache {
        let dma = DmaFile::from_bytes(vec![]).expect("empty DMA should parse");
        let sha =
            ShaFile::from_bytes(vec![0u8; SHA_HEADER_BYTES]).expect("zero SHA header should parse");
        let vcl = VclFile::from_bytes(vec![0u8; VCL_MIN_BYTES]).expect("zero VCL should parse");
        let cfg = CfgFile::from_bytes(vec![0u8; CFG_MIN_BYTES], episode::JILL1.jn_ext)
            .expect("zero CFG should parse");
        let intro_jn = JnFile::from_bytes(vec![0u8; JN_MIN_BYTES]).expect("zero JN should parse");
        AssetCache {
            dma,
            sha,
            vcl,
            cfg,
            intro_jn,
            jn_ext: episode::JILL1.jn_ext,
            macros: Vec::new(),
        }
    }

    /// Creates a [`GameOrchestrator`] from a synthetic cache and a custom handler.
    ///
    /// Bypasses `DataDirectory` asset loading so the orchestrator tick/transition
    /// logic can be tested without real game files.
    fn orchestrator_with_handler(handler: Box<dyn ScreenHandler>) -> GameOrchestrator {
        GameOrchestrator {
            cache: synthetic_cache(),
            state: RuntimeState::new(),
            handler,
            data_dir: DataDirectory::new(std::env::temp_dir()),
            episode: &episode::JILL1,
            map_jn_bytes: None,
            dos_engine: crate::screens::dos_play::enabled(),
            cga_display: false,
            view: (false, false, jill_core::ZoomScale::default()),
            level_jn_bytes: None,
            level_jn_file: None,
            level_jn_number: None,
            dispatcher: jill_core::MessageDispatcher::new(),
            last_commands: Vec::new(),
            level_entry_state: None,
            quitting: false,
            sound_events: Vec::new(),
            suppress_input_until_release: false,
            saves: test_save_store(),
        }
    }

    /// Builds a [`SaveStore`] rooted at a unique temp directory with no original
    /// config (defaults), so orchestrator tests exercise save/high-score paths
    /// without touching the per-user data directory.
    fn test_save_store() -> SaveStore {
        use crate::saves::RuntimeDir;
        use std::sync::Once;
        use std::time::{SystemTime, UNIX_EPOCH};

        // All per-test runtime dirs live under one base that is wiped once at
        // the start of each test-process run, so temp state never accumulates
        // across runs while parallel tests still get isolated unique subdirs.
        static CLEAN_BASE: Once = Once::new();
        let base = std::env::temp_dir().join("jill-orch-tests");
        CLEAN_BASE.call_once(|| {
            let _ = std::fs::remove_dir_all(&base);
        });
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = base.join(format!("{}-{nanos}", std::process::id()));
        SaveStore::open_with_runtime(
            RuntimeDir::with_root(root),
            &DataDirectory::new(std::env::temp_dir()),
            &episode::JILL1,
        )
        .expect("open save store with defaults")
    }

    /// Synthetic screen handler that returns a fixed [`ScreenTransition`] on the
    /// first tick and `None` on all subsequent ticks.
    struct OneShotTransitionHandler {
        /// Transition returned on the first tick; consumed via `take`.
        transition: Option<ScreenTransition>,
        /// Render command included in every tick result to distinguish this
        /// handler's output from the swapped-in handler's output.
        marker_command: RenderCommand,
    }

    impl OneShotTransitionHandler {
        /// Creates a handler that fires `transition` on first tick.
        fn new(transition: ScreenTransition) -> Self {
            Self {
                transition: Some(transition),
                marker_command: RenderCommand::Clear { color: 42 },
            }
        }
    }

    impl ScreenHandler for OneShotTransitionHandler {
        /// Returns a marker render command and fires the transition once.
        fn tick(&mut self, _input: &ActiveInput, _state: &mut RuntimeState) -> TickResult {
            TickResult {
                commands: vec![self.marker_command.clone()],
                transition: self.transition.take(),
                sound_events: Vec::new(),
            }
        }
    }

    /// Synthetic handler that records, per tick, whether the input it received
    /// was empty.  Used to verify the post-transition input-suppression guard.
    struct InputRecordingHandler {
        /// One `is_empty()` flag appended per tick.
        seen_empty: std::sync::Arc<std::sync::Mutex<Vec<bool>>>,
    }

    impl ScreenHandler for InputRecordingHandler {
        fn tick(&mut self, input: &ActiveInput, _state: &mut RuntimeState) -> TickResult {
            self.seen_empty.lock().unwrap().push(input.is_empty());
            TickResult::empty()
        }
    }

    /// Synthetic handler that emits a fixed [`SoundEvent`] every tick.
    struct SoundEmittingHandler {
        /// Sound emitted in each tick's `TickResult`.
        event: SoundEvent,
    }

    impl ScreenHandler for SoundEmittingHandler {
        fn tick(&mut self, _input: &ActiveInput, _state: &mut RuntimeState) -> TickResult {
            TickResult {
                commands: Vec::new(),
                transition: None,
                sound_events: vec![self.event],
            }
        }
    }

    /// Unit under test: the orchestrator surfaces the active handler's sound
    /// events via `take_sound_events`, which drains the buffer.
    #[test]
    fn tick_surfaces_handler_sound_events_via_take() {
        let handler = Box::new(SoundEmittingHandler {
            event: SoundEvent::PlayerJump,
        });
        let mut orchestrator = orchestrator_with_handler(handler);

        orchestrator.tick(&ActiveInput::new());

        assert_eq!(
            orchestrator.take_sound_events(),
            vec![SoundEvent::PlayerJump],
            "tick must surface the handler's emitted sound events"
        );
        assert!(
            orchestrator.take_sound_events().is_empty(),
            "take_sound_events must drain the buffer"
        );
    }

    /// Unit under test: after the suppression guard is armed, the orchestrator
    /// passes empty input to the handler while a key stays held, and resumes
    /// passing real input only once the key is released. This is what stops a
    /// confirm key held across a menu transition from immediately driving the
    /// new screen.
    #[test]
    fn held_input_is_suppressed_until_release_after_a_menu_transition() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let handler = Box::new(InputRecordingHandler {
            seen_empty: seen.clone(),
        });
        let mut orchestrator = orchestrator_with_handler(handler);
        // Simulate the guard a menu transition would have armed.
        orchestrator.suppress_input_until_release = true;

        let mut held = ActiveInput::new();
        held.insert(InputCommand::ThrowItem);

        // Key still held: the handler must see empty input, guard stays armed.
        orchestrator.tick(&held);
        assert!(
            orchestrator.suppress_input_until_release,
            "guard stays armed while a key is held"
        );

        // Key released: the guard disarms this tick.
        orchestrator.tick(&ActiveInput::new());
        assert!(
            !orchestrator.suppress_input_until_release,
            "guard disarms once all keys are released"
        );

        // Fresh press after release flows through to the handler.
        orchestrator.tick(&held);

        assert_eq!(
            seen.lock().unwrap().as_slice(),
            &[true, true, false],
            "handler sees empty while suppressed and on the release tick, then the real (non-empty) input"
        );
    }

    /// Unit under test: a transition to the start menu arms the input
    /// suppression guard, so a confirm key held from the previous screen
    /// cannot bleed into the new menu.
    #[test]
    fn menu_transition_arms_input_suppression_guard() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);
        assert!(!orchestrator.suppress_input_until_release);

        // A key held when the menu transition fires is what must be guarded.
        let mut held = ActiveInput::new();
        held.insert(InputCommand::ThrowItem);
        orchestrator.tick(&held);

        assert!(
            orchestrator.suppress_input_until_release,
            "transitioning to the start menu with a key held must arm the suppression guard"
        );
    }

    /// Unit under test: a menu transition produced with no keys held does NOT
    /// arm the guard, so a screen that auto-advances on its timer (e.g. the
    /// intro) does not swallow the user's first fresh key press afterward.
    #[test]
    fn menu_transition_with_no_keys_held_does_not_arm_guard() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);

        orchestrator.tick(&ActiveInput::new());

        assert!(
            !orchestrator.suppress_input_until_release,
            "a transition with empty input has nothing to suppress"
        );
    }

    /// Unit under test: a transition to a gameplay screen does NOT arm the
    /// guard, so a movement key held through a level-change door keeps the
    /// player moving (matching the original).
    #[test]
    fn gameplay_transition_does_not_arm_input_suppression_guard() {
        let handler = Box::new(OneShotTransitionHandler::new(
            ScreenTransition::RestartLevel,
        ));
        let mut orchestrator = orchestrator_with_handler(handler);
        // RestartLevel with no cached level bytes and lives intact falls back to
        // the start menu, which would arm the guard; give it a life budget and
        // cached bytes so it restarts a level instead.
        orchestrator.state.lives = 3;
        seed_level_cache(&mut orchestrator, "1.JN1", 1);

        // A movement key is held across the transition; it must still carry.
        let mut held = ActiveInput::new();
        held.insert(InputCommand::MoveRight);
        orchestrator.tick(&held);

        assert!(
            !orchestrator.suppress_input_until_release,
            "a gameplay (RestartLevel) transition must not suppress held movement keys"
        );
    }

    /// Unit under test: `GameOrchestrator::tick` and `apply_transition`.
    ///
    /// Preconditions: a synthetic `OneShotTransitionHandler` that returns
    /// `ScreenTransition::StartMenu` on its first tick is installed in the
    /// orchestrator.
    ///
    /// Invariants asserted: the first tick includes the handler's marker render
    /// command alongside the prepended status bar commands; the second tick contains
    /// only the status bar commands (no marker), confirming that `apply_transition`
    /// replaced the handler with `StartMenuScreen`.
    #[test]
    fn tick_swaps_handler_on_screen_transition() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);

        let input: ActiveInput = Default::default();

        let first = orchestrator.tick(&input);
        assert!(
            first.contains(&RenderCommand::Clear { color: 42 }),
            "marker command must appear in first tick alongside status bar commands"
        );
        assert!(!orchestrator.is_quitting());

        let second = orchestrator.tick(&input);
        assert!(
            !second.contains(&RenderCommand::Clear { color: 42 }),
            "marker command must not appear after handler swap to StartMenuScreen"
        );
        assert!(
            !second.is_empty(),
            "second tick must include status bar commands even after handler swap"
        );
    }

    /// Unit under test: `GameOrchestrator::tick` with `ScreenTransition::Quit`.
    ///
    /// Preconditions: a synthetic `OneShotTransitionHandler` that returns
    /// `ScreenTransition::Quit` on its first tick is installed.
    ///
    /// Invariants asserted: after the tick processes the quit transition,
    /// `is_quitting()` returns `true`.
    #[test]
    fn tick_sets_quitting_on_quit_transition() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Quit));
        let mut orchestrator = orchestrator_with_handler(handler);

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);
        assert!(orchestrator.is_quitting());
    }

    /// Unit under test: `apply_transition` on `ScreenTransition::Map` uses
    /// preserved bytes from [`GameOrchestrator::map_jn_bytes`] instead of
    /// reaching to disk, mirroring `putCurrentLevelInFileMemory` semantics.
    ///
    /// Preconditions: the orchestrator is seeded with synthetic zero MAP.JN1
    /// bytes in `self.map_jn_bytes`; its `data_dir` points at a temp directory
    /// that does **not** contain `MAP.JN1`.  A `OneShotTransitionHandler`
    /// returns `ScreenTransition::Map` on its first tick.
    ///
    /// Invariants asserted: after the tick, the new handler is a `MapScreen`
    /// (its `map_jn_bytes` returns the same bytes the orchestrator was seeded
    /// with).  Reaching to disk would fail because the temp dir has no
    /// `MAP.JN1`, so the only way this assertion passes is via the in-memory
    /// path.
    #[test]
    fn map_transition_reuses_preserved_bytes_without_disk_read() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Map));
        let mut orchestrator = orchestrator_with_handler(handler);
        let synthetic_map = vec![0u8; JN_MIN_BYTES];
        orchestrator.map_jn_bytes = Some(synthetic_map.clone());

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);

        assert_eq!(
            orchestrator.handler.map_jn_bytes(),
            Some(synthetic_map),
            "MapScreen must be constructed from preserved bytes, not the (empty) disk dir"
        );
    }

    /// Unit under test: `apply_transition` does not overwrite preserved
    /// [`GameOrchestrator::map_jn_bytes`] with `None` when the outgoing
    /// handler does not own a JN file.
    ///
    /// Preconditions: the orchestrator is seeded with synthetic map bytes and
    /// runs a `OneShotTransitionHandler` (returns `None` from `map_jn_bytes`)
    /// that transitions to `Story` (a JN-less screen that, unlike `StartMenu`,
    /// does not reset the run).
    ///
    /// Invariants asserted: `self.map_jn_bytes` is still `Some(synthetic)`
    /// after the transition.
    #[test]
    fn transition_does_not_drop_preserved_bytes_for_jn_less_handlers() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Story));
        let mut orchestrator = orchestrator_with_handler(handler);
        let synthetic_map = vec![0u8; JN_MIN_BYTES];
        orchestrator.map_jn_bytes = Some(synthetic_map.clone());

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);

        assert_eq!(orchestrator.map_jn_bytes, Some(synthetic_map));
    }

    /// Unit under test: a transition to the start menu abandons the run -
    /// resetting the runtime state (inventory, score) and clearing the cached
    /// level/map bytes - so the next game starts fresh.
    ///
    /// Regression: leaving a level to the main menu kept the inventory, letting
    /// the player re-collect the same pickups on the next run.
    #[test]
    fn start_menu_transition_resets_runtime_state_and_caches() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);
        // Simulate a game in progress: stale inventory, score, and cached bytes.
        orchestrator.state.inventory.push(InventoryObject::Gem);
        orchestrator.state.score = 1234;
        orchestrator.map_jn_bytes = Some(vec![0u8; JN_MIN_BYTES]);
        seed_level_cache(&mut orchestrator, "1.JN1", 1);

        orchestrator.tick(&ActiveInput::default());

        assert_eq!(
            orchestrator.state.score, 0,
            "score must reset on return to the main menu"
        );
        assert_eq!(
            orchestrator.state.inventory,
            RuntimeState::new().inventory,
            "inventory must reset to the fresh-game default"
        );
        assert!(
            orchestrator.map_jn_bytes.is_none()
                && orchestrator.level_jn_bytes.is_none()
                && orchestrator.level_jn_file.is_none()
                && orchestrator.level_jn_number.is_none()
                && orchestrator.level_entry_state.is_none(),
            "all cached level/map state must clear so the next game starts fresh"
        );
    }

    /// Test helper: seeds the orchestrator with an in-memory level file so a
    /// subsequent `ScreenTransition::Level` reuses the bytes instead of
    /// reaching to disk.
    fn seed_level_cache(orchestrator: &mut GameOrchestrator, file: &str, number: i32) {
        let bytes = vec![0u8; JN_MIN_BYTES];
        orchestrator.level_jn_bytes = Some(bytes);
        orchestrator.level_jn_file = Some(file.to_string());
        orchestrator.level_jn_number = Some(number);
    }

    /// Drives the orchestrator past the level message-box countdown so any
    /// pending transition fires.
    fn drive_message_box_countdown(orchestrator: &mut GameOrchestrator) {
        let input: ActiveInput = Default::default();
        for _ in 0..jill_core::layout::LEVEL_MESSAGE_TICKS {
            orchestrator.tick(&input);
        }
    }

    /// Unit under test: `apply_transition` on `ScreenTransition::Level` uses
    /// preserved bytes from [`GameOrchestrator::level_jn_bytes`] and registers
    /// the resulting [`LevelScreen`] as the active handler.
    ///
    /// Preconditions: the orchestrator is seeded with synthetic level bytes
    /// for `"JN1L01.JN1"`; a `OneShotTransitionHandler` returns
    /// `ScreenTransition::Level { file: "JN1L01.JN1", number: 1 }` on its
    /// first tick.
    ///
    /// Invariants asserted: the transition payload uses lower-case
    /// `"jn1l01.jn1"` while the orchestrator cache holds the upper-case
    /// `"JN1L01.JN1"`; after the tick, the active handler still reports the
    /// seeded level bytes, confirming the cache match is ASCII
    /// case-insensitive (matching `resolve_path_case_insensitive`).
    #[test]
    fn level_transition_cache_match_is_case_insensitive() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
            file: String::from("jn1l01.jn1"),
            number: 1,
        }));
        let mut orchestrator = orchestrator_with_handler(handler);
        seed_level_cache(&mut orchestrator, "JN1L01.JN1", 1);
        let expected_bytes = orchestrator.level_jn_bytes.clone();

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);

        assert_eq!(
            orchestrator.handler.level_jn_bytes(),
            expected_bytes,
            "case-insensitive cache match must reuse seeded bytes without touching disk"
        );
    }

    /// Unit under test: [`GameOrchestrator::save_to_slot`] +
    /// [`GameOrchestrator::restore_from_slot`].
    ///
    /// Preconditions: the orchestrator enters a level (so the active handler is
    /// a real `LevelScreen`); the runtime state then carries a health, score,
    /// and inventory.
    ///
    /// Invariants asserted: after saving, clobbering the state, and restoring,
    /// the runtime state (health/score/inventory/level) is recovered from the
    /// saved level snapshot and the active level is reconstructed.
    #[test]
    fn save_then_restore_round_trips_runtime_state() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
            file: String::from("1.JN1"),
            number: 1,
        }));
        let mut orchestrator = orchestrator_with_handler(handler);
        seed_level_cache(&mut orchestrator, "1.JN1", 1);
        // A cached map snapshot stands in for the SAVEM half.
        orchestrator.map_jn_bytes = Some(vec![0u8; JN_MIN_BYTES]);

        // Enter the level so the active handler is a `LevelScreen`.
        orchestrator.tick(&ActiveInput::default());

        orchestrator.state.health = 4;
        orchestrator.state.score = 1234;
        orchestrator.state.inventory = vec![InventoryObject::Jill, InventoryObject::Gem];
        orchestrator.save_to_slot(0, "HERO").expect("save succeeds");

        // Clobber the live state, then restore it from the slot.
        orchestrator.state.health = 99;
        orchestrator.state.score = 0;
        orchestrator.state.inventory.clear();
        orchestrator.restore_from_slot(0).expect("restore succeeds");

        assert_eq!(orchestrator.state.health, 4);
        assert_eq!(orchestrator.state.score, 1234);
        assert_eq!(
            orchestrator.state.inventory,
            vec![InventoryObject::Jill, InventoryObject::Gem]
        );
        assert_eq!(orchestrator.state.level, 1);
        assert_eq!(orchestrator.level_jn_number, Some(1));
    }

    /// Unit under test: [`GameOrchestrator::restore_from_slot`] is transactional.
    ///
    /// Preconditions: a slot holds a save whose level bytes do not parse as a
    /// JN file; the orchestrator carries some runtime state.
    ///
    /// Invariant asserted: the restore returns [`SaveError::Parse`] and leaves
    /// the runtime state untouched (no partial mutation of `self`).
    #[test]
    fn restore_from_corrupt_slot_leaves_game_intact() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);
        orchestrator.state.health = 7;
        orchestrator.state.score = 555;
        orchestrator
            .saves
            .save_game(1, "BAD", b"not a jn map", b"not a jn level")
            .expect("writing a (garbage) save succeeds");

        let result = orchestrator.restore_from_slot(1);

        assert!(matches!(result, Err(SaveError::Parse(_))));
        assert_eq!(orchestrator.state.health, 7, "state must be untouched");
        assert_eq!(orchestrator.state.score, 555, "state must be untouched");
    }

    /// Invariants asserted: after the tick, the active handler's
    /// `level_jn_bytes` matches the seeded bytes, confirming the in-memory
    /// path was taken without touching disk.
    #[test]
    fn level_transition_reuses_preserved_bytes_without_disk_read() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
            file: String::from("JN1L01.JN1"),
            number: 1,
        }));
        let mut orchestrator = orchestrator_with_handler(handler);
        seed_level_cache(&mut orchestrator, "JN1L01.JN1", 1);
        let expected_bytes = orchestrator.level_jn_bytes.clone();

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);

        assert_eq!(
            orchestrator.handler.level_jn_bytes(),
            expected_bytes,
            "LevelScreen must be constructed from preserved bytes, not the (empty) disk dir"
        );
    }

    /// Unit under test: `MessageDispatcher::send(CheckpointChangeLevel, â€¦)`
    /// triggers a [`LevelScreen`] swap inside the orchestrator after exactly
    /// `LEVEL_MESSAGE_TICKS` further ticks.
    ///
    /// Preconditions: orchestrator runs a `LevelScreen` for `"JN1L01.JN1"`
    /// (level 1); a second synthetic level file `"JN1L02.JN1"` is preloaded
    /// into the level byte cache so the level transition can avoid disk.
    ///
    /// Invariants asserted: the active handler reports level number 2 after
    /// the countdown.
    #[test]
    fn dispatcher_change_level_transitions_after_message_ticks() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
            file: String::from("JN1L01.JN1"),
            number: 1,
        }));
        let mut orchestrator = orchestrator_with_handler(handler);
        seed_level_cache(&mut orchestrator, "JN1L01.JN1", 1);

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);

        // Replace cached bytes with a second synthetic level so the
        // dispatched transition can resolve in-memory.
        let level_two_bytes = vec![0u8; JN_MIN_BYTES];
        orchestrator.level_jn_bytes = Some(level_two_bytes);
        orchestrator.level_jn_file = Some(String::from("JN1L02.JN1"));
        orchestrator.level_jn_number = Some(2);

        orchestrator.dispatcher_mut().send(
            jill_core::MessageType::CheckpointChangeLevel,
            jill_core::MessagePayload::ChangeLevel(jill_core::ChangeLevelPayload {
                level_file: String::from("JN1L02.JN1"),
                level_number: 2,
            }),
        );

        drive_message_box_countdown(&mut orchestrator);

        assert_eq!(orchestrator.level_jn_number, Some(2));
    }

    /// Unit under test: `MessageDispatcher::send(CheckpointChangeLevelPrevious, â€¦)`
    /// swaps the active `LevelScreen` back to a `MapScreen` after the level
    /// message-box countdown.
    ///
    /// Preconditions: orchestrator runs a `LevelScreen` for `"JN1L01.JN1"`;
    /// the world-map byte cache is seeded with synthetic MAP.JN1 bytes.
    ///
    /// Invariants asserted: after the countdown, the active handler's
    /// `map_jn_bytes` reports the seeded MAP.JN1 bytes, confirming a swap to
    /// `MapScreen`.
    #[test]
    fn dispatcher_previous_returns_to_map_screen() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
            file: String::from("JN1L01.JN1"),
            number: 1,
        }));
        let mut orchestrator = orchestrator_with_handler(handler);
        seed_level_cache(&mut orchestrator, "JN1L01.JN1", 1);
        let synthetic_map = vec![0u8; JN_MIN_BYTES];
        orchestrator.map_jn_bytes = Some(synthetic_map.clone());

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);

        orchestrator.dispatcher_mut().send(
            jill_core::MessageType::CheckpointChangeLevelPrevious,
            jill_core::MessagePayload::None,
        );

        drive_message_box_countdown(&mut orchestrator);

        assert_eq!(orchestrator.handler.map_jn_bytes(), Some(synthetic_map));
    }

    /// Unit under test: `MessageDispatcher::send(DieRestartLevel, â€¦)` builds
    /// a fresh `LevelScreen` from the in-memory level bytes, leaving the
    /// cached `level_jn_file` and `level_jn_number` unchanged.
    ///
    /// Preconditions: orchestrator runs a `LevelScreen` for `"JN1L01.JN1"`;
    /// the level byte cache holds the bytes used to construct it.
    ///
    /// Invariants asserted: after the countdown, the cached level number is
    /// unchanged (still `1`) and the active handler's `level_jn_bytes`
    /// matches the cached bytes, confirming a restart-from-memory path.
    #[test]
    fn dispatcher_die_restart_reloads_level_from_memory() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
            file: String::from("JN1L01.JN1"),
            number: 1,
        }));
        let mut orchestrator = orchestrator_with_handler(handler);
        seed_level_cache(&mut orchestrator, "JN1L01.JN1", 1);
        let cached_bytes = orchestrator.level_jn_bytes.clone();

        let input: ActiveInput = Default::default();
        orchestrator.tick(&input);

        orchestrator.dispatcher_mut().send(
            jill_core::MessageType::DieRestartLevel,
            jill_core::MessagePayload::None,
        );

        drive_message_box_countdown(&mut orchestrator);

        assert_eq!(orchestrator.level_jn_number, Some(1));
        assert_eq!(orchestrator.handler.level_jn_bytes(), cached_bytes);
    }

    /// Unit under test: a death with the last life spent triggers game over -
    /// the final score is recorded in the high-score table, the runtime state
    /// resets, and play returns to the start menu.
    ///
    /// Preconditions: the orchestrator has entered a level (so restart has
    /// cached bytes and an entry-state snapshot) and carries a score; the
    /// runtime starts with three lives.
    #[test]
    fn game_over_after_lives_exhausted_records_score_and_resets() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::Level {
            file: String::from("1.JN1"),
            number: 1,
        }));
        let mut orchestrator = orchestrator_with_handler(handler);
        seed_level_cache(&mut orchestrator, "1.JN1", 1);
        orchestrator.tick(&ActiveInput::default());
        orchestrator.state.score = 500;

        // Three deaths exhaust the three starting lives (3 -> 2 -> 1 -> 0); the
        // third is game over, which (with a qualifying score) opens the
        // high-score name-entry screen.
        for _ in 0..3 {
            orchestrator.dispatcher_mut().send(
                jill_core::MessageType::DieRestartLevel,
                jill_core::MessagePayload::None,
            );
            drive_message_box_countdown(&mut orchestrator);
        }

        // The run is not recorded or reset yet - the entry screen is up.
        assert_eq!(
            orchestrator.state.score, 500,
            "score held during name entry"
        );

        // Confirm the (default) name: release to reset the debounce, then press
        // the throw key to record the high score and return to a fresh game.
        orchestrator.tick(&ActiveInput::default());
        let mut confirm = ActiveInput::new();
        confirm.insert(InputCommand::ThrowItem);
        orchestrator.tick(&confirm);

        assert_eq!(
            orchestrator.high_scores()[0].score(),
            500,
            "final score must be recorded in the high-score table"
        );
        assert_eq!(orchestrator.state.lives, 3, "runtime state must reset");
        assert_eq!(orchestrator.state.score, 0, "runtime state must reset");
        assert!(
            orchestrator.level_jn_number.is_none(),
            "level caches must clear on game over"
        );
    }

    /// Unit under test: [`GameOrchestrator::save_to_slot`] reports
    /// [`SaveError::NothingToSave`] before any level has been entered.
    ///
    /// Preconditions: a fresh orchestrator on the start menu, with no cached
    /// map or level JN bytes.
    #[test]
    fn save_to_slot_without_a_level_reports_nothing_to_save() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);

        assert!(matches!(
            orchestrator.save_to_slot(0, "ME"),
            Err(SaveError::NothingToSave)
        ));
    }

    /// Unit under test: [`GameOrchestrator::save_to_slot`] requires an active
    /// game screen producing a live snapshot.
    ///
    /// Preconditions: the active handler is the start menu (no live snapshot),
    /// even though cached map and level bytes are present from prior play.
    ///
    /// Invariant asserted: the save is refused with
    /// [`SaveError::NothingToSave`] rather than persisting stale cached bytes -
    /// the player can only save from inside a level or the world map.
    #[test]
    fn save_to_slot_requires_an_active_game_screen() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);
        orchestrator.map_jn_bytes = Some(vec![1u8; 8]);
        orchestrator.level_jn_bytes = Some(vec![2u8; 8]);

        assert!(matches!(
            orchestrator.save_to_slot(2, "HERO"),
            Err(SaveError::NothingToSave)
        ));
    }

    /// Unit under test: [`GameOrchestrator::record_high_score`] writes through
    /// to the runtime config and surfaces via [`GameOrchestrator::high_scores`].
    #[test]
    fn record_high_score_updates_table() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);

        orchestrator
            .record_high_score("ACE", 4242)
            .expect("record succeeds");

        assert_eq!(orchestrator.high_scores()[0].name(), "ACE");
        assert_eq!(orchestrator.high_scores()[0].score(), 4242);
    }

    /// Unit under test: `noise_enabled` reflects the runtime NOISE toggle, which
    /// the host uses to mute the audio backend.
    #[test]
    fn noise_enabled_reflects_runtime_state() {
        let handler = Box::new(OneShotTransitionHandler::new(ScreenTransition::StartMenu));
        let mut orchestrator = orchestrator_with_handler(handler);

        assert!(orchestrator.noise_enabled(), "noise defaults on");
        orchestrator.state.noise_enabled = false;
        assert!(!orchestrator.noise_enabled());
    }

    /// Resolves the episode-1 data directory from `JILL_DATA_DIR` or the
    /// workspace default, returning `None` (so the test self-skips) when absent.
    fn real_data_dir() -> Option<std::path::PathBuf> {
        if let Some(path) = std::env::var_os("JILL_DATA_DIR") {
            return Some(std::path::PathBuf::from(path));
        }
        let default = std::path::Path::new(env!("CARGO_WORKSPACE_DIR")).join("data/original/JILL1");
        default.is_dir().then_some(default)
    }

    /// Opens a real-data playtest without reusing the player's runtime directory.
    fn episode_playtest(data: &std::path::Path) -> GameOrchestrator {
        let root = test_save_store().dir_path().to_path_buf();
        GameOrchestrator::with_runtime(
            DataDirectory::new(data),
            &episode::JILL1,
            super::RuntimeDir::with_root(root),
        )
        .expect("start isolated episode playtest")
    }

    /// QA helper, not a check: restores JN1SAVE(M).`JILL_QA_SLOT` from `JILL_QA_SLOT_DIR` and writes the first frames as PPM there.
    #[test]
    fn qa_dump_restored_slot_frames() {
        let (Some(dir), Some(slot), Some(data)) = (std::env::var_os("JILL_QA_SLOT_DIR"), std::env::var("JILL_QA_SLOT").ok(), real_data_dir()) else { return };
        let dir = std::path::PathBuf::from(dir);
        let mut orch = episode_playtest(&data);
        let map = std::fs::read(dir.join(format!("JN1SAVEM.{slot}"))).unwrap();
        let level = std::fs::read(dir.join(format!("JN1SAVE.{slot}"))).unwrap();
        orch.saves.save_game(1, "qa", &map, &level).unwrap();
        orch.dos_engine = true;
        orch.set_view(true, false);
        orch.restore_from_slot(1).unwrap();
        let live = JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap()).unwrap();
        for (i, o) in live.objects().iter().enumerate() {
            println!("obj {i} type {} at ({}, {}) state {}", o.object_type(), o.x(), o.y(), o.state());
        }
        for t in 0..6 {
            let frame = if t == 0 { orch.last_commands().to_vec() } else { orch.tick(&ActiveInput::new()) };
            let rgba = jill_render::render_rgba_headless(&frame, &orch.cache.sha, &jill_core::Palette::jill_vga());
            let mut ppm = b"P6 320 200 255\n".to_vec();
            ppm.extend(rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
            std::fs::write(dir.join(format!("slot{slot}-t{t}.ppm")), ppm).unwrap();
            if let Some(z) = orch.zoom_frame(1.0, false) {
                let (rgba, w, h) = jill_render::render_zoom_rgba_headless(&z, &orch.cache.sha, &jill_core::Palette::jill_vga());
                let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
                ppm.extend(rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
                std::fs::write(dir.join(format!("zoom{slot}-t{t}.ppm")), ppm).unwrap();
            }
        }
    }

    /// Returns the live player's position from the current screen's save representation.
    fn live_player(orch: &GameOrchestrator) -> (u16, u16) {
        let live = orch
            .handler
            .snapshot_jn_bytes(&orch.state)
            .expect("active gameplay screen");
        map_player_pos(Some(&live)).expect("active player")
    }

    #[test]
    fn shared_board_loads_the_new_stages_entrance_and_restarts_there() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        for (number, file, position) in [(1, "1.JN1", (112, 192)), (7, "1.jn1", (912, 928))] {
            orch.force_transition(ScreenTransition::Level {
                file: file.to_owned(),
                number,
            });
            assert_eq!(orch.state.level, number);
            assert_eq!(live_player(&orch), position, "stage {number}");
        }
        orch.force_transition(ScreenTransition::RestartLevel);
        assert_eq!(live_player(&orch), (912, 928));
    }

    #[test]
    fn stage_seven_legacy_save_preserves_the_waterfall_during_crossing_and_resave() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let mut board = orch.source_board("1.JN1").unwrap();
        let player = board
            .objects()
            .iter()
            .position(|obj| obj.object_type() == 0)
            .unwrap();
        board.object_mut(player).unwrap().set_position(1504, 752);
        board.set_save_data(7, 6, &[], 0);
        let map = orch.source_board("MAP.JN1").unwrap().to_bytes();
        // The old save writer replaced both sides of the waterfall with air.
        let waterfall = [(97, 48, 416), (98, 48, 419)];
        for (x, y, _) in waterfall {
            board.set_background_code(x, y, 0);
        }
        orch.saves
            .save_game(0, "WATERFALL", &map, &board.to_bytes())
            .unwrap();
        orch.restore_from_slot(0).unwrap();

        let right = ActiveInput::from([InputCommand::MoveRight]);
        let mut jump_cues = Vec::new();
        for tick in 0..30 {
            orch.tick(&right);
            if orch.take_sound_events().contains(&SoundEvent::PlayerJump) {
                jump_cues.push(tick);
            }
        }
        assert!(
            jump_cues.is_empty(),
            "walking off the ledge played jump cues on ticks {jump_cues:?}"
        );
        assert_eq!(live_player(&orch), (1600, 880));
        assert_eq!(orch.state.level, 7);
        assert_eq!(orch.state.health, 6);
        orch.save_to_slot(1, "CROSSED").unwrap();
        let (_, saved) = orch.saves.load_game(1).unwrap();
        let saved = JnFile::from_bytes(saved).unwrap();
        for (x, y, code) in waterfall {
            assert_eq!(saved.background().map_code(x, y), Some(code));
        }
        orch.tick(&ActiveInput::new());
        let jump_right = ActiveInput::from([InputCommand::Jump, InputCommand::MoveRight]);
        let mut deliberate_jump_cues = 0;
        for _ in 0..15 {
            orch.tick(&jump_right);
            deliberate_jump_cues += orch
                .take_sound_events()
                .into_iter()
                .filter(|cue| *cue == SoundEvent::PlayerJump)
                .count();
        }
        assert_eq!(deliberate_jump_cues, 1, "jumping off the vine plays one cue");
        let (x, y) = live_player(&orch);
        assert!(
            x == 1648 && (844..=860).contains(&y),
            "second vine at ({x}, {y})"
        );
        assert_eq!(orch.state.health, 6);
    }

    #[test]
    fn episode_one_world_map_gates_reach_their_own_stage_entrances() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let map = orch.source_board("MAP.JN1").expect("episode map");
        let player = map
            .objects()
            .iter()
            .position(|obj| obj.object_type() == 0)
            .unwrap();
        let entrances = [
            (1, (112, 192)),
            (2, (112, 928)),
            (3, (1936, 768)),
            (6, (128, 464)),
            (7, (912, 928)),
            (8, (704, 512)),
            (9, (992, 608)),
            (10, (960, 800)),
            (11, (64, 224)),
            (12, (784, 896)),
            (13, (1056, 944)),
            (14, (128, 512)),
            (20, (64, 928)),
        ];
        for (number, position) in entrances {
            let gate = map
                .objects()
                .iter()
                .find(|obj| obj.object_type() == 12 && i32::from(obj.counter()) == number)
                .expect("authored map gate");
            let mut before_gate = map.clone();
            before_gate
                .object_mut(player)
                .unwrap()
                .set_position(gate.x(), gate.y() - 16);
            orch.map_jn_bytes = Some(before_gate.to_bytes());
            orch.force_transition(ScreenTransition::Map);
            assert!(orch.handler.is_world_map(), "map before gate {number}");
            for _ in 0..(jill_core::layout::LEVEL_MESSAGE_TICKS + 10) {
                orch.tick(&ActiveInput::new());
                if orch.state.level == number {
                    break;
                }
            }
            assert_eq!(orch.state.level, number, "map gate {number}");
            assert_eq!(live_player(&orch), position, "map gate {number}");
        }
    }

    /// Unit under test: a thrown blade from the stage 8 entrance (board
    /// `6.JN1`), through the level loop: spawn, flight past the checkpoint
    /// marker, breaking grey blocks and the background edits.
    ///
    /// Invariant asserted: like DOS probe `blade8f` (a playtester's "8weapon" save,
    /// Jill stepped right to (704, 512)), the blade falls through the grey
    /// `BREAKWALL` blocks beside Jill and breaks exactly (46..=48, 34),
    /// (46..=47, 35) and (46..=47, 36), then is gone; thrown straight from
    /// the save's own spot (696, 512) it breaks (46..=48, 34), (46..=47, 35)
    /// and (46, 36) (probe `blade696`). Before the fix it was a
    /// knife-style boomerang that "hit" the checkpoint and vanished, and no
    /// block could break (reported from save slot 1).
    #[test]
    fn thrown_blade_breaks_the_stage_eight_grey_blocks_like_dos() {
        let Some(data) = real_data_dir() else { return };
        // Probe blade8f: a right tap first (Jill at 704); probe blade696:
        // the throw straight from the "8weapon" save (Jill at 696).
        let cases: [(u16, &[(usize, usize)]); 2] = [
            (704, &[(46, 34), (46, 35), (46, 36), (47, 34), (47, 35), (47, 36), (48, 34)]),
            (696, &[(46, 34), (46, 35), (46, 36), (47, 34), (47, 35), (48, 34)]),
        ];
        for (jill_x, expected) in cases {
            let mut orch = episode_playtest(&data);
            let map = orch.source_board("MAP.JN1").unwrap();
            let mut level = orch.source_board("6.JN1").unwrap();
            let player = level
                .objects()
                .iter()
                .position(|obj| obj.object_type() == 0)
                .unwrap();
            level.object_mut(player).unwrap().set_position(jill_x, 512);
            level.set_save_data(8, 4, &[8], 0);
            let before = level.background().map_codes().to_vec();
            orch.saves
                .save_game(0, "blade replay", &map.to_bytes(), &level.to_bytes())
                .unwrap();
            orch.restore_from_slot(0).unwrap();
            // The restored Jill already faces right.
            let mut throw = ActiveInput::new();
            throw.insert(jill_core::InputCommand::ThrowItem);
            orch.tick(&throw);
            assert!(orch.state.blade_in_flight, "the blade is thrown");
            for _ in 0..30 {
                orch.tick(&ActiveInput::new());
            }
            assert!(!orch.state.blade_in_flight, "the blade is gone");
            let live = orch.handler.snapshot_jn_bytes(&orch.state).unwrap();
            let after = jill_data::jn::JnFile::from_bytes(live).unwrap();
            let mut broken: Vec<(usize, usize)> = before
                .iter()
                .zip(after.background().map_codes())
                .enumerate()
                .filter(|(_, (a, b))| *a & 0x3FFF != *b & 0x3FFF)
                .map(|(i, _)| (i / 64, i % 64))
                .collect();
            broken.sort_unstable();
            assert_eq!(broken, expected, "thrown from x {jill_x}");
        }
    }

    /// Unit under test: a red-key door opening (`LockedDoorEntity`) and the
    /// save made after it.
    ///
    /// Invariants asserted: like DOS (probes reddoor2, reddoor3) the opened
    /// door cells take the background code on their left (350 here), the
    /// saved map keeps that code, and a restore of that save leaves the
    /// doorway open so Jill walks left through it. The port used to blank
    /// the cells but save the door codes, so the restored door was shut for
    /// good (its object and the key already gone).
    #[test]
    fn opened_door_stays_open_after_a_save_and_restore() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let map = orch.source_board("MAP.JN1").unwrap();
        let mut level = orch.source_board("2.JN1").unwrap();
        let player = level
            .objects()
            .iter()
            .position(|obj| obj.object_type() == 0)
            .unwrap();
        // On the door's trigger, carrying the red key.
        level.object_mut(player).unwrap().set_position(1728, 432);
        level.set_save_data(2, 8, &[1], 0);
        orch.saves
            .save_game(0, "door replay", &map.to_bytes(), &level.to_bytes())
            .unwrap();
        orch.restore_from_slot(0).unwrap();
        for _ in 0..5 {
            orch.tick(&ActiveInput::new());
        }
        assert!(
            !orch.state.inventory.contains(&jill_core::InventoryObject::RedKey),
            "the door takes the key"
        );
        let live = orch.handler.snapshot_jn_bytes(&orch.state).unwrap();
        let after = jill_data::jn::JnFile::from_bytes(live.clone()).unwrap();
        let code = |x, y| after.background().map_code(x, y).unwrap() & 0x3FFF;
        assert_eq!((code(107, 27), code(107, 28)), (350, 350));

        orch.saves.save_game(1, "door open", &map.to_bytes(), &live).unwrap();
        orch.restore_from_slot(1).unwrap();
        let mut left = ActiveInput::new();
        left.insert(jill_core::InputCommand::MoveLeft);
        for _ in 0..30 {
            orch.tick(&left);
        }
        let live = orch.handler.snapshot_jn_bytes(&orch.state).unwrap();
        let jill = jill_data::jn::JnFile::from_bytes(live).unwrap().objects()[player].clone();
        assert!(jill.x() < 1700, "Jill walks through the open doorway, x = {}", jill.x());
    }

    /// Unit under test: a locked door's touch trigger reached before the key
    /// (a playtester's "8doorlock" save, stage 8 door at (848, 608)).
    ///
    /// Invariants asserted: like DOS (probe `lockdoor8`: the trigger stays
    /// while the door is locked) the trigger survives the "locked" touch, and
    /// once Jill has the key, stepping back onto it opens the door. The port
    /// used to use the trigger up on the first touch, so the door never
    /// opened.
    #[test]
    fn locked_door_opens_when_jill_returns_with_the_key() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let map = orch.source_board("MAP.JN1").unwrap();
        let mut level = orch.source_board("6.JN1").unwrap();
        let player = level
            .objects()
            .iter()
            .position(|obj| obj.object_type() == 0)
            .unwrap();
        level.object_mut(player).unwrap().set_position(832, 608);
        level.set_save_data(8, 8, &[8], 0);
        orch.saves
            .save_game(0, "door replay", &map.to_bytes(), &level.to_bytes())
            .unwrap();
        orch.restore_from_slot(0).unwrap();
        let idle = ActiveInput::new();
        for _ in 0..5 {
            orch.tick(&idle);
        }
        let code = |orch: &GameOrchestrator| {
            let live = orch.handler.snapshot_jn_bytes(&orch.state).unwrap();
            jill_data::jn::JnFile::from_bytes(live).unwrap().background().map_code(53, 38).unwrap() & 0x3FFF
        };
        assert_eq!(code(&orch), 161, "locked without the key");
        orch.state.inventory.push(jill_core::InventoryObject::RedKey);
        let jump = ActiveInput::from([InputCommand::Jump]);
        for _ in 0..3 {
            orch.tick(&jump);
        }
        for _ in 0..40 {
            orch.tick(&idle);
        }
        assert_eq!(code(&orch), 0, "the door opens on the second visit");
        assert!(!orch.state.inventory.contains(&jill_core::InventoryObject::RedKey));
    }

    /// Unit under test: restoring a save made by an earlier build that had
    /// already used up the stage 8 door's trigger (a playtester's "8doorlock").
    ///
    /// Invariant asserted: the restore puts the authored trigger back, so
    /// Jill on it with the red key opens the door.
    #[test]
    fn save_that_lost_a_door_trigger_gets_it_back_on_restore() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let map = orch.source_board("MAP.JN1").unwrap();
        let mut level = orch.source_board("6.JN1").unwrap();
        let objects: Vec<_> = level
            .objects()
            .iter()
            .filter(|obj| !(obj.object_type() == 15 && obj.counter() == 1))
            .cloned()
            .collect();
        level.set_objects(objects);
        let player = level
            .objects()
            .iter()
            .position(|obj| obj.object_type() == 0)
            .unwrap();
        level.object_mut(player).unwrap().set_position(832, 608);
        level.set_save_data(8, 8, &[1, 8], 0);
        orch.saves
            .save_game(0, "old save", &map.to_bytes(), &level.to_bytes())
            .unwrap();
        orch.restore_from_slot(0).unwrap();
        for _ in 0..5 {
            orch.tick(&ActiveInput::new());
        }
        let live = orch.handler.snapshot_jn_bytes(&orch.state).unwrap();
        let after = jill_data::jn::JnFile::from_bytes(live).unwrap();
        assert_eq!(after.background().map_code(53, 38).unwrap() & 0x3FFF, 0, "the door opens");
    }

    /// Unit under test: a thrown knife's launch, turn and homing flight
    /// (`BulletEntity` whole-step moves), replayed from the stage 1 start.
    ///
    /// Invariant asserted: the knife's x track matches DOS probe `knife1`
    /// (Jill standing at (112, 192), facing right, one knife): out to 208 at
    /// 8 px a tick, held at 208 while the +8 step and the first homing step
    /// are blocked, 214 at the turn, then home along 213 ... 130 and caught
    /// on the next tick. The old pixel slide reached 214 two ticks early.
    #[test]
    fn knife_flight_matches_dos_from_the_stage_one_start() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let map = orch.source_board("MAP.JN1").unwrap();
        let mut level = orch.source_board("1.JN1").unwrap();
        let player = level
            .objects()
            .iter()
            .position(|obj| obj.object_type() == 0)
            .unwrap();
        level.object_mut(player).unwrap().set_position(112, 192);
        level.set_save_data(1, 8, &[2], 0);
        orch.saves
            .save_game(0, "knife replay", &map.to_bytes(), &level.to_bytes())
            .unwrap();
        orch.restore_from_slot(0).unwrap();
        let mut right = ActiveInput::new();
        right.insert(jill_core::InputCommand::MoveRight);
        orch.tick(&right);
        for _ in 0..3 {
            orch.tick(&ActiveInput::new());
        }
        let mut throw = ActiveInput::new();
        throw.insert(jill_core::InputCommand::ThrowItem);
        orch.tick(&throw);
        let mut xs = Vec::new();
        for _ in 0..40 {
            orch.tick(&ActiveInput::new());
            let live = orch.handler.snapshot_jn_bytes(&orch.state).unwrap();
            let jn = jill_data::jn::JnFile::from_bytes(live).unwrap();
            match jn.objects().iter().find(|o| o.object_type() == 36) {
                Some(knife) => xs.push(i32::from(knife.x())),
                None => break,
            }
        }
        let mut dos: Vec<i32> = (0..12).map(|n| 120 + 8 * n).collect();
        dos.extend([208, 208, 214, 214, 214, 214, 214, 214, 214]);
        dos.extend([213, 211, 208, 204, 199, 193, 186, 178, 170, 162, 154, 146, 138, 130]);
        assert_eq!(xs, dos);
    }

    /// Diagnostic sweep (opt-in): drops Jill onto every pickup of every
    /// configured episode's boards and prints each one still present after
    /// she has stood on it for three ticks.
    #[test]
    #[ignore = "diagnostic sweep; run with --ignored --nocapture"]
    fn zz_sweep_pickups() {
        let mut sets: Vec<(std::path::PathBuf, &'static jill_data::episode::Episode)> = Vec::new();
        if let Some(d) = real_data_dir() { sets.push((d, &episode::JILL1)); }
        for (var, ep) in [("JILL_TEST_EP2_DATA", &episode::JILL2), ("JILL_TEST_EP3_DATA", &episode::JILL3)] {
            if let Some(d) = std::env::var_os(var) { sets.push((d.into(), ep)); }
        }
        let (mut tried, mut stuck) = (0, 0);
        for (data, ep) in sets {
            let mut files: Vec<String> = std::fs::read_dir(&data).unwrap()
                .filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.to_ascii_uppercase().ends_with(&format!(".{}", ep.jn_ext))
                    && n.split('.').next().unwrap().chars().all(|c| c.is_ascii_digit()))
                .collect();
            files.sort();
            let root = test_save_store().dir_path().to_path_buf();
            let mut orch = GameOrchestrator::with_runtime(DataDirectory::new(&data), ep, super::RuntimeDir::with_root(root)).unwrap();
            for file in files {
                let Some(board) = orch.source_board(&file) else { continue };
                let Some(map) = orch.source_board(&format!("MAP.{}", ep.jn_ext)) else { continue };
                let number: u16 = file.split('.').next().unwrap().parse().unwrap_or(1);
                for (idx, item) in board.objects().iter().enumerate() {
                    let t = item.object_type();
                    if ![1u8, 2, 14, 27, 28, 33, 50].contains(&t) { continue; }
                    let (ix, iy, ih) = (item.x(), item.y(), item.height());
                    let mut level = board.clone();
                    let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
                    let jy = (iy + ih).saturating_sub(32);
                    level.object_mut(player).unwrap().set_position(ix, jy);
                    level.set_save_data(number, 8, &[], 0);
                    orch.saves.save_game(0, "sweep", &map.to_bytes(), &level.to_bytes()).unwrap();
                    if orch.restore_from_slot(0).is_err() { continue; }
                    tried += 1;
                    let mut left = true;
                    for _ in 0..3 {
                        orch.tick(&ActiveInput::new());
                        let Some(live) = orch.handler.snapshot_jn_bytes(&orch.state) else { left = false; break };
                        let jn = jill_data::jn::JnFile::from_bytes(live).unwrap();
                        left = jn.objects().iter().any(|o| o.object_type() == t && o.x() == ix && o.y() == iy && o.counter() == item.counter());
                        if !left { break; }
                    }
                    if left {
                        stuck += 1;
                        eprintln!("PICKUP {} {file} #{idx} type {t} counter {} at ({ix},{iy}) size {}x{ih} state {}", ep.jn_ext, item.counter(), item.width(), item.state());
                    }
                }
            }
        }
        eprintln!("PICKUPS tried={tried} stuck={stuck}");
    }

    /// Diagnostic sweep (opt-in): walks Jill, carrying a red key and a gem,
    /// into every locked door of every configured episode from both sides
    /// and prints each door still shut afterwards.
    #[test]
    #[ignore = "diagnostic sweep; run with --ignored --nocapture"]
    fn zz_sweep_doors() {
        let mut sets: Vec<(std::path::PathBuf, &'static jill_data::episode::Episode)> = Vec::new();
        if let Some(d) = real_data_dir() { sets.push((d, &episode::JILL1)); }
        for (var, ep) in [("JILL_TEST_EP2_DATA", &episode::JILL2), ("JILL_TEST_EP3_DATA", &episode::JILL3)] {
            if let Some(d) = std::env::var_os(var) { sets.push((d.into(), ep)); }
        }
        let (mut tried, mut shut) = (0, 0);
        for (data, ep) in sets {
            let mut files: Vec<String> = std::fs::read_dir(&data).unwrap()
                .filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.to_ascii_uppercase().ends_with(&format!(".{}", ep.jn_ext))
                    && n.split('.').next().unwrap().chars().all(|c| c.is_ascii_digit()))
                .collect();
            files.sort();
            let root = test_save_store().dir_path().to_path_buf();
            let mut orch = GameOrchestrator::with_runtime(DataDirectory::new(&data), ep, super::RuntimeDir::with_root(root)).unwrap();
            for file in files {
                let Some(board) = orch.source_board(&file) else { continue };
                let Some(map) = orch.source_board(&format!("MAP.{}", ep.jn_ext)) else { continue };
                let number: u16 = file.split('.').next().unwrap().parse().unwrap_or(1);
                for (idx, door) in board.objects().iter().enumerate() {
                    if door.object_type() != 24 { continue; }
                    let (dx, dy, dh) = (door.x(), door.y(), door.height());
                    let mut opened_any = false;
                    let mut notes = Vec::new();
                    let foot = (dy + dh).saturating_sub(32);
                    for (side, start_x, start_y, walk) in [("left", dx.saturating_sub(18), foot, jill_core::InputCommand::MoveRight), ("right", dx + door.width() + 2, foot, jill_core::InputCommand::MoveLeft), ("above", dx, dy.saturating_sub(48), jill_core::InputCommand::Duck)] {
                        let mut level = board.clone();
                        let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
                        level.object_mut(player).unwrap().set_position(start_x, start_y);
                        level.set_save_data(number, 8, &[1, 3], 0);
                        orch.saves.save_game(0, "sweep", &map.to_bytes(), &level.to_bytes()).unwrap();
                        if orch.restore_from_slot(0).is_err() { continue; }
                        tried += 1;
                        let mut input = ActiveInput::new();
                        input.insert(walk);
                        let mut open = false;
                        for _ in 0..20 {
                            orch.tick(&input);
                            let Some(live) = orch.handler.snapshot_jn_bytes(&orch.state) else { break };
                            let jn = jill_data::jn::JnFile::from_bytes(live).unwrap();
                            if !jn.objects().iter().any(|o| o.object_type() == 24 && o.x() == dx && o.y() == dy) { open = true; break; }
                        }
                        let jill = orch.handler.snapshot_jn_bytes(&orch.state).and_then(|b| map_player_pos(Some(&b)));
                        notes.push(format!("{side}:{open} jill={jill:?}"));
                        opened_any |= open;
                    }
                    if !opened_any {
                        shut += 1;
                        eprintln!("DOOR {} {file} #{idx} at ({dx},{dy}) {}x{dh} link {} {}", ep.jn_ext, door.width(), door.counter(), notes.join(" "));
                    }
                }
            }
        }
        eprintln!("DOORS tried={tried} shut={shut}");
    }

    /// Diagnostic sweep (opt-in): throws a knife and a blade both ways from
    /// every authored start and checkpoint of every episode whose data is
    /// configured, and prints each throw whose weapon vanished before its
    /// launch ended or whose knife never came back.
    #[test]
    #[ignore = "diagnostic sweep; run with --ignored --nocapture"]
    fn zz_sweep_weapon_throws() {
        let mut sets: Vec<(std::path::PathBuf, &'static jill_data::episode::Episode)> = Vec::new();
        if let Some(d) = real_data_dir() { sets.push((d, &episode::JILL1)); }
        for (var, ep) in [("JILL_TEST_EP2_DATA", &episode::JILL2), ("JILL_TEST_EP3_DATA", &episode::JILL3)] {
            if let Some(d) = std::env::var_os(var) { sets.push((d.into(), ep)); }
        }
        let mut problems = 0;
        let mut throws = 0;
        for (data, ep) in sets {
            let mut files: Vec<String> = std::fs::read_dir(&data).unwrap()
                .filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.to_ascii_uppercase().ends_with(&format!(".{}", ep.jn_ext))
                    && n.split('.').next().unwrap().chars().all(|c| c.is_ascii_digit()))
                .collect();
            files.sort();
            for file in files {
                let root = test_save_store().dir_path().to_path_buf();
                let mut orch = GameOrchestrator::with_runtime(DataDirectory::new(&data), ep, super::RuntimeDir::with_root(root)).unwrap();
                let Some(board) = orch.source_board(&file) else { continue };
                let Some(map) = orch.source_board(&format!("MAP.{}", ep.jn_ext)) else { continue };
                let number: u16 = file.split('.').next().unwrap().parse().unwrap_or(1);
                let mut starts: Vec<(u16, u16)> = board.objects().iter().filter(|o| o.object_type() == 0).map(|o| (o.x(), o.y())).take(1).collect();
                starts.extend(board.objects().iter().filter(|o| o.object_type() == 12).map(|o| (o.x(), o.y().saturating_sub(16))));
                if let Ok(extra) = std::env::var("JILL_SWEEP_EXTRA") { let (f, xy) = extra.split_once(':').unwrap(); if f == file { let (x, y) = xy.split_once(',').unwrap(); starts = vec![(x.parse().unwrap(), y.parse().unwrap())]; } else { starts.clear(); } }
                for (sx, sy) in starts {
                    for (weapon, inv) in [("knife", 2u16), ("blade", 8u16)] {
                        for dir in [None, Some(jill_core::InputCommand::MoveLeft), Some(jill_core::InputCommand::MoveRight)] {
                            let mut level = board.clone();
                            let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
                            level.object_mut(player).unwrap().set_position(sx, sy);
                            level.set_save_data(number, 8, &[inv], 0);
                            orch.saves.save_game(0, "sweep", &map.to_bytes(), &level.to_bytes()).unwrap();
                            if orch.restore_from_slot(0).is_err() { continue; }
                            if let Some(d) = dir { let mut i = ActiveInput::new(); i.insert(d); orch.tick(&i); }
                            for _ in 0..3 { orch.tick(&ActiveInput::new()); }
                            let knives_before = orch.state.inventory.iter().filter(|o| **o as u16 == 2).count();
                            let mut t = ActiveInput::new(); t.insert(jill_core::InputCommand::ThrowItem);
                            orch.tick(&t);
                            throws += 1;
                            let mut first_gone = None;
                            let mut seen = false;
                            let mut nearby = String::new();
                            for tick in 0..90 {
                                orch.tick(&ActiveInput::new());
                                if orch.state.level != i32::from(number) && orch.state.level != 0 { break; }
                                let Some(live) = orch.handler.snapshot_jn_bytes(&orch.state) else { break };
                                let jn = jill_data::jn::JnFile::from_bytes(live).unwrap();
                                let proj = jn.objects().iter().find(|o| o.object_type() == 36);
                                // The blade in flight leaves no saved object; the runtime flag tracks it.
                                let flying = if weapon == "knife" { proj.is_some() } else { orch.state.blade_in_flight };
                                if flying { seen = true; }
                                if let Some(p) = proj { if tick < 13 { nearby = jn.objects().iter().filter(|o| o.object_type() != 36 && o.object_type() != 0 && (i32::from(o.x()) - i32::from(p.x())).abs() < 40 && (i32::from(o.y()) - i32::from(p.y())).abs() < 40).map(|o| o.object_type().to_string()).collect::<Vec<_>>().join(","); } }
                                if !flying && first_gone.is_none() { first_gone = Some(tick); }
                                if std::env::var("JILL_SWEEP_TRACE").ok().as_deref() == Some(&format!("{file},{sx},{sy},{weapon}")) { let p = proj.map(|p| (p.x(), p.y(), p.x_speed(), p.y_speed())); let j = jn.objects().iter().find(|o| o.object_type() == 0).map(|o| (o.x(), o.y())); eprintln!("TRACE dir={dir:?} t{tick} proj={p:?} jill={j:?}"); }
                            }
                            let knives_after = orch.state.inventory.iter().filter(|o| **o as u16 == 2).count();
                            // DOS catches a blade as early as tick 11 (probe blade8), so only knives count as early.
                            let early = weapon == "knife" && matches!(first_gone, Some(t) if t < 12);
                            let lost = weapon == "knife" && knives_after < knives_before;
                            if !seen || early || lost {
                                problems += 1;
                                eprintln!("WEAPON {} {file} start=({sx},{sy}) {weapon} dir={dir:?} seen={seen} gone_at={first_gone:?} knives {knives_before}->{knives_after} near_types=[{nearby}]", ep.jn_ext);
                            }
                        }
                    }
                }
            }
        }
        eprintln!("SWEEP throws={throws} problems={problems}");
    }

    /// Replays the two rightward hops from the user's Level 1 save position.
    #[test]
    fn level_one_stepping_stones_from_slot_one() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let (map, level) = if let Some(fixture) = std::env::var_os("JILL_JUMP_FIXTURE") {
            let path = std::path::Path::new(&fixture).join("JN1");
            (
                std::fs::read(path.join("JN1SAVEM.0")).unwrap(),
                std::fs::read(path.join("JN1SAVE.0")).unwrap(),
            )
        } else {
            // Build the same starting ledge from authored data. The track's
            // checkpoint has already been consumed by the time Jill reaches it.
            let map = orch.source_board("MAP.JN1").unwrap();
            let mut level = orch.source_board("1.JN1").unwrap();
            let objects = level
                .objects()
                .iter()
                .filter(|obj| !(obj.object_type() == 12 && obj.counter() == 1))
                .cloned()
                .collect();
            level.set_objects(objects);
            let player = level
                .objects()
                .iter()
                .position(|obj| obj.object_type() == 0)
                .unwrap();
            level.object_mut(player).unwrap().set_position(488, 64);
            level.set_save_data(1, 4, &[], 0);
            (map.to_bytes(), level.to_bytes())
        };
        orch.saves
            .save_game(0, "jump replay", &map, &level)
            .unwrap();
        orch.restore_from_slot(0).unwrap();
        assert!(
            orch.music_track()
                .is_some_and(|track| track.eq_ignore_ascii_case("zeppelin.ddt"))
        );
        let idle = ActiveInput::new();
        orch.tick(&idle);
        assert_eq!(live_player(&orch), (488, 64));

        let mut vertically_recomposed_ticks = 0;
        for (right_ticks, landing_x) in [(14, 560), (11, 608)] {
            for tick in 0..32 {
                let before = live_player(&orch);
                let mut input = ActiveInput::new();
                if tick < right_ticks {
                    input.insert(InputCommand::MoveRight);
                    input.insert(InputCommand::Jump);
                }
                let canonical = orch.tick(&input);
                let after = live_player(&orch);
                if before.1.abs_diff(after.1) >= 4 && tick < right_ticks {
                    let player_y_on_grid = |commands: &[jill_core::RenderCommand]| {
                        use jill_core::RenderCommand::{Blit, FillRect};
                        use jill_core::layout::{BLOCK_SIZE_I, GAME_AREA_X, GAME_AREA_Y};
                        let world = commands.iter().skip_while(|cmd| {
                            !matches!(
                                cmd,
                                FillRect {
                                    x: GAME_AREA_X,
                                    y: GAME_AREA_Y,
                                    ..
                                }
                            )
                        });
                        let tile_y = world
                            .clone()
                            .find_map(|cmd| match cmd {
                                Blit { y, .. } => Some(*y),
                                _ => None,
                            })
                            .expect("first background tile");
                        let player_y = world
                            .filter_map(|cmd| match cmd {
                                Blit {
                                    tileset: 8,
                                    y,
                                    opaque: false,
                                    ..
                                } => Some(*y),
                                _ => None,
                            })
                            .last()
                            .expect("Jill's sprite");
                        (player_y - tile_y).rem_euclid(BLOCK_SIZE_I)
                    };
                    let classic_mid = orch
                        .intermediate_frame(0.5, 0)
                        .expect("jump must redraw Jill between ticks");
                    assert_eq!(orch.intermediate_frame(1.0, 0).unwrap(), canonical);
                    let expected =
                        ((f64::from(before.1) + f64::from(after.1)) / 2.0).round() as i32 % 16;
                    assert_eq!(player_y_on_grid(&classic_mid), expected);
                    assert_eq!(player_y_on_grid(&canonical), i32::from(after.1 % 16));
                    let wide_mid = orch.widescreen_frame(0.5, 0).unwrap();
                    let wide_end = orch.widescreen_frame(1.0, 0).unwrap();
                    assert_eq!(player_y_on_grid(&wide_mid), expected);
                    assert_eq!(player_y_on_grid(&wide_end), i32::from(after.1 % 16));
                    assert_eq!(live_player(&orch), after);
                    vertically_recomposed_ticks += 1;
                }
            }
            assert_eq!(live_player(&orch), (landing_x, 96));
        }
        assert!(vertically_recomposed_ticks > 10);
        println!(
            "Two Level 1 landings at x=560 and x=608, {vertically_recomposed_ticks} moving jump ticks checked"
        );
    }

    fn stage_replay(
        data: &std::path::Path,
        stage: u16,
        slot: usize,
        position: (u16, u16),
    ) -> GameOrchestrator {
        let mut orch = episode_playtest(data);
        let (map, level) = if let Some(fixture) = std::env::var_os("JILL_QA_SLOTS") {
            let path = std::path::Path::new(&fixture).join("JN1");
            let map = std::fs::read(path.join(format!("JN1SAVEM.{slot}"))).unwrap();
            let mut level = std::fs::read(path.join(format!("JN1SAVE.{slot}"))).unwrap();
            let mut board = JnFile::from_bytes(level.clone()).unwrap();
            assert_eq!(board.save_data().level(), stage);
            if map_player_pos(Some(&level)) != Some(position) {
                // Keep the player's copied progress, but start from the
                // exact side of the obstacle that this replay exercises.
                let player = board
                    .objects()
                    .iter()
                    .position(|obj| obj.object_type() == 0)
                    .unwrap();
                board
                    .object_mut(player)
                    .unwrap()
                    .set_position(position.0, position.1);
                level = board.to_bytes();
            }
            (map, level)
        } else {
            let map = orch.source_board("MAP.JN1").unwrap();
            let mut level = orch.source_board(&format!("{stage}.JN1")).unwrap();
            let player = level
                .objects()
                .iter()
                .position(|obj| obj.object_type() == 0)
                .unwrap();
            let player = level.object_mut(player).unwrap();
            player.set_position(position.0, position.1);
            player.set_state(0);
            level.set_save_data(stage, 4, &[], 0);
            (map.to_bytes(), level.to_bytes())
        };
        orch.saves
            .save_game(slot, "level 2 replay", &map, &level)
            .unwrap();
        orch.restore_from_slot(slot).unwrap();
        assert_eq!(live_player(&orch), position);
        orch
    }

    #[test]
    fn level_two_hive_in_slot_two_does_not_draw_a_second_jill() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = stage_replay(&data, 2, 1, (464, 928));
        let classic = orch.tick(&ActiveInput::new());
        let wide = orch.widescreen_frame(0.5, 0).unwrap();
        for frame in [classic, wide] {
            use jill_core::RenderCommand::Blit;
            assert_eq!(
                frame
                    .iter()
                    .filter(|cmd| matches!(cmd, Blit { tileset: 8, .. }))
                    .count(),
                1
            );
            assert!(frame.iter().any(|cmd| matches!(
                cmd,
                Blit {
                    tileset: 37,
                    tile: 0..=3,
                    ..
                }
            )));
        }
    }

    #[test]
    fn level_two_slot_three_grabs_and_climbs_the_vine_with_jump_and_right_held() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = stage_replay(&data, 2, 2, (1960, 928));
        let jump_to_vine = ActiveInput::from([
            InputCommand::MoveRight,
            InputCommand::Jump,
            InputCommand::Up,
        ]);
        for _ in 0..14 {
            orch.tick(&jump_to_vine);
        }
        let grabbed = live_player(&orch);
        assert_eq!(grabbed.0, 1968);
        assert!(grabbed.1 < 910);
        for _ in 0..12 {
            orch.tick(&ActiveInput::new());
        }
        assert_eq!(
            live_player(&orch),
            grabbed,
            "Jill must be able to hang without holding a key"
        );
        for _ in 0..28 {
            orch.tick(&ActiveInput::from([InputCommand::Up]));
        }
        let climbed = live_player(&orch);
        assert!(
            climbed.1 <= 832,
            "Jill did not climb to the branch: {climbed:?}"
        );
        assert!(
            orch.state
                .inventory
                .contains(&jill_core::InventoryObject::RedKey)
        );
        println!("Slot 3 vine grab {grabbed:?}, climbed to {climbed:?} and collected the red key");
    }

    #[test]
    fn level_three_slot_four_shaft_lowers_and_raises_with_the_rider() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = stage_replay(&data, 3, 3, (1744, 768));
        let mut frame = orch.tick(&ActiveInput::new());
        let drawn = |frame: &[jill_core::RenderCommand]| {
            frame.iter().any(|cmd| {
                matches!(
                    cmd,
                    jill_core::RenderCommand::Blit {
                        tileset: 41,
                        tile: 23,
                        ..
                    }
                )
            })
        };
        assert!(drawn(&frame));
        let down = ActiveInput::from([InputCommand::Duck]);
        for _ in 0..15 {
            frame = orch.tick(&down);
        }
        assert!(drawn(&frame));
        assert_eq!(live_player(&orch), (1744, 960));
        orch.save_to_slot(3, "shaft bottom").unwrap();
        orch.restore_from_slot(3).unwrap();
        assert_eq!(live_player(&orch), (1744, 960));
        orch.tick(&ActiveInput::new());
        let up = ActiveInput::from([InputCommand::Up]);
        for _ in 0..12 {
            orch.tick(&up);
        }
        assert_eq!(live_player(&orch), (1744, 768));
        println!("Slot 4 descended to y=960, saved, restored, and returned to y=768");
    }

    #[test]
    fn slot_four_stones_four_and_five_advance_on_the_same_board() {
        let Some(data) = real_data_dir() else { return };
        let idle = ActiveInput::new();
        let mut orch = stage_replay(&data, 3, 3, (1760, 768));
        let relocate_before_stone = |orch: &mut GameOrchestrator, position: (u16, u16)| {
            let live = orch.handler.snapshot_jn_bytes(&orch.state).unwrap();
            let mut board = JnFile::from_bytes(live).unwrap();
            let player = board
                .objects()
                .iter()
                .position(|object| object.object_type() == 0)
                .unwrap();
            board
                .object_mut(player)
                .unwrap()
                .set_position(position.0, position.1);
            let map = orch.map_jn_bytes.as_ref().unwrap();
            orch.saves
                .save_game(3, "checkpoint approach", map, &board.to_bytes())
                .unwrap();
            orch.restore_from_slot(3).unwrap();
        };
        let originals = orch.state.inventory.clone();
        for (stage, start) in [(4, (1472u16, 576u16)), (5, (1376, 576))] {
            relocate_before_stone(&mut orch, start);
            let left = ActiveInput::from([InputCommand::MoveLeft]);
            for _ in 0..6 {
                orch.tick(&left);
            }
            for _ in 0..3 {
                orch.tick(&idle);
                if orch.level_jn_number == Some(stage) {
                    break;
                }
            }
            assert_eq!(orch.level_jn_number, Some(stage));
            assert!(
                orch.level_jn_file
                    .as_deref()
                    .is_some_and(|file| file.eq_ignore_ascii_case("3.JN1"))
            );
            assert!(live_player(&orch).0.abs_diff(start.0) <= 32);
            assert_eq!(orch.state.inventory, originals);
            let at_stone = live_player(&orch);
            orch.save_to_slot(3, "after stone").unwrap();
            orch.restore_from_slot(3).unwrap();
            assert_eq!(orch.level_jn_number, Some(stage));
            assert!(
                orch.level_jn_file
                    .as_deref()
                    .is_some_and(|file| file.eq_ignore_ascii_case("3.JN1"))
            );
            assert_eq!(live_player(&orch), at_stone);
            assert!(
                orch.music_track()
                    .is_some_and(|track| track.eq_ignore_ascii_case("ominous.ddt"))
            );
            println!("Stone {stage} preserved the current board and restored at {at_stone:?}");
        }

        let at_stone = live_player(&orch);
        orch.force_transition(ScreenTransition::Level {
            file: "missing.JN1".to_owned(),
            number: 13,
        });
        assert_eq!(orch.level_jn_number, Some(5));
        assert_eq!(live_player(&orch), at_stone);
    }

    #[test]
    fn floating_boulders_in_slots_three_and_four_fall_to_the_authored_floor() {
        let (Some(data), Some(fixture)) =
            (real_data_dir(), std::env::var_os("JILL_ROCK_FIXTURE"))
        else {
            return;
        };
        let path = std::path::Path::new(&fixture).join("JN1");
        for (slot, x, original_y, floor_y) in [(2, 608, 304, 384), (3, 1088, 464, 480)] {
            let mut orch = episode_playtest(&data);
            let map = std::fs::read(path.join(format!("JN1SAVEM.{slot}"))).unwrap();
            let level = std::fs::read(path.join(format!("JN1SAVE.{slot}"))).unwrap();
            let has_rock = |bytes: &[u8], rock_y| {
                JnFile::from_bytes(bytes.to_vec())
                    .unwrap()
                    .objects()
                    .iter()
                    .any(|object| {
                        object.object_type() == 35
                            && object.x().abs_diff(x) <= 16
                            && object.y() == rock_y
                    })
            };
            assert!(has_rock(&level, original_y));
            orch.saves
                .save_game(slot, "boulder replay", &map, &level)
                .unwrap();
            orch.restore_from_slot(slot).unwrap();
            let hit_floor = (0..24).any(|_| {
                orch.tick(&ActiveInput::new());
                let snapshot = orch.handler.snapshot_jn_bytes(&orch.state).unwrap();
                has_rock(&snapshot, floor_y)
            });
            assert!(hit_floor, "boulder did not land in slot {}", slot + 1);
            println!(
                "Slot {} rock near x={x} fell from y={original_y} to y={floor_y}",
                slot + 1
            );
        }
    }

    #[test]
    fn title_information_pages_display_authored_text_and_support_navigation() {
        let Some(data) = real_data_dir() else { return };
        use jill_core::RenderCommand::DrawText;
        let idle = ActiveInput::new();
        let down = ActiveInput::from([InputCommand::Duck]);
        let enter = ActiveInput::from([InputCommand::Confirm]);
        let right = ActiveInput::from([InputCommand::MoveRight]);
        let text_exists = |commands: &[jill_core::RenderCommand], expected: &str| {
            commands
                .iter()
                .any(|cmd| matches!(cmd, DrawText { text, .. } if text.contains(expected)))
        };
        for (menu_row, title) in [
            (2, "beautiful star"),
            (3, "How the Heck to Play"),
            (4, "ORDERING INFO"),
            (5, "Tim Sweeney"),
        ] {
            let mut orch = episode_playtest(&data);
            for _ in 0..menu_row {
                orch.tick(&down);
                orch.tick(&idle);
            }
            orch.tick(&enter);
            let page = orch.tick(&idle);
            assert!(
                text_exists(&page, title),
                "menu row {menu_row} has no text for {title}"
            );
            if menu_row == 3 {
                assert!(!text_exists(&page, "1How the Heck"));
                let more = orch.tick(&right);
                assert!(text_exists(&more, "HEALTH"));
            } else if menu_row == 4 {
                let next = orch.tick(&right);
                assert!(text_exists(&next, "Jill Goes Underground"));
                orch.tick(&idle);
                assert!(text_exists(&orch.tick(&right), "Epic MegaGames"));
            }
            orch.tick(&idle);
            orch.tick(&ActiveInput::from([InputCommand::Pause]));
            assert!(text_exists(&orch.tick(&idle), "ordering info"));
        }
    }

    /// A real title-to-map run can save before entering a level and resume at its exact position.
    #[test]
    fn episode_playtest_saves_and_restores_through_the_world_map_menus() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let idle = ActiveInput::new();
        let enter = ActiveInput::from([InputCommand::Confirm]);
        orch.tick(&enter);
        for _ in 0..20 {
            orch.tick(&idle);
        }
        assert!(orch.handler.is_world_map());
        assert!(orch.level_jn_bytes.is_none());
        let saved = live_player(&orch);
        orch.tick(&ActiveInput::from([InputCommand::Save]));
        orch.tick(&idle);
        orch.tick(&enter);
        orch.tick(&idle);
        orch.set_text_input(&['S', 'T', 'U', 'N', 'G']);
        orch.tick(&ActiveInput::from([
            InputCommand::ToggleTurtle,
            InputCommand::ToggleNoise,
            InputCommand::ToggleGodMode,
        ]));
        assert!(!orch.state.turtle_enabled && orch.state.noise_enabled && !orch.state.invincible);
        orch.tick(&idle);
        orch.tick(&enter);
        assert!(!orch.state.turtle_enabled && orch.state.noise_enabled && !orch.state.invincible);
        let (map, active) = orch
            .saves
            .load_game(0)
            .expect("world-map save should exist");
        assert_eq!(map_player_pos(Some(&map)), Some(saved));
        assert_eq!(
            JnFile::from_bytes(active).unwrap().save_data().level(),
            super::MAP_LEVEL as u16
        );
        orch.tick(&idle);
        let right = ActiveInput::from([InputCommand::MoveRight]);
        for _ in 0..18 {
            orch.tick(&right);
        }
        assert_ne!(live_player(&orch), saved);
        orch.tick(&ActiveInput::from([InputCommand::Restore]));
        orch.tick(&idle);
        orch.tick(&enter);
        assert!(orch.handler.is_world_map());
        assert_eq!(live_player(&orch), saved);
        println!("world-map playtest saved, moved and restored to {saved:?}");
    }

    /// Touches each actual map entrance and checks the resulting board, logical stage and source state.
    #[test]
    fn episode_playtest_visits_every_authored_world_map_entrance() {
        let Some(data) = real_data_dir() else { return };
        let original = DataDirectory::new(&data);
        let reader = original.open_reader("MAP.JN1").expect("original world map");
        let map = JnFile::from_bytes(reader.as_bytes().to_vec()).expect("parse original world map");
        let player = map
            .objects()
            .iter()
            .position(|object| object.object_type() == 0)
            .unwrap();
        let entrances: Vec<_> = map
            .objects()
            .iter()
            .filter(|object| object.object_type() == 12)
            .filter_map(|object| {
                let name = map.strings().get(object.string_index()?)?.value();
                name.to_ascii_lowercase().ends_with(".jn1").then_some((
                    object.x(),
                    object.y(),
                    object.counter(),
                    name,
                ))
            })
            .collect();
        assert_eq!(entrances.len(), 13);
        for (x, y, number, file) in entrances {
            let mut board = map.clone();
            board
                .object_mut(player)
                .unwrap()
                .set_position(x, y.saturating_sub(8));
            let mut orch = episode_playtest(&data);
            orch.map_jn_bytes = Some(board.to_bytes());
            orch.tick(&ActiveInput::from([InputCommand::Confirm]));
            let idle = ActiveInput::new();
            for _ in 0..140 {
                orch.tick(&idle);
                if orch.level_jn_number.is_some() {
                    break;
                }
            }
            assert_eq!(
                orch.level_jn_number,
                Some(i32::from(number)),
                "entrance at {x},{y} for {file}"
            );
            assert!(
                orch.level_jn_file
                    .as_deref()
                    .unwrap()
                    .eq_ignore_ascii_case(file)
            );
            if let Some(expected_track) = match number {
                8 => Some("funky.ddt"),
                9 => Some("ominous.ddt"),
                10 => Some("it.ddt"),
                _ => None,
            } {
                assert!(
                    orch.music_track()
                        .is_some_and(|track| track.eq_ignore_ascii_case(expected_track))
                );
            }
            println!("map checkpoint {number} entered {file}");
            orch.tick(&idle);
            assert!(orch.widescreen_frame(0.5, 0).is_some());
            let saved_map =
                JnFile::from_bytes(orch.map_jn_bytes.as_ref().unwrap().clone()).unwrap();
            for object in saved_map
                .objects()
                .iter()
                .filter(|obj| obj.object_type() == 12)
            {
                let authored = map
                    .objects()
                    .iter()
                    .find(|entry| entry.object_type() == 12 && entry.counter() == object.counter())
                    .unwrap();
                let text = |board: &JnFile, index: Option<usize>| {
                    index.map(|index| board.strings()[index].value().to_owned())
                };
                assert_eq!(
                    text(&saved_map, object.string_index()),
                    text(&map, authored.string_index()),
                    "checkpoint {} lost its string after using {number}",
                    object.counter()
                );
            }
            if number == 1 {
                for _ in 0..30 {
                    orch.tick(&idle);
                }
                let start = live_player(&orch);
                let mut maximum_x = start.0;
                let mut minimum_y = start.1;
                let mut recomposed = 0;
                for tick in 0..90 {
                    let mut input = ActiveInput::from([InputCommand::MoveRight]);
                    if tick % 20 < 4 {
                        input.insert(InputCommand::Jump);
                    }
                    let canonical = orch.tick(&input);
                    let position = live_player(&orch);
                    maximum_x = maximum_x.max(position.0);
                    minimum_y = minimum_y.min(position.1);
                    if let Some(end) = orch.intermediate_frame(1.0, 0) {
                        assert_eq!(end, canonical);
                        if orch
                            .intermediate_frame(0.25, 0)
                            .is_some_and(|frame| frame != end)
                        {
                            recomposed += 1;
                        }
                    }
                }
                println!(
                    "stage 1 started at {start:?}, reached x={maximum_x}, y={minimum_y}, with {recomposed} distinct quarter-tick redraws"
                );
                assert!(maximum_x > start.0 + 32);
                assert!(minimum_y < start.1);
                assert!(recomposed > 10);
            }
        }
    }

    /// Restores a supplied DOS slot directly while leaving the source files in place.
    #[test]
    fn episode_playtest_loads_the_original_dos_slot_if_present() {
        let Some(data) = real_data_dir() else { return };
        let original = DataDirectory::new(&data);
        let (Ok(active), Ok(_map)) = (
            original.open_reader("JN1SAVE.0"),
            original.open_reader("JN1SAVEM.0"),
        ) else {
            return;
        };
        let expected = JnFile::from_bytes(active.as_bytes().to_vec()).unwrap();
        let mut orch = episode_playtest(&data);
        orch.restore_from_slot(0)
            .expect("restore original DOS save from the source installation");
        assert_eq!(
            orch.handler.is_world_map(),
            expected.save_data().level() == super::MAP_LEVEL as u16
        );
        if !orch.handler.is_world_map() {
            assert_eq!(
                live_player(&orch),
                map_player_pos(Some(active.as_bytes())).unwrap()
            );
        }
        println!(
            "restored original DOS slot, level marker {}",
            expected.save_data().level() as i16
        );
    }

    /// Starts through Enter and exercises walking, jumping and rendering with the real map.
    #[test]
    fn episode_playtest_moves_and_jumps_from_the_normal_title_screen() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        orch.tick(&ActiveInput::from([InputCommand::Confirm]));
        let idle = ActiveInput::new();
        for _ in 0..20 {
            orch.tick(&idle);
        }
        let start = live_player(&orch);
        let mut heard_jump = false;
        let mut best_x = start.0;
        for tick in 0..180 {
            let mut input = ActiveInput::from([InputCommand::MoveRight]);
            if tick % 18 < 3 {
                input.insert(InputCommand::Jump);
            }
            let canonical = orch.tick(&input);
            heard_jump |= orch
                .take_sound_events()
                .contains(&jill_core::SoundEvent::PlayerJump);
            if let Some(frame) = orch.intermediate_frame(1.0, 0) {
                assert_eq!(
                    frame, canonical,
                    "tick {tick} must finish at the canonical frame"
                );
            }
            if tick % 12 == 0 {
                let before = live_player(&orch);
                let wide = orch
                    .widescreen_frame(0.35, 1)
                    .expect("active level should draw wide");
                assert!(!wide.is_empty());
                assert_eq!(live_player(&orch), before);
                best_x = best_x.max(before.0);
                println!(
                    "input replay tick {tick}: pos {before:?}, board {:?}",
                    orch.level_jn_file
                );
            }
        }
        assert!(heard_jump, "no jump started during the actual map replay");
        assert!(
            best_x > start.0 + 64,
            "Jill did not get through the first movement area"
        );
    }

    /// Parses cached map bytes and returns the type-0 (player) object position.
    fn map_player_pos(bytes: Option<&[u8]>) -> Option<(u16, u16)> {
        let jn = JnFile::from_bytes(bytes?.to_vec()).ok()?;
        jn.objects()
            .iter()
            .find(|object| object.object_type() == 0)
            .map(|object| (object.x(), object.y()))
    }

    /// Unit under test: the world map's player position persists across a level
    /// round-trip (regression for "completing a level respawns Jill at the map
    /// start, stranding her at the first level").
    ///
    /// Preconditions: real episode-1 data (`JILL_DATA_DIR` or the default);
    /// self-skips otherwise.
    ///
    /// Invariant: after walking on the map and round-tripping through a level,
    /// the snapshot the orchestrator caches for the map reflects the moved
    /// position - not the authored `MAP.JN1` start it would reset to if the
    /// original bytes were re-used.
    #[test]
    fn world_map_player_position_persists_across_a_level_round_trip() {
        let Some(dir) = real_data_dir() else {
            eprintln!("skipping map-persistence test; data directory missing");
            return;
        };
        let mut orch = GameOrchestrator::new(DataDirectory::new(dir), &episode::JILL1)
            .expect("orchestrator must boot from real episode-1 data");
        let walk_right = {
            let mut input = ActiveInput::new();
            input.insert(InputCommand::MoveRight);
            input
        };
        let to_level = || ScreenTransition::Level {
            file: String::from("1.JN1"),
            number: 1,
        };

        // Enter the map, then capture the initial player position via the
        // snapshot taken when leaving for a level.
        orch.force_transition(ScreenTransition::Map);
        orch.tick(&ActiveInput::new());
        orch.force_transition(to_level());
        let start = map_player_pos(orch.map_jn_bytes.as_deref())
            .expect("the cached map snapshot must carry a player object");

        // Return to the map, walk for many ticks, then capture again.
        orch.force_transition(ScreenTransition::Map);
        for _ in 0..40 {
            orch.tick(&walk_right);
        }
        orch.force_transition(to_level());
        let moved = map_player_pos(orch.map_jn_bytes.as_deref())
            .expect("the cached map snapshot must carry a player object");

        assert_ne!(
            moved, start,
            "map player position must persist + reflect movement across a level round-trip"
        );
    }

    /// Unit under test: completing a level via its `!` map-return checkpoint
    /// (a `CheckpointChangeLevel` targeting `MAP_LEVEL`) returns to the map at
    /// the saved position, not the authored start.
    ///
    /// Regression for "finishing a level respawns Jill at the map start": the
    /// map-return checkpoint produces a `ChangeLevel(MAP_LEVEL)` request, which
    /// used to route through the orchestrator's `Level` arm and reload
    /// `MAP.JN1` fresh. It must instead rebuild the map from the cached
    /// snapshot. Gated on real episode-1 data; self-skips otherwise.
    #[test]
    fn level_exit_to_map_preserves_player_position() {
        use jill_core::{ChangeLevelPayload, MessagePayload, MessageType};
        let Some(dir) = real_data_dir() else {
            eprintln!("skipping level-exit-to-map test; data directory missing");
            return;
        };
        let mut orch = GameOrchestrator::new(DataDirectory::new(dir), &episode::JILL1)
            .expect("orchestrator must boot from real episode-1 data");
        let walk_right = {
            let mut input = ActiveInput::new();
            input.insert(InputCommand::MoveRight);
            input
        };

        // Walk on the map, then enter level 1 (captures the live map snapshot).
        orch.force_transition(ScreenTransition::Map);
        orch.tick(&ActiveInput::new());
        for _ in 0..30 {
            orch.tick(&walk_right);
        }
        orch.force_transition(ScreenTransition::Level {
            file: String::from("1.JN1"),
            number: 1,
        });
        let captured = map_player_pos(orch.map_jn_bytes.as_deref())
            .expect("the cached map snapshot must carry a player object");
        assert_ne!(captured, (96, 40), "player must have moved before entering");

        // Complete the level via the `!` map-return checkpoint, then tick
        // through the message delay so the orchestrator rebuilds the map.
        orch.dispatcher_mut().send(
            MessageType::CheckpointChangeLevel,
            MessagePayload::ChangeLevel(ChangeLevelPayload {
                level_file: String::from("MAP.JN1"),
                level_number: jill_core::MAP_LEVEL,
            }),
        );
        for _ in 0..120 {
            orch.tick(&ActiveInput::new());
        }

        let on_map = map_player_pos(orch.handler.snapshot_jn_bytes(&orch.state).as_deref())
            .expect("the rebuilt map must carry a player object");
        assert_eq!(
            on_map, captured,
            "returning from a level must restore the saved map position, not reset to the start"
        );
    }

    /// Unit under test: leaving stage 8 through its exit stone, right of the
    /// door (a playtester's "8doorlock" save), back to the world map.
    ///
    /// Invariant asserted: Jill reappears at the stage 8 gate, directly under
    /// the map's collapsing block (type 25 at (912, 928), linked to the pad
    /// at (832, 960)), and survives. DOS probe `ceil4` shows such a block
    /// hangs until its pad is touched; the port dropped it on anyone walking
    /// under, which killed Jill as soon as the map loaded.
    #[test]
    fn leaving_stage_eight_does_not_drop_the_map_block_on_jill() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let mut map = orch.source_board("MAP.JN1").unwrap();
        let on_map = map.objects().iter().position(|obj| obj.object_type() == 0).unwrap();
        map.object_mut(on_map).unwrap().set_position(920, 944);
        // As in a playtester's save, the stage 8 gate stone is gone from the map.
        let kept: Vec<_> = map
            .objects()
            .iter()
            .filter(|obj| !(obj.object_type() == 12 && obj.counter() == 8))
            .cloned()
            .collect();
        map.set_objects(kept);
        let mut level = orch.source_board("6.JN1").unwrap();
        let player = level.objects().iter().position(|obj| obj.object_type() == 0).unwrap();
        level.object_mut(player).unwrap().set_position(864, 608);
        let objects: Vec<_> = level
            .objects()
            .iter()
            .filter(|obj| obj.object_type() != 24 || obj.counter() != 1)
            .cloned()
            .collect();
        level.set_objects(objects);
        level.set_save_data(8, 3, &[], 0);
        orch.saves
            .save_game(0, "8doorlock", &map.to_bytes(), &level.to_bytes())
            .unwrap();
        orch.restore_from_slot(0).unwrap();
        let lives = orch.state.lives;
        let right = ActiveInput::from([InputCommand::MoveRight]);
        let mut reached_map = false;
        for _ in 0..200 {
            orch.tick(&right);
            reached_map |= orch
                .qa_player_position()
                .is_some_and(|(board, _, _)| board == "level -1");
            assert!(orch.state.health > 0, "Jill died after leaving stage 8");
        }
        assert!(reached_map, "the exit stone returns to the map");
        assert_eq!(orch.state.lives, lives);
    }

    /// Unit under test: the projectile hit pass against an Episode 2 slug
    /// (a playtester's level 1 save: Jill at (272, 832), a slug closing in from
    /// (300, 840)).
    ///
    /// Invariant asserted: like DOS probe `slugblade` a thrown blade kills
    /// the slug at once, while a knife flies through it (probe
    /// `sparkknife`). The port let both pass through, so the blade did
    /// nothing to slugs.
    #[test]
    fn blade_kills_a_slug_but_a_knife_does_not() {
        let Some(data) = std::env::var_os("JILL_TEST_EP2_DATA") else { return };
        for (weapon, killed) in [(8_u16, true), (2, false)] {
            let root = test_save_store().dir_path().to_path_buf();
            let mut orch = GameOrchestrator::with_runtime(
                DataDirectory::new(std::path::Path::new(&data)),
                &episode::JILL2,
                super::RuntimeDir::with_root(root),
            )
            .unwrap();
            let map = orch.source_board(&episode::JILL2.map_jn()).unwrap();
            let mut level = orch.source_board("1.JN2").unwrap();
            let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
            level.object_mut(player).unwrap().set_position(272, 832);
            let slug = level.objects().iter().position(|o| o.object_type() == 11).unwrap();
            let slug = level.object_mut(slug).unwrap();
            slug.set_position(300, 840);
            slug.set_speed(-2, 0);
            level.set_save_data(1, 8, &[weapon], 0);
            orch.saves.save_game(0, "slug", &map.to_bytes(), &level.to_bytes()).unwrap();
            orch.restore_from_slot(0).unwrap();
            let slug_alive = |orch: &GameOrchestrator| {
                let live = orch.handler.snapshot_jn_bytes(&orch.state).unwrap();
                JnFile::from_bytes(live).unwrap().objects().iter().any(|o| {
                    o.object_type() == 11 && o.y() == 840 && (250..=310).contains(&o.x())
                })
            };
            assert!(slug_alive(&orch));
            orch.tick(&ActiveInput::from([InputCommand::ThrowItem]));
            for _ in 0..12 {
                orch.tick(&ActiveInput::new());
            }
            assert_eq!(!slug_alive(&orch), killed, "weapon {weapon}");
        }
    }

    /// Unit under test: the firebird token on stage 9 (board 6, token at
    /// (1104, 568); a playtester's slot 1 was stuck there because the port only
    /// put the token in the inventory).
    ///
    /// Invariants asserted, from DOS probes `bird9` / `bird9b`: touching the
    /// token turns the player object into type 56, 16 x 16 at (1104, 576),
    /// with nothing added to the inventory and the token left in place; one
    /// Shift press flaps along y 570, 565, 561, 558, 556, 555, 555, 556, 558,
    /// 561, 565, 570, 576; walking right goes 1108, 1112, 1120 (a wall);
    /// the bird is saved as type 56.
    #[test]
    fn firebird_token_turns_jill_into_the_bird_like_dos() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let map = orch.source_board("MAP.JN1").unwrap();
        let mut level = orch.source_board("6.JN1").unwrap();
        let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
        level.object_mut(player).unwrap().set_position(1104, 560);
        level.set_save_data(9, 8, &[], 0);
        orch.saves.save_game(0, "bird", &map.to_bytes(), &level.to_bytes()).unwrap();
        orch.restore_from_slot(0).unwrap();
        let idle = ActiveInput::new();
        let live = |orch: &GameOrchestrator| {
            JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap()).unwrap()
        };
        let bird = |orch: &GameOrchestrator| {
            let jn = live(orch);
            let p = jn.objects()[0].clone();
            (p.object_type(), p.x(), p.y(), p.width(), p.height())
        };
        orch.tick(&idle);
        orch.tick(&idle);
        assert_eq!(bird(&orch), (56, 1104, 576, 16, 16));
        assert!(orch.state.inventory.is_empty(), "{:?}", orch.state.inventory);
        assert!(live(&orch).objects().iter().any(|o| o.object_type() == 28 && o.x() == 1104 && o.y() == 568));
        let panel: Vec<String> = orch
            .last_commands
            .iter()
            .filter_map(|c| match c {
                RenderCommand::DrawText { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert!(panel.iter().any(|t| t == "flap") && panel.iter().any(|t| t == "fire"), "DOS panel reads SHIFT FLAP / ALT FIRE: {panel:?}");
        qa_shot(&orch, "firebird.bmp");
        for _ in 0..10 {
            orch.tick(&idle);
        }
        let shift = ActiveInput::from([InputCommand::Jump]);
        let mut ys = Vec::new();
        for t in 0..13 {
            orch.tick(if t < 4 { &shift } else { &idle });
            ys.push(bird(&orch).2);
        }
        assert_eq!(ys, [570, 565, 561, 558, 556, 555, 555, 556, 558, 561, 565, 570, 576]);
        let right = ActiveInput::from([InputCommand::MoveRight]);
        let mut xs = Vec::new();
        for _ in 0..4 {
            orch.tick(&right);
            xs.push(bird(&orch).1);
        }
        assert_eq!(xs, [1108, 1112, 1120, 1120]);
        orch.save_to_slot(1, "BIRD").unwrap();
        let (_, saved) = orch.saves.load_game(1).unwrap();
        assert_eq!(JnFile::from_bytes(saved).unwrap().objects()[0].object_type(), 56);
    }

    /// Writes the orchestrator's last frame as a 24-bit BMP named `name` into
    /// the directory in `JILL_QA_SHOTS`, when that variable is set. QA
    /// aid for checking frames when no game window can be shown.
    fn qa_shot(orch: &GameOrchestrator, name: &str) {
        qa_shot_with(orch, name, &orch.cache().sha, &jill_core::Palette::jill_vga());
    }

    /// [`qa_shot`] with the tiles and palette of a video mode.
    fn qa_shot_with(orch: &GameOrchestrator, name: &str, sha: &jill_data::sha::ShaFile, palette: &jill_core::Palette) {
        let Some(dir) = std::env::var_os("JILL_QA_SHOTS") else { return };
        let rgba = jill_render::render_rgba_headless(orch.last_commands(), sha, palette);
        let (w, h) = (320_u32, 200_u32);
        let mut bmp = Vec::with_capacity(54 + (w * h * 3) as usize);
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&(54 + w * h * 3).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&54_u32.to_le_bytes());
        bmp.extend_from_slice(&40_u32.to_le_bytes());
        bmp.extend_from_slice(&w.to_le_bytes());
        bmp.extend_from_slice(&h.to_le_bytes());
        bmp.extend_from_slice(&1_u16.to_le_bytes());
        bmp.extend_from_slice(&24_u16.to_le_bytes());
        bmp.extend_from_slice(&[0; 24]);
        for row in (0..h as usize).rev() {
            for col in 0..w as usize {
                let px = &rgba[(row * w as usize + col) * 4..][..3];
                bmp.extend_from_slice(&[px[2], px[1], px[0]]);
            }
        }
        std::fs::write(std::path::Path::new(&dir).join(name), bmp).unwrap();
    }

    /// DOS engine screen: a new game drops Jill onto the map where DOS does, she walks right, and the frame shows map tiles.
    #[test]
    fn dos_engine_starts_on_the_map_and_walks() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        orch.set_dos_engine(true);
        orch.apply_transition(ScreenTransition::Map);
        assert!(orch.handler.is_world_map() && orch.handler.map_jn_bytes().is_none(), "DOS engine on the map");
        let idle = ActiveInput::new();
        let right = ActiveInput::from([InputCommand::MoveRight]);
        for _ in 0..59 {
            orch.tick(&idle);
        }
        // DOS (probe newgame-ep1): enters at (96, 24) and has dropped to (96, 192) by gamecount 59.
        let (_, x0, y0) = orch.handler.qa_player_position().unwrap();
        assert_eq!((x0, y0), (96, 192));
        qa_shot(&orch, "dos-map-start.bmp");
        for _ in 0..20 {
            orch.tick(&right);
        }
        let (_, x1, _) = orch.handler.qa_player_position().unwrap();
        qa_shot(&orch, "dos-map-walk.bmp");
        assert!(x1 > x0, "walked right: {x0} -> {x1}");
        let blits = orch.last_commands.iter().filter(|c| matches!(c, RenderCommand::Blit { .. })).count();
        assert!(blits > 150, "map cells drawn: {blits}");
    }

    /// DOS engine: F1 in play opens the help text (DOS `dotextmsg(1)`), drawn over the game.
    #[test]
    fn dos_engine_f1_opens_help() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        orch.handler = Box::new(crate::screens::dos_play::DosPlayScreen::new_game(data.clone(), &orch.cache).expect("dos map"));
        let idle = ActiveInput::new();
        orch.tick(&idle);
        let before = orch.last_commands.len();
        orch.tick(&ActiveInput::from([InputCommand::Help]));
        orch.tick(&idle);
        assert!(orch.last_commands.len() > before + 5, "help box drawn: {before} -> {}", orch.last_commands.len());
    }

    /// DOS engine: the menu's Demo plays the recorded macro (Jill moves with no input) and any key returns to the menu.
    #[test]
    fn dos_engine_demo_plays_until_a_key() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        orch.handler = Box::new(crate::screens::dos_play::DosPlayScreen::new_demo(data.clone(), &orch.cache).expect("demo"));
        let idle = ActiveInput::new();
        orch.tick(&idle);
        let start = orch.handler.qa_player_position().expect("demo board");
        for _ in 0..300 {
            orch.tick(&idle);
        }
        let moved = orch.handler.qa_player_position().expect("still in the demo");
        assert_ne!(start, moved, "macro drives Jill");
        orch.tick(&ActiveInput::from([InputCommand::Confirm]));
        orch.tick(&idle);
        assert!(orch.handler.qa_player_position().is_none(), "key aborts to the menu");
    }

    /// DOS engine: a save made inside level 1 restores the level board, Jill's spot and the map snapshot.
    #[test]
    fn dos_engine_saves_and_restores_inside_a_level() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let mut screen = crate::screens::dos_play::DosPlayScreen::new_game(data.clone(), &orch.cache).expect("dos map");
        assert!(screen.enter_level_for_test(b"1.jn1", 1));
        orch.handler = Box::new(screen);
        let right = ActiveInput::from([InputCommand::MoveRight]);
        for _ in 0..30 {
            orch.tick(&right);
        }
        let saved = orch.handler.qa_player_position().unwrap();
        let map = orch.handler.map_jn_bytes().expect("map kept as tempname");
        orch.save_to_slot(0, "dos").expect("save");
        for _ in 0..30 {
            orch.tick(&right);
        }
        assert_ne!(orch.handler.qa_player_position().unwrap(), saved);
        let (m, l) = orch.saves.load_game(0).expect("load");
        assert_eq!(m, map);
        orch.restore_dos(&m, &l).expect("restore");
        let now = orch.handler.qa_player_position().unwrap();
        assert_eq!((now.1, now.2), (saved.1, saved.2));
        assert_eq!(orch.handler.map_jn_bytes(), Some(map));
        assert!(!orch.handler.is_world_map());
    }

    /// DOS engine: on every board of every episode, a save after 40 ticks restores Jill and every object in place.
    #[test]
    fn dos_engine_save_restores_every_board() {
        let env = |v: &str| std::env::var_os(v).map(std::path::PathBuf::from);
        for (data, ep) in [(real_data_dir(), &episode::JILL1), (env("JILL_DATA_DIR_EP2"), &episode::JILL2), (env("JILL_DATA_DIR_EP3"), &episode::JILL3)] {
            let Some(data) = data else { continue };
            let ext = format!(".{}", ep.jn_ext.to_ascii_lowercase());
            let mut boards: Vec<String> = std::fs::read_dir(&data).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_ascii_lowercase()).filter(|f| f.ends_with(&ext) && !f.starts_with("intro") && !f.starts_with("map") && f != &format!("0{ext}")).collect();
            boards.sort();
            for b in boards {
                let root = test_save_store().dir_path().to_path_buf();
                let mut orch = GameOrchestrator::with_runtime(DataDirectory::new(&data), ep, super::RuntimeDir::with_root(root)).expect("orchestrator");
                orch.set_dos_engine(true);
                let mut screen = crate::screens::dos_play::DosPlayScreen::new_game(data.clone(), &orch.cache).expect("dos map");
                let level = b.split('.').next().and_then(|n| n.parse().ok()).unwrap_or(1);
                assert!(screen.enter_level_for_test(b.as_bytes(), level), "{b}");
                orch.handler = Box::new(screen);
                for _ in 0..40 {
                    orch.tick(&ActiveInput::from([InputCommand::MoveRight]));
                }
                let saved = orch.handler.snapshot_jn_bytes(&orch.state).expect("snapshot");
                orch.save_to_slot(0, "all").expect("save");
                for _ in 0..20 {
                    orch.tick(&ActiveInput::from([InputCommand::MoveLeft]));
                }
                let (m, l) = orch.saves.load_game(0).expect("load");
                orch.restore_dos(&m, &l).unwrap_or_else(|e| panic!("{b}: restore {e:?}"));
                assert!(!orch.handler.is_world_map(), "{b}: restored onto the map");
                let now = orch.handler.snapshot_jn_bytes(&orch.state).expect("snapshot");
                let diff: Vec<usize> = (0..now.len().max(saved.len())).filter(|&i| now.get(i) != saved.get(i)).collect();
                assert!(diff.is_empty(), "{b}: board differs after restore at bytes {:?}", &diff[..diff.len().min(8)]);
            }
        }
    }

    /// DOS restore paths: the in-game R key keeps the saved health; RESTORE from the start menu runs `play()`'s initinv (6).
    #[test]
    fn dos_engine_in_game_restore_keeps_saved_health() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        orch.set_dos_engine(true);
        let mut screen = crate::screens::dos_play::DosPlayScreen::new_game(data.clone(), &orch.cache).expect("dos map");
        assert!(screen.enter_level_for_test(b"1.jn1", 1));
        screen.game_mut().pl.health = 3;
        orch.handler = Box::new(screen);
        orch.tick(&ActiveInput::new());
        orch.save_to_slot(0, "hurt").expect("save");
        orch.restore_from_slot(0).expect("in-game restore");
        orch.tick(&ActiveInput::new());
        assert_eq!(orch.state.health, 3, "R during play keeps the saved health");
        orch.apply_transition(ScreenTransition::StartMenu);
        orch.restore_from_slot(0).expect("menu restore");
        orch.tick(&ActiveInput::new());
        assert_eq!(orch.state.health, 6, "RESTORE from the menu enters play() with initinv");
    }

    /// DOS engine: entering a stage shows putlevelmsg's face box, each line centred, until donelevelmsg lets go (4 s alone).
    #[test]
    fn dos_engine_level_entry_message_is_centred() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let mut screen = crate::screens::dos_play::DosPlayScreen::new_game(data.clone(), &orch.cache).expect("dos map");
        let g = screen.game_mut();
        let cp = (1..g.numobjs as usize).find(|&i| g.objs[i].kind == jill_dos::kinds::CHECKPT && g.objs[i].counter == 1).expect("stage 1 checkpoint");
        (g.objs[0].x, g.objs[0].y) = (g.objs[cp].x, g.objs[cp].y);
        g.setorigin();
        orch.handler = Box::new(screen);
        let lines = crate::screens::level_screen::lookup_message_text(1, "JN1");
        let shown = |orch: &GameOrchestrator| {
            orch.last_commands.iter().filter_map(|c| match c {
                RenderCommand::DrawText { text, x, .. } if lines.contains(text) => Some((text.clone(), *x)),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let mut ticks = 0;
        while shown(&orch).is_empty() && ticks < 60 {
            orch.tick(&ActiveInput::new());
            ticks += 1;
        }
        qa_shot(&orch, "dos-level-entry.bmp");
        let drawn = shown(&orch);
        assert_eq!(drawn.len(), lines.len(), "every line of {lines:?} is drawn");
        let centres: Vec<i32> = drawn.iter().map(|(t, x)| 2 * x + t.len() as i32 * 6).collect();
        assert!(centres.iter().all(|c| (c - centres[0]).abs() <= 1), "lines share one centre: {drawn:?}");
        for _ in 0..70 {
            orch.tick(&ActiveInput::new());
        }
        assert!(!shown(&orch).is_empty(), "still up before 4 seconds");
        for _ in 0..3 {
            orch.tick(&ActiveInput::new());
        }
        assert!(shown(&orch).is_empty(), "gone after 4 seconds");
    }

    /// DOS engine: 3.JN1's "HOW YA / GONNA GET / UP THERE?" sign has background colour 0, drawn as black glyph cells.
    #[test]
    fn dos_engine_sign_background_is_drawn() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let mut screen = crate::screens::dos_play::DosPlayScreen::new_game(data.clone(), &orch.cache).expect("dos map");
        assert!(screen.enter_level_for_test(b"3.jn1", 3));
        let g = screen.game_mut();
        (g.objs[0].x, g.objs[0].y) = (500, 760);
        g.setorigin();
        orch.handler = Box::new(screen);
        orch.tick(&ActiveInput::new());
        qa_shot(&orch, "dos-sign-background.bmp");
        let signs = [" HOW YA", "GONNA GET", "UP THERE?"];
        let fills = orch.last_commands.iter().filter(|c| match c {
            RenderCommand::FillRect { x, y, color: 0, .. } => orch.last_commands.iter().any(|t| matches!(t, RenderCommand::DrawText { text, x: tx, y: ty, .. } if signs.contains(&text.as_str()) && (tx, ty) == (x, y))),
            _ => false,
        }).count();
        assert_eq!(fills, 3, "one black strip per sign line");
    }

    /// DOS engine: a hint apple opens its VCL text (DOS `dotextmsg`), the world waits, and a fresh jump closes it.
    #[test]
    fn dos_engine_hint_apple_opens_text_box() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let mut screen = crate::screens::dos_play::DosPlayScreen::new_game(data.clone(), &orch.cache).expect("dos map");
        assert!(screen.enter_level_for_test(b"1.jn1", 1));
        let g = screen.game_mut();
        let apple = g.objs.iter().position(|o| o.kind == jill_dos::kinds::APPLE).expect("apple on 1.jn1");
        let (px, py) = (g.objs[0].x, g.objs[0].y);
        g.objs[apple].state = 3;
        g.objs[apple].x = px;
        g.objs[apple].y = py + 8;
        orch.handler = Box::new(screen);
        let idle = ActiveInput::new();
        let texts = |o: &GameOrchestrator| o.last_commands.iter().filter(|c| matches!(c, RenderCommand::DrawText { .. })).count();
        orch.tick(&idle);
        orch.tick(&idle);
        let shown = texts(&orch);
        qa_shot(&orch, "dos-hint-apple.bmp");
        let frozen = orch.handler.qa_player_position().unwrap();
        for _ in 0..10 {
            orch.tick(&ActiveInput::from([InputCommand::MoveRight]));
        }
        assert_eq!(orch.handler.qa_player_position().unwrap(), frozen, "world waits under the box");
        orch.tick(&ActiveInput::from([InputCommand::Jump]));
        orch.tick(&idle);
        assert!(shown > texts(&orch) + 2, "box text drawn ({shown}) then gone ({})", texts(&orch));
    }

    /// DOS engine: turtle (T) waits two clock ticks per frame, so Jill walks half as far; N flips the sound.
    #[test]
    fn dos_engine_turtle_halves_the_frame_rate() {
        let Some(data) = real_data_dir() else { return };
        let walk = |turtle: bool| {
            let mut orch = episode_playtest(&data);
            orch.handler = Box::new(crate::screens::dos_play::DosPlayScreen::new_game(data.clone(), &orch.cache).expect("dos map"));
            for _ in 0..60 {
                orch.tick(&ActiveInput::new());
            }
            if turtle {
                orch.tick(&ActiveInput::from([InputCommand::ToggleTurtle, InputCommand::ToggleNoise]));
                assert!(orch.state.turtle_enabled && !orch.state.noise_enabled);
            }
            let x0 = orch.handler.qa_player_position().unwrap().1;
            for _ in 0..10 {
                orch.tick(&ActiveInput::from([InputCommand::MoveRight]));
            }
            orch.handler.qa_player_position().unwrap().1 - x0
        };
        let (full, slow) = (walk(false), walk(true));
        assert!(full > 0 && (slow * 2 - full).abs() <= 8, "normal {full} px, turtle {slow} px");
    }

    /// DOS engine presentation: phase 0 shows the previous tick's picture, phase 1 the current one, 0.5 lies between; widescreen draws a wider playfield.
    /// 75% zoom (DOS engine): a view around the DOS camera that counts as on screen, 310x214 world pixels at 4x4 / 3x3
    /// (310x200 at 1080p's 4x5 / 3x4), drawn from (0, 0) for the HUD's playfield area; at 100% the engine keeps DOS's own view.
    #[test]
    fn dos_engine_zoom_shows_more_of_the_level_around_the_dos_view() {
        use jill_core::ScreenHandler;
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let mut screen = crate::screens::dos_play::DosPlayScreen::new_game(data.clone(), &orch.cache).expect("dos map");
        let mut tick = |screen: &mut crate::screens::dos_play::DosPlayScreen, scale: Option<jill_core::ZoomScale>| {
            (orch.state.view_zoom, orch.state.view_scale) = (scale.is_some(), scale.unwrap_or_default());
            screen.tick(&ActiveInput::new(), &mut orch.state).commands
        };
        for _ in 0..30 {
            tick(&mut screen, None);
        }
        assert_eq!(screen.game_mut().view_extra, None, "100% keeps the DOS view");
        let commands = tick(&mut screen, Some(jill_core::ZoomScale::default()));
        let vp = screen.game_mut().vp;
        let (x, y, w, h) = screen.game_mut().view_extra.expect("zoom view");
        assert_eq!((w, h), (310, 214));
        assert!(x <= i32::from(vp.x0) && y <= i32::from(vp.y0) && x + w >= i32::from(vp.x0) + 232 && y + h >= i32::from(vp.y0) + 160, "zoom view holds the DOS view");
        let zoom = screen.zoom_frame(&commands, 1.0, false, jill_core::ZoomScale::default()).expect("zoom frame");
        assert_eq!(zoom.base_width, 320);
        assert_eq!(zoom.playfield.first(), Some(&RenderCommand::FillRect { x: 0, y: 0, width: 310, height: 214, color: 0 }));
        assert_eq!(zoom.play_rect, (80, 16, 232, 160));
        let rect = jill_core::ClipRect { x: 0, y: 0, width: 310, height: 214 };
        assert!(zoom.playfield.iter().all(|c| !matches!(c, RenderCommand::Blit { clip, .. } if !clip.is_some_and(|k| (k.x, k.y, k.width) == (rect.x, rect.y, rect.width) && k.height <= rect.height))), "playfield blits clip to the zoom playfield");
        assert!(zoom.under.len() + zoom.over.len() < commands.len(), "HUD layers exclude the 100% playfield");
        assert_eq!(screen.zoom_frame(&commands, 1.0, true, jill_core::ZoomScale::default()).expect("wide zoom").base_width, 427);
        tick(&mut screen, Some(jill_core::ZoomScale::for_hud((4, 5))));
        assert_eq!(screen.game_mut().view_extra.map(|v| (v.2, v.3)), Some((310, 200)), "the view follows the pixel scale");
    }

    #[test]
    fn dos_engine_intermediate_frames_span_the_last_tick() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        orch.handler = Box::new(crate::screens::dos_play::DosPlayScreen::new_game(data.clone(), &orch.cache).expect("dos map"));
        for _ in 0..60 {
            orch.tick(&ActiveInput::new());
        }
        let right = ActiveInput::from([InputCommand::MoveRight]);
        orch.tick(&right);
        let before = orch.last_commands.clone();
        orch.tick(&right);
        let blits = |c: &[RenderCommand]| -> std::collections::BTreeSet<(u8, u16, i32, i32)> {
            c.iter()
                .filter_map(|c| match c {
                    RenderCommand::Blit { tileset, tile, x, y, .. } if (80..312).contains(x) && (16..176).contains(y) => Some((*tileset, *tile, *x, *y)),
                    _ => None,
                })
                .collect()
        };
        let (b0, b1) = (blits(&before), blits(&orch.last_commands));
        let f0 = blits(&orch.intermediate_frame(0.0, 0).expect("frame"));
        let f1 = blits(&orch.intermediate_frame(1.0, 0).expect("frame"));
        let mid = blits(&orch.intermediate_frame(0.5, 0).expect("frame"));
        assert!(f1.is_superset(&b1), "phase 1 is the tick: {:?}", b1.difference(&f1).collect::<Vec<_>>());
        // Phase 0 puts everything where the previous tick drew it; animated sprites already show the new frame.
        for &(set, _, x, y) in b0.difference(&f0) {
            assert!(f0.iter().any(|&(s, _, fx, fy)| (s, fx, fy) == (set, x, y)), "tileset {set} at ({x}, {y}) missing at phase 0");
        }
        assert!(b0 != b1 && mid != f0 && mid != f1, "Jill moved and the midpoint lies between");
        let wide = orch.widescreen_frame(0.5, 0).expect("wide frame");
        let fill = wide.iter().find_map(|c| match c {
            RenderCommand::FillRect { x, y, width, .. } if (*x, *y) == (jill_core::layout::GAME_AREA_X, jill_core::layout::GAME_AREA_Y) => Some(*width),
            _ => None,
        });
        assert_eq!(fill, Some(jill_core::layout::GAME_AREA_W + jill_render::WIDE_FRAMEBUFFER_WIDTH as u32 - 320));
        let count = |c: &[RenderCommand]| c.iter().filter(|c| matches!(c, RenderCommand::Blit { x, .. } if *x >= 312)).count();
        assert!(count(&wide) > count(&orch.intermediate_frame(0.5, 0).unwrap()) + 20, "cells right of the 4:3 playfield");
    }

    /// DOS engine on Ep2 and Ep3: a new game starts on the episode's first board, draws it and Jill walks.
    #[test]
    fn dos_engine_starts_episodes_two_and_three() {
        for (var, ep, shot) in [("JILL_DATA_DIR_EP2", &episode::JILL2, "dos-ep2-start.bmp"), ("JILL_DATA_DIR_EP3", &episode::JILL3, "dos-ep3-start.bmp")] {
            let Some(data) = std::env::var_os(var).map(std::path::PathBuf::from) else { continue };
            let root = test_save_store().dir_path().to_path_buf();
            let mut orch = GameOrchestrator::with_runtime(DataDirectory::new(&data), ep, super::RuntimeDir::with_root(root)).expect("orchestrator");
            orch.set_dos_engine(true);
            orch.apply_transition(ScreenTransition::Map);
            for _ in 0..60 {
                orch.tick(&ActiveInput::new());
            }
            let (_, x0, _) = orch.handler.qa_player_position().expect("dos screen");
            for _ in 0..12 {
                orch.tick(&ActiveInput::from([InputCommand::MoveRight]));
            }
            qa_shot(&orch, shot);
            let (_, x1, _) = orch.handler.qa_player_position().unwrap();
            let blits = orch.last_commands.iter().filter(|c| matches!(c, RenderCommand::Blit { .. })).count();
            assert!(x1 != x0 && blits > 150, "{var}: x {x0} -> {x1}, {blits} blits");
            assert_eq!(orch.state.health, 6, "{var}: health after initinv");
        }
    }

    /// DOS engine win: `pageview(200)` shows each board's ending pages (counter chain 200, xd...) full screen,
    /// turned by a key after 18 frames, then the high-score step (EpisodeComplete).
    #[test]
    fn dos_engine_win_shows_the_ending_pages() {
        use jill_core::ScreenHandler;
        let ep1 = real_data_dir();
        let env = |v: &str| std::env::var_os(v).map(std::path::PathBuf::from);
        let cases = [
            (ep1, &episode::JILL1, &b"50.jn1"[..], 50, vec![(0, 0), (336, 0), (672, 0), (1008, 0)]),
            (env("JILL_DATA_DIR_EP2"), &episode::JILL2, &b"20.jn2"[..], 20, vec![(0, 256), (0, 464)]),
            (env("JILL_DATA_DIR_EP3"), &episode::JILL3, &b"14.jn3"[..], 14, vec![(0, 0), (352, 0), (688, 0), (1088, 0), (1408, 0)]),
        ];
        for (data, ep, board, level, want) in cases {
            let Some(data) = data else { continue };
            let root = test_save_store().dir_path().to_path_buf();
            let mut orch = GameOrchestrator::with_runtime(DataDirectory::new(&data), ep, super::RuntimeDir::with_root(root)).expect("orchestrator");
            let mut screen = crate::screens::dos_play::DosPlayScreen::new_game(data.clone(), &orch.cache).expect("dos map");
            assert!(screen.enter_level_for_test(board, level));
            let g = screen.game_mut();
            let cp = g.objs.iter().position(|o| o.kind == jill_dos::kinds::CHECKPT && o.state == 3).expect("end checkpoint");
            (g.objs[0].x, g.objs[0].y) = (g.objs[cp].x, g.objs[cp].y);
            g.setorigin();
            let (idle, key) = (ActiveInput::new(), ActiveInput::from([InputCommand::Jump]));
            let mut state = RuntimeState::new();
            let mut seen = Vec::new();
            let mut done = false;
            for t in 0..400 {
                let input = if t % 20 == 19 { &key } else { &idle };
                let result = screen.tick(input, &mut state);
                if let Some(at) = screen.ending_at() {
                    if seen.last() != Some(&at) {
                        seen.push(at);
                    } else if seen.len() == 2 && ep.jn_ext == "JN1" {
                        orch.last_commands = result.commands.clone();
                        qa_shot(&orch, "dos-ending-ep1.bmp");
                    }
                    assert!(result.transition.is_none());
                }
                if let Some(tr) = result.transition {
                    assert!(matches!(tr, ScreenTransition::EpisodeComplete), "{tr:?}");
                    done = true;
                    break;
                }
            }
            assert_eq!(seen, want, "{}", ep.jn_ext);
            assert!(done, "{}: high scores after the last page", ep.jn_ext);
        }
    }

    /// QA helper, not a check: for episode `JILL_QA_EP` (default 1) writes slot 1 of `JILL_QA_SAVE_ROOT`/JN? with
    /// Jill half over the episode's winning checkpoint.
    #[test]
    #[ignore = "writes a QA save; run by hand"]
    fn qa_write_ending_save() {
        let Some(root) = std::env::var_os("JILL_QA_SAVE_ROOT") else { return };
        let n = std::env::var("JILL_QA_EP").ok().and_then(|v| v.parse().ok()).unwrap_or(1u8);
        let env = |v: &str| std::env::var_os(v).map(std::path::PathBuf::from);
        let (data, ep, board, level): (_, _, &[u8], i16) = match n {
            2 => (env("JILL_DATA_DIR_EP2"), &episode::JILL2, b"20.jn2", 20),
            3 => (env("JILL_DATA_DIR_EP3"), &episode::JILL3, b"14.jn3", 14),
            _ => (real_data_dir(), &episode::JILL1, b"50.jn1", 50),
        };
        let Some(data) = data else { return };
        let root = std::path::PathBuf::from(root).join(ep.jn_ext);
        let mut orch = GameOrchestrator::with_runtime(DataDirectory::new(&data), ep, super::RuntimeDir::with_root(root)).expect("orchestrator");
        orch.set_dos_engine(true);
        let mut screen = crate::screens::dos_play::DosPlayScreen::new_game(data.clone(), &orch.cache).expect("dos map");
        assert!(screen.enter_level_for_test(board, level));
        let g = screen.game_mut();
        let cp = g.objs.iter().position(|o| o.kind == jill_dos::kinds::CHECKPT && o.state == 3).expect("end checkpoint");
        (g.objs[0].x, g.objs[0].y) = (g.objs[cp].x - 8, g.objs[cp].y);
        g.setorigin();
        orch.handler = Box::new(screen);
        orch.save_to_slot(0, "ending").expect("save");
    }

    /// VGA / EGA / CGA: the same frame through each mode's tiles and palette uses only that adapter's colors.
    #[test]
    fn video_modes_draw_the_frame_in_their_own_colors() {
        use jill_render::{mode_assets, video_mode::{CGA_RGB, EGA_RGB}, VideoMode};
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        orch.set_dos_engine(true);
        orch.apply_transition(ScreenTransition::Map);
        for _ in 0..60 {
            orch.tick(&ActiveInput::new());
        }
        for (mode, name) in [(VideoMode::Vga, "mode-vga.bmp"), (VideoMode::Ega, "mode-ega.bmp"), (VideoMode::Cga, "mode-cga.bmp")] {
            orch.set_cga_display(mode == VideoMode::Cga);
            orch.tick(&ActiveInput::new());
            let (sha, palette) = mode_assets(&orch.cache().sha, &jill_core::Palette::jill_vga(), mode);
            qa_shot_with(&orch, name, &sha, &palette);
            let rgba = jill_render::render_rgba_headless(orch.last_commands(), &sha, &palette);
            let colors: std::collections::BTreeSet<[u8; 3]> = rgba.chunks(4).map(|p| [p[0], p[1], p[2]]).collect();
            match mode {
                VideoMode::Ega => assert!(colors.iter().all(|c| EGA_RGB.contains(c)) && colors.len() > 6, "{colors:?}"),
                VideoMode::Cga => assert!(colors.iter().all(|c| CGA_RGB.contains(c)) && colors.len() == 4, "{colors:?}"),
                VideoMode::Vga => assert!(colors.len() > 16),
            }
        }
    }

    /// Unit under test: hint apples (type 1 with a non-zero JN state).
    ///
    /// Invariants asserted (DOS probes `fish1`/`fish2`): eating one opens VCL
    /// text `state` in a box and gives no points; the world is frozen and
    /// arrow keys leave the box open; a fresh SHIFT closes it and Jill then
    /// walks again.
    #[test]
    fn hint_apple_opens_its_vcl_text_until_shift() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let map = orch.source_board("MAP.JN1").unwrap();
        let mut level = orch.source_board("1.JN1").unwrap();
        let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
        let (px, py) = {
            let p = &level.objects()[player];
            (p.x(), p.y())
        };
        let apple = level
            .objects()
            .iter()
            .position(|o| o.object_type() == 1 && o.state() == 3)
            .unwrap();
        level.object_mut(apple).unwrap().set_position(px, py + 16);
        level.set_save_data(1, 6, &[], 0);
        orch.saves.save_game(0, "hint", &map.to_bytes(), &level.to_bytes()).unwrap();
        orch.restore_from_slot(0).unwrap();
        let texts = |orch: &GameOrchestrator| -> Vec<String> {
            orch.last_commands
                .iter()
                .filter_map(|c| match c {
                    RenderCommand::DrawText { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        let jill_x = |orch: &GameOrchestrator| {
            JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap()).unwrap().objects()[0].x()
        };
        let idle = ActiveInput::new();
        let right = ActiveInput::from([InputCommand::MoveRight]);
        let score = orch.state.score;
        orch.tick(&idle);
        orch.tick(&idle);
        assert!(texts(&orch).iter().any(|t| t == "Reminder"), "{:?}", texts(&orch));
        qa_shot(&orch, "hint-open.bmp");
        assert_eq!(orch.state.score, score, "a hint apple gives no points");
        let x = jill_x(&orch);
        for _ in 0..6 {
            orch.tick(&right);
        }
        assert_eq!(jill_x(&orch), x, "the world is frozen under the hint");
        assert!(texts(&orch).iter().any(|t| t == "Reminder"), "arrows leave it open");
        orch.tick(&idle);
        orch.tick(&ActiveInput::from([InputCommand::Jump]));
        orch.tick(&idle);
        assert!(!texts(&orch).iter().any(|t| t == "Reminder"), "SHIFT closes it");
        for _ in 0..6 {
            orch.tick(&right);
        }
        assert!(jill_x(&orch) > x, "Jill walks again");
        qa_shot(&orch, "hint-closed.bmp");
    }

    /// Unit under test: an apple whose state names an empty VCL text.
    ///
    /// Invariant asserted: it stays a plain apple (points and health, no
    /// hint box), while a state naming a real text (7, "Fish") is a hint.
    #[test]
    fn apple_without_a_vcl_text_is_a_plain_apple() {
        use jill_core::{MessageDispatcher, MessageHandler, MessagePayload, MessageType, ObjectEntity};
        let Some(data) = real_data_dir() else { return };
        let orch = episode_playtest(&data);
        /// Records the message types the apple sends.
        struct Seen(std::sync::Arc<std::sync::Mutex<Vec<MessageType>>>);
        impl MessageHandler for Seen {
            /// Appends the message type.
            fn handle(&mut self, kind: MessageType, _payload: &MessagePayload) {
                self.0.lock().unwrap().push(kind);
            }
        }
        let touch = |state: i16| {
            let board = orch.source_board("2.JN1").unwrap();
            let mut item = board.objects().iter().find(|o| o.object_type() == 1).unwrap().clone();
            item.set_state(state);
            let mut apple = crate::entities::objects::AppleEntity::new(&item, orch.cache());
            let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut dispatcher = MessageDispatcher::new();
            for kind in [MessageType::InventoryPoint, MessageType::MessageBox] {
                dispatcher.subscribe(kind, Box::new(Seen(std::sync::Arc::clone(&seen))));
            }
            apple.on_touch(&orch.state, &mut dispatcher);
            let kinds = seen.lock().unwrap().clone();
            kinds
        };
        assert_eq!(touch(22), [MessageType::InventoryPoint]);
        assert_eq!(touch(7), [MessageType::MessageBox]);
    }

    /// Unit under test: walking across a chain on the floor (Episode 3).
    ///
    /// Invariant asserted (DOS probes `a3-b7gem`, `a3-b2walkv`): a walking
    /// Jill passes the chain without grabbing it. Board 7 from (1136, 656)
    /// with Right held reaches x 1296 in 21 steps; board 2 from (336, 712)
    /// with Left held ends at x 272, past the chain at x 304.
    #[test]
    fn walking_jill_passes_chains_like_dos() {
        let Some(data) = std::env::var_os("JILL_TEST_EP3_DATA") else { return };
        let root = test_save_store().dir_path().to_path_buf();
        let mut orch = GameOrchestrator::with_runtime(
            DataDirectory::new(std::path::PathBuf::from(data)),
            &episode::JILL3,
            super::RuntimeDir::with_root(root),
        )
        .unwrap();
        let map = orch.source_board("MAP.JN3").unwrap();
        // Board 7 carries the probe's inventory (`inv=1,3,3,3,3`): the gem
        // doors past the chain open as Jill walks into their pads.
        for (board, number, start, key, ticks, want, inventory) in [
            ("7.JN3", 7, (1136, 656), InputCommand::MoveRight, 30, 1296, &[1_u16, 3, 3, 3, 3][..]),
            ("2.JN3", 2, (336, 712), InputCommand::MoveLeft, 30, 272, &[][..]),
        ] {
            let mut level = orch.source_board(board).unwrap();
            let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
            level.object_mut(player).unwrap().set_position(start.0, start.1);
            level.set_save_data(number, 8, inventory, 0);
            orch.saves.save_game(0, "chain", &map.to_bytes(), &level.to_bytes()).unwrap();
            orch.restore_from_slot(0).unwrap();
            let input = ActiveInput::from([key]);
            let mut xs = Vec::new();
            for _ in 0..ticks {
                orch.tick(&input);
                let jn = JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap()).unwrap();
                xs.push(jn.objects()[0].x() as i32);
            }
            let reached = if want > start.0 as i32 { xs.iter().any(|&x| x >= want) } else { xs.iter().any(|&x| x <= want) };
            assert!(reached, "{board}: Jill should walk past the chain to x {want}: {xs:?}");
        }
    }

    /// Unit under test: the Episode 2 ending (board 20: `&end2.mac` stone,
    /// c0 with JN state 3, closing pages c200 at (0, 256) and c201 at
    /// (0, 464)).
    ///
    /// Invariants asserted (DOS probes `a2-end2`, `a2-endk`): with no keys
    /// pressed, the macro walks Jill from c20 onto c0 and the "Jill Has
    /// Escaped" page follows; a jump press turns to the "Jill Saves the
    /// Prince" page and another ends the run at the start menu. The old
    /// port never left board 20.
    #[test]
    fn episode_two_ending_plays_its_macro_and_pages() {
        let Some(data) = std::env::var_os("JILL_TEST_EP2_DATA") else { return };
        let root = test_save_store().dir_path().to_path_buf();
        let mut orch = GameOrchestrator::with_runtime(
            DataDirectory::new(std::path::PathBuf::from(data)),
            &episode::JILL2,
            super::RuntimeDir::with_root(root),
        )
        .unwrap();
        let map = orch.source_board("0.JN2").unwrap();
        let mut level = orch.source_board("20.JN2").unwrap();
        let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
        level.object_mut(player).unwrap().set_position(112, 112);
        level.set_save_data(20, 8, &[], 0);
        orch.saves.save_game(0, "end", &map.to_bytes(), &level.to_bytes()).unwrap();
        orch.restore_from_slot(0).unwrap();
        let shows = |orch: &GameOrchestrator, wanted: &str| {
            orch.last_commands().iter().any(|command| {
                matches!(command, RenderCommand::DrawText { text, .. } if text == wanted)
            })
        };
        let idle = ActiveInput::default();
        let mut last = (0, 0);
        let mut ended_at = None;
        for tick in 0..400 {
            orch.tick(&idle);
            if shows(&orch, "Jill Has Escaped") {
                ended_at = Some(tick);
                break;
            }
            if let Some((_, x, y)) = orch.handler.qa_player_position() {
                last = (x, y);
            }
        }
        let ended_at = ended_at.unwrap_or_else(|| panic!("no ending page; Jill last at {last:?}"));
        // The macro's last jump lands on c0 at about tick 221 in DOS; the
        // fallback would only fire at tick 255.
        assert!(ended_at < 250, "the macro should carry Jill onto c0 (ending at tick {ended_at}, Jill last at {last:?})");
        qa_shot(&orch, "ending-ep2-page1.bmp");
        let jump = ActiveInput::from([InputCommand::Jump]);
        orch.tick(&idle);
        orch.tick(&jump);
        orch.tick(&idle);
        assert!(shows(&orch, "Jill Saves the Prince"), "second page");
        qa_shot(&orch, "ending-ep2-page2.bmp");
        orch.tick(&jump);
        orch.tick(&idle);
        assert!(!shows(&orch, "Jill Saves the Prince"), "the run should end after the last page");
        assert_eq!(orch.state.score, 0, "a fresh run at the start menu");
    }

    /// Unit under test: the Episode 1 and Episode 3 endings.
    ///
    /// Invariants asserted:
    /// - Episode 1 board 50 (`&end1.mac`, entered from 2.JN1 c15): the macro
    ///   plays from Jill's start at (96, 912) and the first closing page
    ///   (c200 at (0, 0)) follows, even though the replay does not reach the
    ///   ending stone (DOS drifted on it too, probe `a1-end1`); four pages
    ///   then end the run.
    /// - Episode 3 board 14: Jill on the ending stone c0 (1344, 768) opens
    ///   the "Jill meets the prince." page.
    ///
    /// The old port had no ending in either episode.
    #[test]
    fn episode_one_and_three_endings_show_their_pages() {
        let shows = |orch: &GameOrchestrator, wanted: &str| {
            orch.last_commands().iter().any(|command| {
                matches!(command, RenderCommand::DrawText { text, .. } if text == wanted)
            })
        };
        let idle = ActiveInput::default();
        let jump = ActiveInput::from([InputCommand::Jump]);
        if let Some(data) = real_data_dir() {
            let mut orch = episode_playtest(&data);
            let map = orch.source_board("MAP.JN1").unwrap();
            let mut level = orch.source_board("50.JN1").unwrap();
            level.set_save_data(15, 8, &[], 0);
            orch.saves.save_game(0, "end", &map.to_bytes(), &level.to_bytes()).unwrap();
            orch.restore_from_slot(0).unwrap();
            let first = (0..900).find(|_| {
                orch.tick(&idle);
                shows(&orch, "FIVE HUNDRED MILES AWAY FROM")
            });
            assert!(first.is_some(), "Episode 1 should reach its closing pages");
            qa_shot(&orch, "ending-ep1-page1.bmp");
            for page in 0..4 {
                assert!(orch.handler.qa_player_position().is_none(), "page {page}");
                orch.tick(&jump);
                orch.tick(&idle);
            }
            assert!(!shows(&orch, "FIVE HUNDRED MILES AWAY FROM"), "the run should end after page 4");
        }
        if let Some(data) = std::env::var_os("JILL_TEST_EP3_DATA") {
            let root = test_save_store().dir_path().to_path_buf();
            let mut orch = GameOrchestrator::with_runtime(
                DataDirectory::new(std::path::PathBuf::from(data)),
                &episode::JILL3,
                super::RuntimeDir::with_root(root),
            )
            .unwrap();
            let map = orch.source_board("MAP.JN3").unwrap();
            let mut level = orch.source_board("14.JN3").unwrap();
            let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
            level.object_mut(player).unwrap().set_position(1344, 752);
            level.set_save_data(15, 8, &[], 0);
            orch.saves.save_game(0, "end", &map.to_bytes(), &level.to_bytes()).unwrap();
            orch.restore_from_slot(0).unwrap();
            let first = (0..20).find(|_| {
                orch.tick(&idle);
                shows(&orch, "Jill meets the prince.")
            });
            assert!(first.is_some(), "Episode 3 should open its closing pages on c0");
            qa_shot(&orch, "ending-ep3-page1.bmp");
        }
    }

    /// Unit under test: the death restart of a restored level.
    ///
    /// Invariants asserted (DOS probes `a3-s0C`, `a3-b4water`, `a2-water2`):
    /// after restoring a save made away from the entrance, a death restarts
    /// Jill at the stage's entrance checkpoint, (1696, 976) on Episode 3
    /// board 2, (1120, 16) on board 4 and (432, 272) on Episode 2 board 11,
    /// not at the save position. The old port respawned at the save point,
    /// which looped deaths for a save made beside a hazard.
    #[test]
    fn restored_level_respawns_at_the_stage_entrance() {
        let cases = [
            ("JILL_TEST_EP3_DATA", &episode::JILL3, "MAP.JN3", "2.JN3", 2, (960, 128), (1696, 976)),
            ("JILL_TEST_EP3_DATA", &episode::JILL3, "MAP.JN3", "4.JN3", 4, (960, 128), (1120, 16)),
            ("JILL_TEST_EP2_DATA", &episode::JILL2, "0.JN2", "11.JN2", 11, (688, 560), (432, 272)),
        ];
        for (var, ep, map_file, board, number, saved_at, respawn) in cases {
            let Some(data) = std::env::var_os(var) else { continue };
            let root = test_save_store().dir_path().to_path_buf();
            let mut orch = GameOrchestrator::with_runtime(
                DataDirectory::new(std::path::PathBuf::from(data)),
                ep,
                super::RuntimeDir::with_root(root),
            )
            .unwrap();
            let map = orch.source_board(map_file).unwrap();
            let mut level = orch.source_board(board).unwrap();
            let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
            level.object_mut(player).unwrap().set_position(saved_at.0, saved_at.1);
            level.set_save_data(number, 8, &[], 0);
            orch.saves.save_game(0, "respawn", &map.to_bytes(), &level.to_bytes()).unwrap();
            orch.restore_from_slot(0).unwrap();
            let jill = |orch: &GameOrchestrator| {
                let jn = JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap()).unwrap();
                (jn.objects()[0].x() as i32, jn.objects()[0].y() as i32)
            };
            assert_eq!(jill(&orch), (i32::from(saved_at.0), i32::from(saved_at.1)), "{board}: the restore itself keeps the save position");
            orch.apply_transition(ScreenTransition::RestartLevel);
            assert_eq!(jill(&orch), respawn, "{board}: respawn point after a death");
        }
    }

    /// Unit under test: the board 10 boulder trap (Episode 2 stage 10,
    /// switch #21 at (1088, 64)).
    ///
    /// Invariants asserted (DOS probe `a2-boulder1`, Jill restored at
    /// (1088, 48), Down on the switch, then walking left): once the switch drops the bridge, the boulder at
    /// (1120, 16) falls straight through the hole to y 96 and then rolls
    /// between x 1072 and 1120 without leaving that pit. The old port
    /// drifted while falling, missed the hole and rolled on to kill Jill.
    #[test]
    fn board_ten_boulder_drops_into_its_pit() {
        let Some(data) = std::env::var_os("JILL_TEST_EP2_DATA") else { return };
        let root = test_save_store().dir_path().to_path_buf();
        let mut orch = GameOrchestrator::with_runtime(
            DataDirectory::new(std::path::PathBuf::from(data)),
            &episode::JILL2,
            super::RuntimeDir::with_root(root),
        )
        .unwrap();
        let map = orch.source_board("0.JN2").unwrap();
        let mut level = orch.source_board("10.JN2").unwrap();
        let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
        level.object_mut(player).unwrap().set_position(1088, 48);
        level.set_save_data(10, 8, &[], 0);
        orch.saves.save_game(0, "boulder", &map.to_bytes(), &level.to_bytes()).unwrap();
        orch.restore_from_slot(0).unwrap();
        let mut path = Vec::new();
        for tick in 0..120 {
            let input = match tick {
                2..5 => ActiveInput::from([InputCommand::Duck]),
                8..20 => ActiveInput::from([InputCommand::MoveLeft]),
                _ => ActiveInput::default(),
            };
            orch.tick(&input);
            let jn = JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap()).unwrap();
            let rock = jn
                .objects()
                .iter()
                .filter(|o| o.object_type() == 35)
                .map(|o| (o.x() as i32, o.y() as i32))
                .min_by_key(|&(x, _)| (x - 1120).abs())
                .unwrap();
            path.push(rock);
        }
        assert!(path.iter().any(|&(_, y)| y == 96), "boulder should reach the pit floor: {path:?}");
        assert!(
            path.iter().all(|&(x, y)| (1072..=1120).contains(&x) && y <= 96),
            "boulder should stay in its pit: {path:?}"
        );
    }

    /// Unit under test: BLINK platforms (Episode 2 board 3) on the level-wide
    /// blink clock.
    ///
    /// Invariants asserted: Jill restored standing on a BLINK cell at
    /// (560, 896) stays put while the blocks are drawn and falls once they
    /// vanish, about 64 ticks in (DOS probe `a2-blink1`). The old port made
    /// them open air from the first tick.
    #[test]
    fn blink_platform_holds_jill_until_it_vanishes() {
        let Some(data) = std::env::var_os("JILL_TEST_EP2_DATA") else { return };
        let root = test_save_store().dir_path().to_path_buf();
        let mut orch = GameOrchestrator::with_runtime(
            DataDirectory::new(std::path::PathBuf::from(data)),
            &episode::JILL2,
            super::RuntimeDir::with_root(root),
        )
        .unwrap();
        let map = orch.source_board("0.JN2").unwrap();
        let mut level = orch.source_board("3.JN2").unwrap();
        let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
        level.object_mut(player).unwrap().set_position(560, 896);
        level.set_save_data(3, 8, &[], 0);
        orch.saves.save_game(0, "blink", &map.to_bytes(), &level.to_bytes()).unwrap();
        orch.restore_from_slot(0).unwrap();
        let input = ActiveInput::default();
        let mut ys = Vec::new();
        for _ in 0..100 {
            orch.tick(&input);
            let jn = JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap()).unwrap();
            ys.push(jn.objects()[0].y() as i32);
        }
        assert!(ys[..55].iter().all(|&y| y == 896), "Jill should stand on the BLINK blocks: {ys:?}");
        assert!(ys[90] > 896, "Jill should fall once the BLINK blocks vanish: {ys:?}");
    }

    /// Unit under test: the stage 9 route pieces for the firebird (board 6).
    ///
    /// Invariants asserted: the bird picks up a key (the four keys at the top
    /// of the shaft are the route), opens a locked door from its pad with
    /// that key, and turns back into a 16 x 32 Jill, feet in place, on the
    /// Jill token at (1376, 608) past the doors.
    #[test]
    fn firebird_collects_keys_opens_doors_and_turns_back() {
        let Some(data) = real_data_dir() else { return };
        let run = |at: (u16, u16), inventory: &[u16], input: ActiveInput| {
            let mut orch = episode_playtest(&data);
            let map = orch.source_board("MAP.JN1").unwrap();
            let mut level = orch.source_board("6.JN1").unwrap();
            let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
            let p = level.object_mut(player).unwrap();
            p.set_object_type(56);
            p.set_dimensions(16, 16);
            p.set_position(at.0, at.1);
            level.set_save_data(9, 8, inventory, 0);
            orch.saves.save_game(0, "bird", &map.to_bytes(), &level.to_bytes()).unwrap();
            orch.restore_from_slot(0).unwrap();
            for _ in 0..3 {
                orch.tick(&input);
            }
            let jn = JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap()).unwrap();
            (orch.state.inventory.clone(), jn)
        };
        let (inventory, _) = run((960, 144), &[], ActiveInput::new());
        assert_eq!(inventory, [jill_core::InventoryObject::RedKey]);
        let (inventory, jn) = run((1232, 560), &[1], ActiveInput::new());
        assert!(inventory.is_empty());
        assert_eq!(jn.background().map_code(78, 34), Some(0), "door 3 opened");
        let (_, jn) = run((1376, 608), &[], ActiveInput::new());
        let p = &jn.objects()[0];
        assert_eq!((p.object_type(), p.width(), p.height()), (0, 16, 32));
        assert!((624..=628).contains(&(p.y() + p.height())), "feet stay where the bird's were: {}", p.y() + p.height());
    }

    /// Unit under test: restoring a save made by an earlier build that took
    /// the stage 9 firebird token into the inventory (a playtester's slot 1: Jill
    /// at (1120, 560), token gone, item 5 held).
    ///
    /// Invariant asserted: the restore puts the token back and drops the
    /// item, and stepping left onto it turns Jill into the bird.
    #[test]
    fn save_that_lost_the_firebird_token_gets_it_back() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        let map = orch.source_board("MAP.JN1").unwrap();
        let mut level = orch.source_board("6.JN1").unwrap();
        let objects: Vec<_> = level
            .objects()
            .iter()
            .filter(|o| !(o.object_type() == 28 && o.counter() == 5 && o.x() == 1104))
            .cloned()
            .collect();
        level.set_objects(objects);
        let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
        level.object_mut(player).unwrap().set_position(1120, 560);
        level.set_save_data(9, 3, &[2, 5, 8], 0);
        orch.saves.save_game(0, "old", &map.to_bytes(), &level.to_bytes()).unwrap();
        orch.restore_from_slot(0).unwrap();
        assert!(!orch.state.inventory.contains(&jill_core::InventoryObject::Firebird));
        let left = ActiveInput::from([InputCommand::MoveLeft]);
        for _ in 0..6 {
            orch.tick(&left);
        }
        let jn = JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap()).unwrap();
        assert_eq!(jn.objects()[0].object_type(), 56, "Jill turned into the bird");
    }

    /// DOS engine: a save from an older build that used up the firebird token (a playtester's slot 1, stage 9) gets it back on restore.
    /// JILL_BIRD_FIXTURE=<state dir> replays a real slot 1 (JN1/JN1SAVE.0) instead of the rebuilt one.
    #[test]
    fn dos_engine_restore_returns_a_lost_firebird_token() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = episode_playtest(&data);
        orch.set_dos_engine(true);
        let (map, level) = if let Some(dir) = std::env::var_os("JILL_BIRD_FIXTURE") {
            let dir = std::path::Path::new(&dir).join("JN1");
            (std::fs::read(dir.join("JN1SAVEM.0")).unwrap(), std::fs::read(dir.join("JN1SAVE.0")).unwrap())
        } else {
            let map = orch.source_board("MAP.JN1").unwrap();
            let mut level = orch.source_board("6.JN1").unwrap();
            let objects: Vec<_> = level.objects().iter().filter(|o| !(o.object_type() == 28 && o.counter() == 5)).cloned().collect();
            level.set_objects(objects);
            let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
            level.object_mut(player).unwrap().set_position(1120, 560);
            level.set_save_data(9, 3, &[2, 5, 8], 0);
            (map.to_bytes(), level.to_bytes())
        };
        orch.saves.save_game(0, "old", &map, &level).unwrap();
        orch.restore_from_slot(0).unwrap();
        let jn = JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap()).unwrap();
        let tokens: Vec<_> = jn.objects().iter().filter(|o| o.object_type() == 28 && o.counter() == 5).map(|o| (o.x(), o.y())).collect();
        let jill = (jn.objects()[0].x(), jn.objects()[0].y());
        eprintln!("jill {jill:?} firebird tokens {tokens:?} inv {:?}", jn.save_data().inventory());
        orch.tick(&ActiveInput::new());
        qa_shot(&orch, "dos-slot1-restored.bmp");
        assert!(!tokens.is_empty(), "the firebird token is back on the board");
        assert!(!jn.save_data().inventory().contains(&5), "DOS never holds the firebird as an item");
        let left = ActiveInput::from([InputCommand::MoveLeft]);
        for _ in 0..8 {
            orch.tick(&left);
        }
        let jn = JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap()).unwrap();
        assert_eq!(jn.objects()[0].object_type(), 56, "stepping onto the token turns Jill into the bird");
        orch.tick(&ActiveInput::new());
        assert!(panel_texts(&orch).iter().any(|t| t == "flap"), "the panel reads SHIFT FLAP for the bird");
        qa_shot(&orch, "dos-slot1-bird.bmp");
    }

    /// Test helper: the control-panel texts of the last frame.
    fn panel_texts(orch: &GameOrchestrator) -> Vec<String> {
        orch.last_commands
            .iter()
            .filter_map(|c| match c {
                RenderCommand::DrawText { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// Test helper: restores Episode 1 board `board` as stage `stage` with
    /// the player at `at`, after `edit` has changed the board's objects.
    fn restore_board(
        data: &std::path::Path,
        board: &str,
        stage: u16,
        at: (u16, u16),
        edit: impl FnOnce(&mut JnFile),
    ) -> GameOrchestrator {
        let mut orch = episode_playtest(data);
        let map = orch.source_board("MAP.JN1").unwrap();
        let mut level = orch.source_board(board).unwrap();
        let player = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
        level.object_mut(player).unwrap().set_position(at.0, at.1);
        edit(&mut level);
        level.set_save_data(stage, 8, &[], 0);
        orch.saves.save_game(0, "form", &map.to_bytes(), &level.to_bytes()).unwrap();
        orch.restore_from_slot(0).unwrap();
        orch
    }

    /// Test helper: the live player record `(type, x, y, w, h)`.
    fn live_form(orch: &GameOrchestrator) -> (u8, u16, u16, u16, u16) {
        let jn = JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap()).unwrap();
        let p = jn.objects()[0].clone();
        (p.object_type(), p.x(), p.y(), p.width(), p.height())
    }

    /// Test helper: moves board 9's hint apple at (1072, 984) out of the
    /// way, since eating it opens a box that stops play (DOS `fish1`).
    fn move_hint_apple(level: &mut JnFile) {
        if let Some(i) = level.objects().iter().position(|o| o.object_type() == 1 && o.x() == 1072 && o.y() == 984) {
            level.object_mut(i).unwrap().set_position(16, 16);
        }
    }

    /// Unit under test: the fish token on board 9 (type 28, counter 7, at
    /// (976, 944)) and the fish's swimming.
    ///
    /// Invariants asserted, from DOS probes `fish1`, `f-fish3`, `f-sinkB`,
    /// `f-anim`: touching the token turns the player into type 54, 24 x 16
    /// at (976, 952), token left in place, nothing in the inventory, panel
    /// SHIFT SWIM / ALT SHOOT; half out of the water it sinks 2, 4, 6, 8 px
    /// a tick to the floor at 992; a SHIFT press kicks it up 2 and it drifts
    /// back (990, 989, 989, 990, 992); Right swims 8 px a tick; holding Up
    /// rises 1 px a tick faster to the surface, falls back out of the air
    /// 2 px a tick faster, and turns round in the water; ALT fires a type 63
    /// bullet from x - 8 at 8 px a tick; the save holds type 54 and
    /// restoring it gives the fish back.
    #[test]
    fn fish_token_turns_jill_into_the_fish_like_dos() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = restore_board(&data, "9.JN1", 9, (976, 936), move_hint_apple);
        let idle = ActiveInput::new();
        let mut ticks = 0;
        while live_form(&orch).0 != 54 && ticks < 4 {
            orch.tick(&idle);
            ticks += 1;
        }
        assert_eq!(live_form(&orch), (54, 976, 952, 24, 16));
        assert!(orch.state.inventory.is_empty(), "{:?}", orch.state.inventory);
        let jn = JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap()).unwrap();
        assert!(jn.objects().iter().any(|o| o.object_type() == 28 && o.counter() == 7 && o.x() == 976));
        orch.tick(&idle);
        let panel = panel_texts(&orch);
        assert!(panel.iter().any(|t| t == "swim") && panel.iter().any(|t| t == "shoot"), "{panel:?}");
        qa_shot(&orch, "fish.bmp");
        let mut ys = vec![live_form(&orch).2];
        for _ in 0..7 {
            orch.tick(&idle);
            ys.push(live_form(&orch).2);
        }
        assert_eq!(ys, [954, 958, 964, 972, 980, 988, 992, 992]);
        let shift = ActiveInput::from([InputCommand::Jump]);
        let mut ys = Vec::new();
        for t in 0..8 {
            orch.tick(if t < 3 { &shift } else { &idle });
            ys.push(live_form(&orch).2);
        }
        assert_eq!(ys, [990, 989, 989, 990, 992, 992, 992, 992]);
        let right = ActiveInput::from([InputCommand::MoveRight]);
        let mut xs = Vec::new();
        for _ in 0..16 {
            orch.tick(&right);
            xs.push(live_form(&orch).1);
        }
        assert_eq!(xs[..3], [984, 992, 1000]);
        assert_eq!(xs[15], 1104);
        orch.tick(&idle);
        let up = ActiveInput::from([InputCommand::Up]);
        let mut ys = Vec::new();
        for _ in 0..20 {
            orch.tick(&up);
            ys.push(live_form(&orch).2);
        }
        assert_eq!(
            ys,
            [992, 991, 989, 986, 982, 977, 971, 967, 965, 965, 967, 971, 977, 981, 983, 983, 982, 980, 977, 973]
        );
        for _ in 0..12 {
            orch.tick(&idle);
        }
        let (_, fx, fy, _, _) = live_form(&orch);
        orch.tick(&ActiveInput::from([InputCommand::ThrowItem]));
        let shots = |orch: &GameOrchestrator| -> Vec<(u16, u16, i16)> {
            JnFile::from_bytes(orch.handler.snapshot_jn_bytes(&orch.state).unwrap())
                .unwrap()
                .objects()
                .iter()
                .filter(|o| o.object_type() == 63)
                .map(|o| (o.x(), o.y(), o.x_speed()))
                .collect()
        };
        assert_eq!(shots(&orch), [(fx - 8, fy, 8)]);
        orch.tick(&ActiveInput::from([InputCommand::ThrowItem]));
        assert_eq!(shots(&orch), [(fx, fy, 8)], "one shot per press");
        orch.save_to_slot(1, "FISH").unwrap();
        let (_, saved) = orch.saves.load_game(1).unwrap();
        let saved = JnFile::from_bytes(saved).unwrap();
        let p = &saved.objects()[0];
        assert_eq!((p.object_type(), p.width(), p.height()), (54, 24, 16));
        orch.restore_from_slot(1).unwrap();
        orch.tick(&idle);
        assert_eq!(live_form(&orch).0, 54, "restoring the save gives the fish back");
        let panel = panel_texts(&orch);
        assert!(panel.iter().any(|t| t == "swim"), "{panel:?}");
    }

    /// Unit under test: the fish meets the water's edge and the Jill token.
    ///
    /// Invariants asserted, from DOS probes `f-out` and `f-fishback`: in the
    /// left shaft of board 9 (water x 816..848) the fish cannot swim into
    /// the dry cells beside it, and sinks 1, 2, 2 px a tick; touching a Jill
    /// token in the water turns it back into a 16 x 32 Jill centred on the
    /// fish's box, feet where its were.
    #[test]
    fn fish_stays_in_the_water_and_turns_back_on_the_jill_token() {
        let Some(data) = real_data_dir() else { return };
        let as_fish = |level: &mut JnFile| {
            move_hint_apple(level);
            let p = level.objects().iter().position(|o| o.object_type() == 0).unwrap();
            let p = level.object_mut(p).unwrap();
            p.set_object_type(54);
            p.set_dimensions(24, 16);
        };
        let mut orch = restore_board(&data, "9.JN1", 9, (816, 880), as_fish);
        let left = ActiveInput::from([InputCommand::MoveLeft]);
        let mut seen = Vec::new();
        for _ in 0..3 {
            orch.tick(&left);
            seen.push((live_form(&orch).1, live_form(&orch).2));
        }
        assert_eq!(seen, [(816, 881), (816, 883), (816, 885)]);
        let mut orch = restore_board(&data, "9.JN1", 9, (1060, 992), |level| {
            as_fish(level);
            let token = level
                .objects()
                .iter()
                .position(|o| o.object_type() == 28 && o.counter() == 0 && o.x() == 1056)
                .unwrap();
            level.object_mut(token).unwrap().set_position(1092, 992);
        });
        let right = ActiveInput::from([InputCommand::MoveRight]);
        let mut ticks = 0;
        while live_form(&orch).0 == 54 && ticks < 6 {
            orch.tick(&right);
            ticks += 1;
        }
        let (kind, x, y, w, h) = live_form(&orch);
        assert_eq!((kind, w, h), (0, 16, 32));
        assert_eq!((x, y + h), (1080, 1008), "Jill centred on the fish, feet on its floor");
    }

    /// Unit under test: the frog token on board 4 (type 28, counter 4, at
    /// (1600, 756)) and the frog's hopping.
    ///
    /// Invariants asserted, from DOS probes `f-frog1`, `f-frog2`,
    /// `f-frogback`: the player becomes type 57, 14 x 10 at (1600, 790),
    /// panel SHIFT HOP / ALT LEAP; it hops by itself (yd -8, +1 a tick) along
    /// 782, 775, ..., 754, 754, ..., 790 and hops again; SHIFT or ALT held at
    /// take-off leaps (yd -12) and stops dead under the ceiling at 740;
    /// Right moves 4, 4, then 8 px a tick and holds short of the wall at
    /// 1664; the save holds type 57, 14 x 10, and restores the frog; a Jill
    /// token turns it back into a 16 x 32 Jill at the frog's x with her feet
    /// where the frog's were.
    #[test]
    fn frog_token_turns_jill_into_the_frog_like_dos() {
        let Some(data) = real_data_dir() else { return };
        let mut orch = restore_board(&data, "4.JN1", 4, (1600, 768), |_| {});
        let idle = ActiveInput::new();
        let mut ticks = 0;
        while live_form(&orch).0 != 57 && ticks < 4 {
            orch.tick(&idle);
            ticks += 1;
        }
        assert_eq!(live_form(&orch), (57, 1600, 790, 14, 10));
        let mut ys = Vec::new();
        for _ in 0..18 {
            orch.tick(&idle);
            ys.push(live_form(&orch).2);
        }
        assert_eq!(
            ys,
            [782, 775, 769, 764, 760, 757, 755, 754, 754, 755, 757, 760, 764, 769, 775, 782, 790, 782]
        );
        let panel = panel_texts(&orch);
        assert!(panel.iter().any(|t| t == "hop") && panel.iter().any(|t| t == "leap"), "{panel:?}");
        qa_shot(&orch, "frog.bmp");
        for _ in 0..16 {
            orch.tick(&idle);
        }
        assert_eq!(live_form(&orch).2, 790, "landed again");
        let alt = ActiveInput::from([InputCommand::ThrowItem]);
        let mut ys = Vec::new();
        for _ in 0..17 {
            orch.tick(&alt);
            ys.push(live_form(&orch).2);
        }
        assert_eq!(ys, [778, 767, 757, 748, 740, 740, 741, 743, 746, 750, 755, 761, 768, 776, 785, 790, 778]);
        let right = ActiveInput::from([InputCommand::MoveRight]);
        let mut xs = Vec::new();
        for _ in 0..8 {
            orch.tick(&right);
            xs.push(live_form(&orch).1);
        }
        assert_eq!(xs, [1604, 1608, 1616, 1624, 1632, 1640, 1648, 1648]);
        orch.save_to_slot(1, "FROG").unwrap();
        let (_, saved) = orch.saves.load_game(1).unwrap();
        let saved = JnFile::from_bytes(saved).unwrap();
        let p = &saved.objects()[0];
        assert_eq!((p.object_type(), p.width(), p.height()), (57, 14, 10));
        orch.restore_from_slot(1).unwrap();
        orch.tick(&idle);
        let (kind, _, _, w, h) = live_form(&orch);
        assert_eq!((kind, w, h), (57, 14, 10), "restoring the save gives the frog back");

        let mut orch = restore_board(&data, "4.JN1", 4, (1600, 768), |level| {
            let i = level.objects().iter().position(|o| o.object_type() == 25 && o.x() == 1568).unwrap();
            let token = level.object_mut(i).unwrap();
            token.set_object_type(28);
            token.set_position(1640, 784);
            token.set_counter(0);
        });
        let mut ticks = 0;
        while live_form(&orch).0 != 57 && ticks < 4 {
            orch.tick(&idle);
            ticks += 1;
        }
        let mut ticks = 0;
        while live_form(&orch).0 == 57 && ticks < 24 {
            orch.tick(&right);
            ticks += 1;
        }
        // The frog, held at x 1648 by the wall, falls onto the token at
        // y 775 (feet 785); Jill stands at 1648 with her feet at 785. DOS
        // (`f-frogback`, a different key timing) also gave Jill y 753.
        assert_eq!(live_form(&orch), (0, 1648, 753, 16, 32), "the Jill token turns the frog back");
    }
    /// Comparison harness, port side: replays `JILL_SCENARIO` (scenario JSON) from the DOS run's fixture and writes `port.jsonl`.
    /// Gamecount and seed come from the DOS log's "pre" line; inputs change at the listed ticks (DOS `scenario_dos.py`).
    #[test]
    #[ignore = "needs a DOS run: work/claude-scripts/scenario.ps1"]
    fn dos_scenario_replay() {
        use jill_core::screen::ScreenHandler;
        let Some(data) = real_data_dir() else { return };
        let Some(path) = std::env::var_os("JILL_SCENARIO") else { return };
        let sc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let out = std::path::Path::new(&std::env::var_os("JILL_SCENARIO_OUT").unwrap()).join(sc["name"].as_str().unwrap());
        // Scenario "ep" (default 1); JILL_DATA_DIR is that episode's data copy.
        let ep = sc["ep"].as_u64().unwrap_or(1);
        let level = std::fs::read(out.join(format!("fixture/JN{ep}SAVE.0"))).unwrap();
        let map = std::fs::read(out.join(format!("fixture/JN{ep}SAVEM.0"))).unwrap();
        let dos = std::fs::read_to_string(out.join("dos.jsonl")).unwrap();
        let pre: serde_json::Value = serde_json::from_str(dos.lines().next().unwrap()).unwrap();
        let episode = match ep {
            2 => &episode::JILL2,
            3 => &episode::JILL3,
            _ => &episode::JILL1,
        };
        let mut orch = GameOrchestrator::with_runtime(DataDirectory::new(&data), episode, super::RuntimeDir::with_root(test_save_store().dir_path().to_path_buf())).expect("start isolated episode playtest");
        let mut screen = crate::screens::dos_play::DosPlayScreen::restore(data.clone(), &orch.cache, &level, (map != level).then_some(map), false).expect("restore");
        let mut inputs = std::collections::BTreeMap::new();
        for step in sc["inputs"].as_array().unwrap() {
            let keys: Vec<InputCommand> = step[1].as_array().unwrap().iter().map(|k| match k.as_str().unwrap() {
                "left" => InputCommand::MoveLeft,
                "right" => InputCommand::MoveRight,
                "up" => InputCommand::Up,
                "down" => InputCommand::Duck,
                "jump" => InputCommand::Jump,
                "fire" => InputCommand::ThrowItem,
                other => panic!("unknown key {other}"),
            }).collect();
            inputs.insert(step[0].as_u64().unwrap(), ActiveInput::from_iter(keys));
        }
        let row = |g: &jill_dos::Game, tick: serde_json::Value, snd: Vec<i16>| {
            let o: Vec<_> = g.objs[..g.numobjs.max(0) as usize].iter().map(|o| serde_json::json!([o.kind, o.x, o.y, o.xd, o.yd, o.xl, o.yl, o.state, o.substate, o.statecount, o.counter, o.info1, o.zaphold])).collect();
            let inv = &g.pl.inv[..g.pl.numinv.clamp(0, 16) as usize];
            serde_json::json!({"tick": tick, "g": g.gamecount, "seed": g.seed, "n": g.numobjs, "o": o, "pl": [g.pl.level, g.pl.health, inv, g.pl.score], "snd": snd, "vp": [g.vp.x0, g.vp.y0]})
        };
        let mut lines = Vec::new();
        let (mut audio, mut pending): (Vec<Vec<(usize, i16)>>, Vec<(usize, i16)>) = (Vec::new(), Vec::new());
        let shots: Vec<u64> = sc["shots"].as_array().map(|a| a.iter().filter_map(serde_json::Value::as_u64).collect()).unwrap_or_default();
        let (mut held, mut tick, mut started) = (ActiveInput::new(), 0u64, false);
        // DOS can run more than one tick before its first logged row (Ep3: gamecount pre 0, tick 0 at 2): run those idle first.
        let first_g = dos.lines().nth(1).and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok()).and_then(|r| r["g"].as_u64()).unwrap_or(0);
        let mut lead = first_g.wrapping_sub(pre["g"].as_u64().unwrap()).saturating_sub(1) as u16;
        let mut led = false;
        for _ in 0..2000 {
            if !started && !led {
                let g = screen.game_mut();
                g.gamecount = pre["g"].as_u64().unwrap() as u16;
                g.seed = pre["seed"].as_u64().unwrap() as u32;
                if lines.is_empty() {
                    lines.push(row(g, "pre".into(), Vec::new()));
                }
            } else if let Some(i) = inputs.get(&tick) {
                held = i.clone();
            }
            let before = screen.game_mut().gamecount;
            let idle = ActiveInput::new();
            let result = screen.tick(if started { &held } else { &idle }, &mut orch.state);
            // What the screen hands the host; anything before the first tick (restore touch pass) joins tick 0.
            pending.extend(result.sound_events.iter().filter_map(|e| match *e {
                jill_core::SoundEvent::Vcl { index, pri } => Some((index, pri)),
                _ => None,
            }));
            let g = screen.game_mut();
            if g.gamecount == before {
                continue;
            }
            if lead > 0 && lead < 8 {
                lead -= 1;
                led = true;
                continue;
            }
            started = true;
            // Requests now; replaced below by what the channel started (DOS logs played slots, after mirrortab and priority).
            let snd = pending.iter().map(|&(n, _)| n as i16).collect();
            lines.push(row(g, tick.into(), snd));
            audio.push(std::mem::take(&mut pending));
            if shots.contains(&tick) {
                // This tick's whole frame (host panel layer as GameOrchestrator::tick builds it, then the screen), 320x200 PPM.
                let mut frame = crate::status_bar::status_bar_commands();
                if ep != 1 {
                    crate::status_bar::show_episode_title(&mut frame, ep as u8);
                }
                if orch.state.player_form != jill_core::PlayerForm::Jill {
                    crate::status_bar::show_player_form_controls(&mut frame, orch.state.player_form);
                } else if orch.state.inventory.contains(&InventoryObject::Blade) {
                    crate::status_bar::show_blade_weapon(&mut frame);
                } else if !orch.state.inventory.contains(&InventoryObject::Knife) {
                    crate::status_bar::hide_weapon_action(&mut frame);
                }
                frame.extend(result.commands.iter().cloned());
                let rgba = jill_render::render_rgba_headless(&frame, &orch.cache.sha, &jill_core::Palette::jill_vga());
                let mut ppm = b"P6 320 200 255\n".to_vec();
                ppm.extend(rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
                std::fs::write(out.join(format!("port-{tick:04}.ppm")), ppm).unwrap();
                // The same tick at 75% view zoom (port option; no DOS equivalent, checked by eye).
                if let Some(z) = screen.zoom_frame(&frame, 1.0, false, jill_core::ZoomScale::default()) {
                    let (rgba, w, h) = jill_render::render_zoom_rgba_headless(&z, &orch.cache.sha, &jill_core::Palette::jill_vga());
                    let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
                    ppm.extend(rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
                    std::fs::write(out.join(format!("port-zoom-{tick:04}.ppm")), ppm).unwrap();
                }
                // The same tick in 16:9 widescreen, at 100% and at 75% view zoom (screenshots; checked by eye).
                if let Some(wide) = screen.widescreen_frame(&frame, 1.0, 0) {
                    let w = jill_render::WIDE_FRAMEBUFFER_WIDTH;
                    let rgba = jill_render::render_rgba_headless_width(&wide, &orch.cache.sha, &jill_core::Palette::jill_vga(), w);
                    let mut ppm = format!("P6 {w} 200 255\n").into_bytes();
                    ppm.extend(rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
                    std::fs::write(out.join(format!("port-wide-{tick:04}.ppm")), ppm).unwrap();
                }
                if let Some(z) = screen.zoom_frame(&frame, 1.0, true, jill_core::ZoomScale::for_hud((4, 5))) {
                    let (rgba, w, h) = jill_render::render_zoom_rgba_headless(&z, &orch.cache.sha, &jill_core::Palette::jill_vga());
                    let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
                    ppm.extend(rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
                    std::fs::write(out.join(format!("port-zoomwide-{tick:04}.ppm")), ppm).unwrap();
                }
                // The map at this tick (u16 LE per cell, redraw bits kept), for the cell compare against dos-map-NNNN.bin.
                let map: Vec<u8> = screen.game_mut().bd.iter().flat_map(|c| c.to_le_bytes()).collect();
                std::fs::write(out.join(format!("port-map-{tick:04}.bin")), map).unwrap();
                // The smoothed in-between pictures the live game shows after this tick (no DOS equivalent; checked by eye).
                for (k, phase) in [0.25, 0.5, 0.75].into_iter().enumerate() {
                    let dir = i32::from(held.contains(&InputCommand::MoveRight)) - i32::from(held.contains(&InputCommand::MoveLeft));
                    if let Some(mid) = screen.intermediate_frame(&result.commands, phase, dir) {
                        let rgba = jill_render::render_rgba_headless(&mid, &orch.cache.sha, &jill_core::Palette::jill_vga());
                        let mut ppm = b"P6 320 200 255\n".to_vec();
                        ppm.extend(rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
                        std::fs::write(out.join(format!("port-{tick:04}-{k}.ppm")), ppm).unwrap();
                    }
                }
            }
            tick += 1;
            if tick >= sc["ticks"].as_u64().unwrap() {
                break;
            }
        }
        // The digital channel as the backend plays it, one game tick per episode tick (Ep1 WORX 1193182 / 61440 Hz, Ep2/3 BIOS 1193182 / 65536 Hz).
        let vcl = VclFile::from_bytes(std::fs::read(data.join(format!("JILL{ep}.VCL"))).unwrap()).unwrap();
        let format = jill_audio::VocFormat::for_episode(ep as u8);
        let (pcm, started) = jill_audio::render_vcl_ticks(&vcl, &audio, 1e9 / crate::tick_interval(ep as u8).as_nanos() as f64, format);
        for (line, now) in lines.iter_mut().skip(1).zip(started) {
            line["snd"] = serde_json::json!(now);
        }
        let text: Vec<String> = lines.iter().map(serde_json::Value::to_string).collect();
        std::fs::write(out.join("port.jsonl"), text.join("\n") + "\n").unwrap();
        // The map snapshot held while in a stage (DOS writes it to the file TEMP).
        if let Some(temp) = screen.map_jn_bytes() {
            std::fs::write(out.join("port-TEMP"), temp).unwrap();
        }
        let bytes = (pcm.len() * 2) as u32;
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&(36 + bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        for v in [16u32, 0x0001_0001, format.rate, format.rate * 2, 0x0010_0002] {
            wav.extend_from_slice(&v.to_le_bytes());
        }
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&bytes.to_le_bytes());
        for v in pcm {
            wav.extend_from_slice(&((v * 32767.0).round() as i16).to_le_bytes());
        }
        std::fs::write(out.join("port.wav"), wav).unwrap();
    }
}
