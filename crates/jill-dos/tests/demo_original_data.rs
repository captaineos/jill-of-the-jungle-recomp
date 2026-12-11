//! Plays the attract-mode demos and checks player positions recorded from the DOS games in DOSBox
//! (work\claude-demo-probe.py). Data: `JILL_DATA_DIR` (Ep1), `JILL_DATA_DIR_EP2`/`_EP3`, else data/original/JILLn.

use jill_dos::{jn, play::Files, play::TEMPNAME, Episode, Game, Input};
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

/// The episode's data directory, if it holds `mac`.
fn data_dir(n: u8, mac: &[u8]) -> Option<PathBuf> {
    let var = if n == 1 { "JILL_DATA_DIR".to_owned() } else { format!("JILL_DATA_DIR_EP{n}") };
    let d = std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../data/original/JILL{n}")));
    Dir(d.clone()).read(mac).is_some().then_some(d)
}

/// DOS sample: gamecount, board (None = any), level, kind, x, y.
type Check = (u16, Option<&'static [u8]>, i16, u8, i16, i16);

/// Plays one demo and asserts every check; skips when the data is missing.
fn run_demo(ep: Episode, n: u8, board: &[u8], level: i16, mac: &[u8], checks: &[Check]) {
    let Some(dir) = data_dir(n, mac) else {
        eprintln!("skip: no original Ep{n} data");
        return;
    };
    let mut files = Dir(dir);
    let dma = files.read(b"jill.dma").expect("JILL.DMA");
    let mut g = Game::new(ep, jn::load_info(&dma));
    g.files = Some(Box::new(files));
    assert!(g.start_demo(board, level, mac));
    let mut k = 0;
    while g.mac.is_some() && k < checks.len() {
        g.play_tick(Input::default());
        let (gc, b, lvl, kind, x, y) = checks[k];
        if g.gamecount == gc {
            let p = &g.objs[0];
            if let Some(b) = b {
                assert_eq!(g.curlevel.as_slice(), b, "board at gamecount {gc}");
            }
            assert_eq!((g.pl.level, p.kind, p.x, p.y), (lvl, kind, x, y), "gamecount {gc}");
            k += 1;
        }
    }
    assert_eq!(k, checks.len(), "demo ended early");
}

#[test]
fn episode_one_demo_matches_dos_positions() {
    run_demo(Episode::One, 1, b"intro.jn1", 100, b"jn1demo.mac", &[
        (1000, Some(TEMPNAME), 101, 0, 432, 960),
        (2000, Some(b"1.dem"), 102, 0, 632, 732),
        (2450, Some(TEMPNAME), 102, 0, 672, 896),
        (3000, Some(b"2.dem"), 103, 57, 600, 668),
        (3500, Some(b"2.dem"), 103, 57, 672, 870),
        (4200, Some(TEMPNAME), 103, 0, 1384, 960),
    ]);
}

#[test]
fn episode_two_demos_match_dos_positions() {
    run_demo(Episode::Two, 2, b"3.jn2", 3, b"jn2dem1.mac", &[(300, None, 3, 0, 1216, 736), (700, None, 4, 0, 1072, 896)]);
    run_demo(Episode::Two, 2, b"9.jn2", 9, b"jn2dem2.mac", &[(299, None, 9, 0, 488, 208), (699, None, 9, 0, 784, 160)]);
    run_demo(Episode::Two, 2, b"17.jn2", 17, b"jn2dem3.mac", &[(299, None, 17, 0, 352, 928), (699, None, 18, 0, 1008, 800)]);
}

#[test]
fn episode_three_demos_match_dos_positions() {
    run_demo(Episode::Three, 3, b"1.jn3", 1, b"jn3dem1.mac", &[(400, None, 1, 0, 176, 58), (800, None, 1, 0, 688, 384), (1079, None, 1, 0, 1016, 80)]);
    run_demo(Episode::Three, 3, b"5.jn3", 5, b"jn3dem2.mac", &[(399, None, 5, 0, 200, 528), (799, None, 5, 0, 104, 20), (949, None, 5, 0, 288, 192)]);
    run_demo(Episode::Three, 3, b"12.jn3", 12, b"jn3dem3.mac", &[(399, None, 12, 0, 928, 734), (799, None, 12, 0, 408, 832), (933, None, 12, 0, 400, 832)]);
}

/// Presentation composes from a copy: at the tick's own camera it must reproduce the tick's object draws exactly.
#[test]
fn compose_view_matches_the_ticks_own_draws() {
    for (ep, n, board, level, mac) in [(Episode::One, 1, &b"intro.jn1"[..], 100, &b"jn1demo.mac"[..]), (Episode::Three, 3, b"1.jn3", 1, b"jn3dem1.mac")] {
        let Some(dir) = data_dir(n, mac) else { continue };
        let mut files = Dir(dir);
        let dma = files.read(b"jill.dma").expect("JILL.DMA");
        let mut g = Game::new(ep, jn::load_info(&dma));
        g.files = Some(Box::new(files));
        assert!(g.start_demo(board, level, mac));
        let mut ticks = 0;
        while g.mac.is_some() && ticks < 3000 {
            g.play_tick(Input::default());
            ticks += 1;
            let v = g.vp;
            let own: Vec<_> = g.clone().compose_view(v.x0.into(), v.y0.into(), v.w.into(), v.h.into()).into_iter().filter(|(o, _)| *o >= 0).map(|(_, d)| d).collect();
            let tail = &g.draws[g.draws.len() - own.len()..];
            assert_eq!(tail, own.as_slice(), "tick {ticks}");
        }
    }
}
