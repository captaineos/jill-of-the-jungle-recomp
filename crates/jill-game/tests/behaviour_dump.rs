//! Native object-track dump for DOS comparison (`work/claude-behaviour-diff.py`).
//!
//! Opt-in (`#[ignore]`). Reads `JILL_DUMP_DATA` (episode folder),
//! `JILL_DUMP_EPISODE` (1-3), `JILL_DUMP_LEVEL` (board number),
//! `JILL_DUMP_POS` (`x,y` for Jill), `JILL_DUMP_TICKS` and
//! `JILL_DUMP_OUT` (output path). Writes one JSON line per tick:
//! `{"t": tick, "o": [[slot, type, x, y, state], ...]}`, slot being the
//! object's index in the level file (spawned objects get `-1`).

use std::fmt::Write as _;

use jill_core::runtime::RuntimeState;
use jill_core::{ActiveInput, MessageDispatcher, ScreenHandler};
use jill_data::jn::JnFile;
use jill_data::{DataDirectory, episode};
use jill_game::asset_cache::AssetCache;
use jill_game::screens::level_screen::{LevelScreen, sky_color_for};

/// Reads a required environment variable.
fn var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Unit under test: none; writes the native object track for one start.
#[test]
#[ignore = "tool for work/claude-behaviour-diff.py"]
fn dump_object_track() {
    let (Some(dir), Some(ep), Some(level), Some(pos), Some(ticks), Some(out)) = (
        var("JILL_DUMP_DATA"),
        var("JILL_DUMP_EPISODE"),
        var("JILL_DUMP_LEVEL"),
        var("JILL_DUMP_POS"),
        var("JILL_DUMP_TICKS"),
        var("JILL_DUMP_OUT"),
    ) else {
        eprintln!("skipping; JILL_DUMP_* not set");
        return;
    };
    let (episode, ext) = match ep.as_str() {
        "1" => (&episode::JILL1, "JN1"),
        "2" => (&episode::JILL2, "JN2"),
        _ => (&episode::JILL3, "JN3"),
    };
    let level: i32 = level.parse().unwrap();
    let (x, y) = pos.split_once(',').unwrap();
    let ticks: usize = ticks.parse().unwrap();
    let directory = DataDirectory::new(&dir);
    let cache = AssetCache::load(&directory, episode).unwrap();
    let path = directory.resolve_path_case_insensitive(&format!("{level}.{ext}")).unwrap();
    let mut jn = JnFile::from_bytes(std::fs::read(path).unwrap()).unwrap();
    let authored: Vec<(u8, i32, i32)> = jn
        .objects()
        .iter()
        .map(|o| (o.object_type(), i32::from(o.x()), i32::from(o.y())))
        .collect();
    let player = jn.objects().iter().position(|o| o.object_type() == 0).unwrap();
    jn.object_mut(player).unwrap().set_position(x.parse().unwrap(), y.parse().unwrap());
    let mut dispatcher = MessageDispatcher::new();
    let mut screen =
        LevelScreen::from_bytes(jn.to_bytes(), &cache, level, &mut dispatcher, sky_color_for(ext))
            .unwrap();
    let mut state = RuntimeState::new();
    let mut text = String::new();
    // Slot of each live object, tracked by nearest previous position of the
    // same type (objects keep file order, so this stays stable).
    for tick in 0..ticks {
        if screen.tick(&ActiveInput::new(), &mut state).transition.is_some() {
            break;
        }
        let snap = JnFile::from_bytes(screen.snapshot_jn_bytes(&state).unwrap()).unwrap();
        let mut used = vec![false; authored.len()];
        let mut cursor = 0usize;
        let _ = write!(text, "{{\"t\": {tick}, \"o\": [");
        for (n, o) in snap.objects().iter().enumerate() {
            // Objects keep file order: the next unused authored record of
            // the same type is this object's slot.
            let slot = (cursor..authored.len())
                .find(|&i| !used[i] && authored[i].0 == o.object_type())
                .map_or(-1, |i| {
                    used[i] = true;
                    cursor = i + 1;
                    i as i64
                });
            let sep = if n == 0 { "" } else { ", " };
            let _ = write!(
                text,
                "{sep}[{slot}, {}, {}, {}, {}]",
                o.object_type(),
                o.x(),
                o.y(),
                o.state()
            );
        }
        text.push_str("]}\n");
    }
    std::fs::write(out, text).unwrap();
}
