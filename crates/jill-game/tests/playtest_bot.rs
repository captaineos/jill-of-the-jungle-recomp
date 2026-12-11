//! Headless play-test bot for every Episode 1, 2 and 3 level.
//!
//! Plays each level with seeded random input (running, jumping, climbing,
//! ducking, knife and blade throws, with weapons in the inventory) and
//! reports three kinds of fault:
//! - a panic while ticking the level;
//! - a map cell that keeps changing (the Episode 3 board 1 corridor gates
//!   used to flip every tick under a re-firing touch trigger and trap Jill);
//! - Jill held inside solid cells (her inner box overlaps a solid,
//!   non-passable cell) for many ticks in a row.
//!
//! Opt-in (`#[ignore]`): run with `--ignored`. Needs
//! `JILL_TEST_EP2_DATA` and/or `JILL_TEST_EP3_DATA`; levels of an
//! episode whose variable is unset are skipped.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use jill_core::runtime::RuntimeState;
use jill_core::{ActiveInput, InputCommand, InventoryObject, MessageDispatcher, ScreenHandler};
use jill_data::dma::DmaFile;
use jill_data::episode::Episode;
use jill_data::jn::JnFile;
use jill_data::{DataDirectory, episode};
use jill_game::asset_cache::AssetCache;
use jill_game::screens::level_screen::{LevelScreen, sky_color_for};

/// Marker starts where DOS itself holds Jill fixed, as `(player type, x, y)`:
/// Episode 3 board 14's stage 15 marker (1376, 720) puts her in a sealed
/// doorway beside the prince; DOS probes `st15` / `st15b` show she cannot
/// walk, jump or climb out there either (the ending scene).
const HELD_STARTS: [(u8, u16, u16); 1] = [(0, 1376, 704)];
/// Authored Jill starts identifying the boards [`HELD_STARTS`] apply to
/// (Episode 3 board 14 starts Jill at (48, 752)).
const HELD_BOARDS: [(u16, u16); 1] = [(48, 752)];
/// Ticks played per level.
const TICKS: usize = 6000;
/// DMA flag: Jill passes through the cell.
const PLAYERTHRU: u16 = 0x0001;
/// DMA flag: climbable vine or chain; Jill passes through it as she climbs.
const VINE: u16 = 0x0004;
/// DMA flag: one-way stair floor.
const STAIR: u16 = 0x0002;
/// Mask for the map-code part of a cell.
const CODE_MASK: u16 = 0x3FFF;
/// A cell that changes more often than this in one run is reported.
const MAX_CELL_CHANGES: u32 = 6;
/// Ticks in a row inside solid cells before Jill counts as trapped.
const TRAPPED_TICKS: u32 = 25;

/// Small deterministic random source (xorshift64).
struct Rng(u64);

