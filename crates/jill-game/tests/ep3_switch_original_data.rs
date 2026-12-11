//! Integration test: the Episode 3 level 1 switch against the original data.
//!
//! DOS probe sw3-1b (`work/obj_probe_dos.py`, `1.JN3` with Jill restored onto
//! the switch at (592, 464)): the switch and the bridger at (864, 48) share
//! link 19. Pulling the lever down removes the `ELEVBOT` gate at column 54,
//! rows 3..=5 (they become empty cells); pushing it up builds it again.
//!
//! Self-skips unless `JILL_TEST_EP3_DATA` names an Episode 3 folder.

use jill_core::runtime::RuntimeState;
use jill_core::{ActiveInput, InputCommand, MessageDispatcher, ScreenHandler};
use jill_data::jn::JnFile;
use jill_data::{DataDirectory, episode};
use jill_game::asset_cache::AssetCache;
use jill_game::screens::level_screen::{LevelScreen, sky_color_for};

/// Environment variable naming the Episode 3 data folder.
const DATA_DIR_ENV: &str = "JILL_TEST_EP3_DATA";
/// Gate tile code an upright bridger builds and removes.
const GATE: u16 = 0x8C;
/// Mask for the map code part of a background cell.
const CODE_MASK: u16 = 0x3FFF;

/// Map codes of the gate cells (column 54, rows 3..=5) in a JN snapshot.
fn gate_cells(bytes: &[u8]) -> Vec<u16> {
    let jn = JnFile::from_bytes(bytes.to_vec()).expect("snapshot parses");
    (3..=5)
        .map(|row| jn.background().map_code(54, row).unwrap() & CODE_MASK)
        .collect()
}

/// Ticks the level `n` times holding `held`.
fn hold(screen: &mut LevelScreen, state: &mut RuntimeState, held: &[InputCommand], n: usize) {
    let input: ActiveInput = held.iter().copied().collect();
    for _ in 0..n {
        screen.tick(&input, state);
    }
}

/// Unit under test: switch -> bridger on the real Episode 3 level 1.
///
/// Invariants asserted: with Jill on the switch, Down removes the gate
/// (rows 3..=5 of column 54 stop being `ELEVBOT`), and Up builds it again,
/// as in DOS probe sw3-1b.
#[test]
fn episode3_level1_switch_opens_and_closes_the_gate_like_dos() {
    let Some(dir) = std::env::var_os(DATA_DIR_ENV) else {
        eprintln!("skipping; {DATA_DIR_ENV} is not set");
        return;
    };
    let directory = DataDirectory::new(&dir);
    let cache = AssetCache::load(&directory, &episode::JILL3).expect("episode 3 assets load");
    let path = directory.resolve_path_case_insensitive("1.JN3").expect("1.JN3 exists");
    let mut jn = JnFile::from_bytes(std::fs::read(path).unwrap()).expect("1.JN3 parses");
    let player = jn.objects().iter().position(|o| o.object_type() == 0).unwrap();
    jn.object_mut(player).unwrap().set_position(592, 464);
    let bytes = jn.to_bytes();
    assert_eq!(gate_cells(&bytes), [GATE; 3], "authored gate");

    let mut dispatcher = MessageDispatcher::new();
    let mut screen = LevelScreen::from_bytes(bytes, &cache, 1, &mut dispatcher, sky_color_for("JN3"))
        .expect("level builds");
    let mut state = RuntimeState::new();
    // Let the level-start message box run out.
    hold(&mut screen, &mut state, &[], 400);
    hold(&mut screen, &mut state, &[InputCommand::Duck], 6);
    hold(&mut screen, &mut state, &[], 6);
    let opened = gate_cells(&screen.snapshot_jn_bytes(&state).expect("snapshot"));
    assert_eq!(opened, [0; 3], "down should open the gate to empty cells");

    hold(&mut screen, &mut state, &[InputCommand::Up], 6);
    hold(&mut screen, &mut state, &[], 6);
    let closed = gate_cells(&screen.snapshot_jn_bytes(&state).expect("snapshot"));
    assert_eq!(closed, [GATE; 3], "up should build the gate again");
}

/// Unit under test: the row of touch triggers behind the Episode 3 level 1
/// gate (DOS probes jj3 / jj3b, from a playtester's save at (872, 64)).
///
/// Invariants asserted: with the first gate column open, a playtester's jump up and
/// right then running right carries Jill through the corridor as each trigger
/// opens the next column; no opened column ever closes again (a re-firing
/// trigger toggled them around her and trapped her mid-air).
#[test]
fn episode3_level1_gate_corridor_opens_as_jill_walks_like_dos() {
    let Some(dir) = std::env::var_os(DATA_DIR_ENV) else {
        eprintln!("skipping; {DATA_DIR_ENV} is not set");
        return;
    };
    let directory = DataDirectory::new(&dir);
    let cache = AssetCache::load(&directory, &episode::JILL3).expect("episode 3 assets load");
    let path = directory.resolve_path_case_insensitive("1.JN3").expect("1.JN3 exists");
    let mut jn = JnFile::from_bytes(std::fs::read(path).unwrap()).expect("1.JN3 parses");
    for row in 3..=6 {
        jn.set_background_code(54, row, 0);
    }
    let player = jn.objects().iter().position(|o| o.object_type() == 0).unwrap();
    jn.object_mut(player).unwrap().set_position(872, 64);

    let mut dispatcher = MessageDispatcher::new();
    let mut screen =
        LevelScreen::from_bytes(jn.to_bytes(), &cache, 1, &mut dispatcher, sky_color_for("JN3"))
            .expect("level builds");
    let mut state = RuntimeState::new();
    hold(&mut screen, &mut state, &[], 400);
    // a playtester's move: jump up and right, then keep running right. After every
    // tick, a gate column that has opened must stay open.
    let mut opened = [false; 63];
    for tick in 0..160 {
        let keys: &[InputCommand] = if tick < 12 {
            &[InputCommand::Jump, InputCommand::MoveRight]
        } else {
            &[InputCommand::MoveRight]
        };
        hold(&mut screen, &mut state, keys, 1);
        let snap = JnFile::from_bytes(screen.snapshot_jn_bytes(&state).unwrap()).unwrap();
        for col in 55..=62 {
            let open = snap.background().map_code(col, 4).unwrap() & CODE_MASK != GATE;
            assert!(open || !opened[col], "gate column {col} closed again at tick {tick}");
            opened[col] |= open;
        }
    }
    let snap = JnFile::from_bytes(screen.snapshot_jn_bytes(&state).expect("snapshot")).unwrap();
    let jill = snap.objects().iter().find(|o| o.object_type() == 0).unwrap();
    assert!(jill.x() > 1008, "Jill should be through the corridor, at x {}", jill.x());
    for col in 55..=62 {
        for row in 3..=5 {
            let code = snap.background().map_code(col, row).unwrap() & CODE_MASK;
            assert_ne!(code, GATE, "gate column {col} row {row} should stay open");
        }
    }
}
