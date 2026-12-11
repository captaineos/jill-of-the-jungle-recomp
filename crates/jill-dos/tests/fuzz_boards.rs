//! Crash check: every shipped board of each episode runs 3000 ticks of seeded random input without a panic.

use jill_dos::{jn, play::Files, Episode, Game, Input};
use std::path::PathBuf;

/// Case-insensitive reader over an original data directory.
#[derive(Clone)]
struct Dir(PathBuf);

impl Files for Dir {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        let want = String::from_utf8_lossy(name).to_ascii_lowercase();
        let e = std::fs::read_dir(&self.0).ok()?.flatten().find(|e| e.file_name().to_string_lossy().to_ascii_lowercase() == want)?;
        std::fs::read(e.path()).ok()
    }
}

/// Plays every `*.jn{n}` board; returns the boards that panicked.
fn fuzz_episode(ep: Episode, n: u8) -> Vec<String> {
    let var = if n == 1 { "JILL_DATA_DIR".to_owned() } else { format!("JILL_DATA_DIR_EP{n}") };
    let dir = std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../data/original/JILL{n}")));
    let Ok(entries) = std::fs::read_dir(&dir) else {
        eprintln!("skip: no original Ep{n} data");
        return Vec::new();
    };
    let ext = format!(".jn{n}");
    let boards: Vec<String> = entries.flatten().map(|e| e.file_name().to_string_lossy().to_ascii_lowercase()).filter(|f| f.ends_with(&ext)).collect();
    let mut failed = Vec::new();
    for board in boards {
        let dir = dir.clone();
        let name = board.clone();
        let run = std::panic::catch_unwind(move || {
            let mut files = Dir(dir);
            let dma = files.read(b"jill.dma").expect("JILL.DMA");
            let mut g = Game::new(ep, jn::load_info(&dma));
            g.files = Some(Box::new(files));
            assert!(g.load_named(name.as_bytes()));
            g.pl.level = name.split('.').next().and_then(|s| s.parse().ok()).unwrap_or(0);
            g.p_reenter(false);
            g.start_play();
            let mut seed: u32 = 0x1234_5678 ^ name.len() as u32;
            let mut inp = Input::default();
            for t in 0..3000 {
                if t % 8 == 0 {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    let r = seed >> 16;
                    inp = Input { dx1: (r % 3) as i16 - 1, dy1: ((r / 3) % 3) as i16 - 1, fire1: r & 0x40 != 0, fire2: r & 0x80 != 0, key: 0 };
                    g.pl.health = 8;
                }
                g.play_tick(inp);
                if g.gameover != 0 {
                    break;
                }
            }
        });
        if run.is_err() {
            failed.push(board);
        }
    }
    failed
}

#[test]
fn every_board_survives_random_input() {
    let failed: Vec<String> = [(Episode::One, 1), (Episode::Two, 2), (Episode::Three, 3)].into_iter().flat_map(|(ep, n)| fuzz_episode(ep, n)).collect();
    assert!(failed.is_empty(), "panicked: {failed:?}");
}