impl Rng {
    /// Next value in `0..n`.
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// What one level run found.
#[derive(Default)]
struct Report {
    /// Panic message, when ticking panicked.
    panic: Option<String>,
    /// Cells that changed too often: `(column, row, changes)`.
    flicker: Vec<(usize, usize, u32)>,
    /// First trapped spell: `(tick, x, y)`.
    trapped: Option<(usize, i32, i32)>,
    /// Transitions seen, by kind, with the tick of the first of each kind.
    transitions: Vec<(String, u32, usize)>,
    /// Shortest life (ticks from a (re)start to a restart), when any.
    shortest_life: Option<(usize, i32, i32)>,
    /// Furthest distance Jill got from her start, in pixels.
    reach: i32,
    /// Sampled ticks with a thrown knife or blade in the air.
    weapon_ticks: u32,
}

/// Whether the cell code is solid for Jill.
fn solid(dma: &DmaFile, code: u16) -> bool {
    let code = code & CODE_MASK;
    code != 0
        && dma
            .get_by_map_code(code)
            .is_some_and(|entry| entry.flags() & (PLAYERTHRU | STAIR | VINE) == 0)
}

/// Builds a level screen from `bytes`.
fn build(bytes: &[u8], cache: &AssetCache, level: i32, ext: &str) -> LevelScreen {
    let mut dispatcher = MessageDispatcher::new();
    LevelScreen::from_bytes(bytes.to_vec(), cache, level, &mut dispatcher, sky_color_for(ext))
        .expect("level builds")
}

/// A fresh runtime state carrying weapons, so the bot's throws really fly:
/// two knives, or (for seeds with bit 1 set) a blade as well, which replaces
/// the knife when thrown.
fn armed_state(seed: u64) -> RuntimeState {
    let mut state = RuntimeState::new();
    state.inventory.extend([InventoryObject::Knife, InventoryObject::Knife]);
    if seed & 2 != 0 {
        state.inventory.push(InventoryObject::Blade);
    }
    state
}

/// Plays one level and reports what went wrong.
fn play(bytes: &[u8], cache: &AssetCache, level: i32, ext: &str, seed: u64) -> Report {
    let mut report = Report::default();
    let mut rng = Rng(seed);
    let mut screen = build(bytes, cache, level, ext);
    let mut state = armed_state(seed);
    // Worst per-life change count of each cell, and this life's counts.
    let mut changes: HashMap<usize, u32> = HashMap::new();
    let mut life_changes: HashMap<usize, u32> = HashMap::new();
    let mut life_start = 0usize;
    let mut last_pos = (0, 0);
    let mut last_map: Option<Vec<u16>> = None;
    let mut inside = 0u32;
    let mut start: Option<(i32, i32)> = None;
    let mut held: Vec<InputCommand> = Vec::new();
    let mut hold_left = 0;
    for tick in 0..TICKS {
        if hold_left == 0 {
            held.clear();
            match rng.below(10) {
                0..=3 => held.push(InputCommand::MoveRight),
                4..=6 => held.push(InputCommand::MoveLeft),
                _ => {}
            }
            if rng.below(3) == 0 {
                held.push(InputCommand::Jump);
            }
            match rng.below(12) {
                0 => held.push(InputCommand::Up),
                1 => held.push(InputCommand::Duck),
                2 => held.push(InputCommand::ThrowItem),
                _ => {}
            }
            hold_left = 4 + rng.below(40) as usize;
        }
        hold_left -= 1;
        let input: ActiveInput = held.iter().copied().collect();
        let result = match catch_unwind(AssertUnwindSafe(|| screen.tick(&input, &mut state))) {
            Ok(result) => result,
            Err(panic) => {
                let text = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_string()))
                    .unwrap_or_default();
                report.panic = Some(format!("tick {tick}: {text}"));
                return report;
            }
        };
        if let Some(transition) = result.transition {
            let kind = format!("{transition:?}");
            let kind = kind.split([' ', '{', '(']).next().unwrap_or_default().to_string();
            match report.transitions.iter_mut().find(|(k, _, _)| *k == kind) {
                Some(entry) => entry.1 += 1,
                None => report.transitions.push((kind.clone(), 1, tick)),
            }
            if kind == "RestartLevel" {
                let life = tick - life_start;
                if report.shortest_life.is_none_or(|(t, _, _)| life < t) {
                    report.shortest_life = Some((life, last_pos.0, last_pos.1));
                }
            }
            for (index, n) in life_changes.drain() {
                let worst = changes.entry(index).or_default();
                *worst = (*worst).max(n);
            }
            screen = build(bytes, cache, level, ext);
            state = armed_state(seed);
            last_map = None;
            inside = 0;
            life_start = tick;
            continue;
        }
        if tick % 2 != 0 {
            continue;
        }
        let Some(snapshot) = screen.snapshot_jn_bytes(&state) else { continue };
        let jn = JnFile::from_bytes(snapshot).expect("snapshot parses");
        let map = jn.background().map_codes().to_vec();
        if let Some(previous) = &last_map {
            for (index, (a, b)) in previous.iter().zip(&map).enumerate() {
                if a & CODE_MASK != b & CODE_MASK {
                    *life_changes.entry(index).or_default() += 1;
                }
            }
        }
        last_map = Some(map);
        // A knife is object 36; the blade in flight leaves no saved object.
        if state.blade_in_flight || jn.objects().iter().any(|o| o.object_type() == 36) {
            report.weapon_ticks += 1;
        }
        let Some(jill) = jn.objects().iter().find(|o| o.object_type() == 0) else { continue };
        let (x, y) = (i32::from(jill.x()), i32::from(jill.y()));
        last_pos = (x, y);
        // Opt-in trace: JILL_BOT_TRACE="<ext>:<level>:<from tick>" prints
        // Jill's position, state and held keys from that tick on.
        if let Some(spec) = std::env::var_os("JILL_BOT_TRACE") {
            let spec = spec.to_string_lossy().into_owned();
            let parts: Vec<&str> = spec.split(':').collect();
            if parts.len() == 3
                && parts[0] == ext
                && parts[1].parse() == Ok(level)
                && parts[2].parse::<usize>().is_ok_and(|from| tick >= from)
            {
                println!(
                    "trace {ext} {level} seed {seed:016x} t{tick} x{x} y{y} st{} sub{} {held:?}",
                    jill.state(),
                    jill.sub_state()
                );
            }
        }
        let (w, h) = (i32::from(jill.width()).max(16), i32::from(jill.height()).max(32));
        let origin = *start.get_or_insert((x, y));
        report.reach = report.reach.max((x - origin.0).abs() + (y - origin.1).abs());
        let (x0, x1, y0, y1) = (x + 3, x + w - 4, y + 3, y + h - 4);
        let mut stuck = false;
        for cx in x0.div_euclid(16)..=x1.div_euclid(16) {
            for cy in y0.div_euclid(16)..=y1.div_euclid(16) {
                if cx < 0 || cy < 0 {
                    continue;
                }
                if let Some(code) = jn.background().map_code(cx as usize, cy as usize)
                    && solid(&cache.dma, code)
                {
                    stuck = true;
                }
            }
        }
        // A dying Jill (state 5) restarts the level shortly; a fish or frog
        // killed in a low tunnel dies as a 32 px Jill overlapping the
        // ceiling, which is not being stuck.
        let dying = jill.state() == 5;
        inside = if stuck && !dying { inside + 2 } else { 0 };
        if inside >= TRAPPED_TICKS && report.trapped.is_none() {
            report.trapped = Some((tick, x, y));
        }
    }
    for (index, n) in life_changes.drain() {
        let worst = changes.entry(index).or_default();
        *worst = (*worst).max(n);
    }
    let mut flicker: Vec<_> = changes
        .into_iter()
        .filter(|&(_, n)| n > MAX_CELL_CHANGES)
        .map(|(index, n)| (index / 64, index % 64, n))
        .collect();
    flicker.sort_unstable();
    report.flicker = flicker;
    report
}

