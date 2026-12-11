//! Integration test: sparks (type 65) on the real Episode 3 level 9.
//!
//! DOS probes (`work/obj_probe_dos.py`, `9.JN3`):
//! - spark9d: Jill at (128, 88) on the left chain, open space to her left;
//!   the spark shoves her a block left, to x = 112;
//! - spark9b: Jill at (160, 88) on the right chain with the `BRICKJ` pillar
//!   top at column 9 row 7 to her left; she is never moved into it.
//!
//! Self-skips unless `JILL_TEST_EP3_DATA` names an Episode 3 folder.

use jill_core::runtime::RuntimeState;
use jill_core::{ActiveInput, MessageDispatcher, ScreenHandler};
use jill_data::jn::JnFile;
use jill_data::{DataDirectory, episode};
use jill_game::asset_cache::AssetCache;
use jill_game::screens::level_screen::{LevelScreen, sky_color_for};

/// Environment variable naming the Episode 3 data folder.
const DATA_DIR_ENV: &str = "JILL_TEST_EP3_DATA";

/// Jill's positions over 600 idle ticks after placing her at `(x, y)`.
fn idle_track(x: u16, y: u16) -> Option<Vec<(i32, i32)>> {
    let dir = std::env::var_os(DATA_DIR_ENV)?;
    let directory = DataDirectory::new(&dir);
    let cache = AssetCache::load(&directory, &episode::JILL3).expect("episode 3 assets load");
    let path = directory.resolve_path_case_insensitive("9.JN3").expect("9.JN3 exists");
    let mut jn = JnFile::from_bytes(std::fs::read(path).unwrap()).expect("9.JN3 parses");
    let player = jn.objects().iter().position(|o| o.object_type() == 0).unwrap();
    jn.object_mut(player).unwrap().set_position(x, y);
    let mut dispatcher = MessageDispatcher::new();
    let mut screen =
        LevelScreen::from_bytes(jn.to_bytes(), &cache, 9, &mut dispatcher, sky_color_for("JN3"))
            .expect("level builds");
    let mut state = RuntimeState::new();
    let mut track = Vec::new();
    for _ in 0..600 {
        if screen.tick(&ActiveInput::new(), &mut state).transition.is_some() {
            break;
        }
        let snap = JnFile::from_bytes(screen.snapshot_jn_bytes(&state).unwrap()).unwrap();
        let jill = snap.objects().iter().find(|o| o.object_type() == 0).unwrap();
        track.push((i32::from(jill.x()), i32::from(jill.y())));
    }
    Some(track)
}

/// Every spark's `(x, min y, max y)` over 300 idle ticks with Jill placed
/// out of their reach at `(144, 64)` (the DOS probe `bd3-9-144-64` start).
fn spark_ranges() -> Option<Vec<(i32, i32, i32)>> {
    let dir = std::env::var_os(DATA_DIR_ENV)?;
    let directory = DataDirectory::new(&dir);
    let cache = AssetCache::load(&directory, &episode::JILL3).expect("episode 3 assets load");
    let path = directory.resolve_path_case_insensitive("9.JN3").expect("9.JN3 exists");
    let mut jn = JnFile::from_bytes(std::fs::read(path).unwrap()).expect("9.JN3 parses");
    let player = jn.objects().iter().position(|o| o.object_type() == 0).unwrap();
    jn.object_mut(player).unwrap().set_position(144, 64);
    let mut dispatcher = MessageDispatcher::new();
    let mut screen =
        LevelScreen::from_bytes(jn.to_bytes(), &cache, 9, &mut dispatcher, sky_color_for("JN3"))
            .expect("level builds");
    let mut state = RuntimeState::new();
    let mut ranges: Vec<(i32, i32, i32)> = Vec::new();
    for _ in 0..300 {
        assert!(screen.tick(&ActiveInput::new(), &mut state).transition.is_none());
        let snap = JnFile::from_bytes(screen.snapshot_jn_bytes(&state).unwrap()).unwrap();
        let sparks = snap.objects().iter().filter(|o| o.object_type() == 65);
        for (n, o) in sparks.enumerate() {
            let (x, y) = (i32::from(o.x()), i32::from(o.y()));
            match ranges.get_mut(n) {
                Some(r) => *r = (x, r.1.min(y), r.2.max(y)),
                None => ranges.push((x, y, y)),
            }
        }
    }
    Some(ranges)
}

/// Unit under test: spark travel on the real Episode 3 level 9.
///
/// Invariant asserted: the four sparks on the two chains travel y 74..=110
/// and the top spark y 10..=62, as in the DOS probe `bd3-9-144-64`
/// (the port used to turn 2 px early at both ends: 76..=108).
#[test]
fn sparks_travel_the_same_range_as_dos() {
    let Some(ranges) = spark_ranges() else {
        eprintln!("skipping; {DATA_DIR_ENV} is not set");
        return;
    };
    let mut ranges = ranges;
    ranges.sort_unstable();
    assert_eq!(
        ranges,
        vec![(128, 74, 110), (128, 74, 110), (144, 10, 62), (160, 74, 110), (160, 74, 110)]
    );
}

/// Unit under test: the spark shove on the real Episode 3 level 9.
///
/// Invariants asserted: with open space to her left Jill is shoved to
/// x = 112 (probe spark9d); with the pillar brick to her left she never
/// moves left of x = 160, i.e. never into the brick (probe spark9b).
#[test]
fn spark_shoves_jill_left_but_never_into_a_wall_like_dos() {
    let Some(open) = idle_track(128, 88) else {
        eprintln!("skipping; {DATA_DIR_ENV} is not set");
        return;
    };
    assert!(open.iter().any(|&(x, _)| x == 112), "open-left shove to 112: {open:?}");
    let walled = idle_track(160, 88).unwrap();
    let min_x = walled.iter().map(|&(x, _)| x).min().unwrap();
    assert!(min_x >= 160, "never shoved into the pillar brick, min x {min_x}");
}