/// Plays every level file `N.<ext>` of one episode with three seeds.
fn play_episode(env: &str, episode: &Episode, ext: &str) -> Vec<String> {
    let Some(dir) = std::env::var_os(env) else {
        eprintln!("skipping {ext}; {env} is not set");
        return Vec::new();
    };
    let directory = DataDirectory::new(&dir);
    let cache = AssetCache::load(&directory, episode).expect("assets load");
    let mut faults = Vec::new();
    let mut levels: Vec<(i32, std::path::PathBuf)> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?.to_ascii_uppercase();
            let stem = name.strip_suffix(&format!(".{ext}"))?;
            Some((stem.parse::<i32>().ok()?, path))
        })
        .filter(|(level, _)| *level > 0)
        .collect();
    levels.sort();
    for (level, path) in levels {
        let authored = std::fs::read(&path).unwrap();
        for (start, bytes) in starts(&authored) {
        for seed in [0x9E37_79B9_7F4A_7C15u64, 0x1234_5678_9ABC_DEF1, 0x0F0F_F0F0_1357_2468] {
            let report = play(&bytes, &cache, level, ext, seed ^ level as u64);
            let line = format!(
                "{ext} level {level:>2} from {start} seed {seed:016x}: reach {:>4} px, weapon {:>4}, {:?}, shortest life {:?}{}{}{}",
                report.reach,
                report.weapon_ticks,
                report.transitions,
                report.shortest_life,
                report.panic.as_ref().map(|p| format!(", PANIC {p}")).unwrap_or_default(),
                if report.flicker.is_empty() {
                    String::new()
                } else {
                    format!(", FLICKER {:?}", &report.flicker[..report.flicker.len().min(6)])
                },
                report
                    .trapped
                    .map(|(t, x, y)| format!(", TRAPPED at tick {t} ({x}, {y})"))
                    .unwrap_or_default(),
            );
            eprintln!("BOT {line}");
            if report.panic.is_some() || !report.flicker.is_empty() || report.trapped.is_some() {
                faults.push(line);
            }
        }
        }
    }
    faults
}

/// The starts to play a board from: its authored start, then one per stage
/// entry (a `*song` / `#song` music marker, which shared boards use as the
/// entry point of each stage), with Jill placed 16 px above the marker.
/// Each start is labelled with Jill's position.
fn starts(authored: &[u8]) -> Vec<(String, Vec<u8>)> {
    let jn = JnFile::from_bytes(authored.to_vec()).expect("board parses");
    let Some(player) = jn.objects().iter().position(|o| o.object_type() == 0) else {
        return vec![("start".into(), authored.to_vec())];
    };
    let jill = &jn.objects()[player];
    let mut out = vec![(format!("({},{})", jill.x(), jill.y()), authored.to_vec())];
    for marker in jn.objects().iter().filter(|o| o.object_type() == 12) {
        let Some(text) = marker.string_index().and_then(|i| jn.strings().get(i)) else { continue };
        if !text.value().starts_with(['*', '#']) {
            continue;
        }
        let (x, y) = (marker.x(), marker.y().saturating_sub(16));
        if HELD_STARTS.contains(&(jill.object_type(), x, y))
            && HELD_BOARDS.contains(&(jill.x(), jill.y()))
        {
            continue;
        }
        let mut board = jn.clone();
        board.object_mut(player).unwrap().set_position(x, y);
        out.push((format!("({x},{y})"), board.to_bytes()));
    }
    out
}

/// Unit under test: every Episode 2 and 3 level under random play.
///
/// Invariants asserted: no level panics, no map cell keeps changing, and
/// Jill is never held inside solid cells.
#[test]
#[ignore = "long-running play-test bot; run with --ignored"]
fn random_play_finds_no_faults_in_episodes_2_and_3() {
    let mut faults = play_episode("JILL_TEST_EP2_DATA", &episode::JILL2, "JN2");
    faults.extend(play_episode("JILL_TEST_EP3_DATA", &episode::JILL3, "JN3"));
    assert!(faults.is_empty(), "play-test faults:\n{}", faults.join("\n"));
}

/// Unit under test: every Episode 1 board under random play.
///
/// Invariants asserted: as for Episodes 2 and 3 (no panic, no flickering
/// map cell, Jill never held inside solid cells). Needs `JILL_DATA_DIR`
/// pointing at the Episode 1 folder; skipped when unset.
#[test]
#[ignore = "long-running play-test bot; run with --ignored"]
fn random_play_finds_no_faults_in_episode_1() {
    let faults = play_episode("JILL_DATA_DIR", &episode::JILL1, "JN1");
    assert!(faults.is_empty(), "play-test faults:\n{}", faults.join("\n"));
}
