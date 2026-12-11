//! Plays a DOS demo macro headlessly: `demo <data dir> <episode 1-3> [board level mac]`; prints a trace.

use jill_dos::{jn, play::Files, Episode, Game, Input};
use std::path::PathBuf;

/// Reads files from a directory, matching names case-insensitively like DOS.
#[derive(Clone)]
struct Dir(PathBuf);

impl Files for Dir {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        let want = String::from_utf8_lossy(name).to_ascii_lowercase();
        std::fs::read_dir(&self.0).ok()?.flatten().find(|e| e.file_name().to_string_lossy().to_ascii_lowercase() == want).and_then(|e| std::fs::read(e.path()).ok())
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(&a[1]);
    let (ep, n) = match a[2].as_str() {
        "2" => (Episode::Two, 2),
        "3" => (Episode::Three, 3),
        _ => (Episode::One, 1),
    };
    let board = a.get(3).cloned().unwrap_or(format!("intro.jn{n}"));
    let level: i16 = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(100);
    let mac = a.get(5).cloned().unwrap_or(format!("jn{n}demo.mac"));
    let mut files = Dir(dir);
    let dma = files.read(b"jill.dma").expect("JILL.DMA");
    let mut g = Game::new(ep, jn::load_info(&dma));
    g.files = Some(Box::new(files));
    assert!(g.start_demo(board.as_bytes(), level, mac.as_bytes()), "demo did not start");
    let mut t = 0u32;
    while g.mac.is_some() && g.gameover == 0 && t < 40000 {
        g.play_tick(Input::default());
        t += 1;
        let p = &g.objs[0];
        let board = if g.curlevel == jill_dos::play::TEMPNAME { "temp".into() } else { String::from_utf8_lossy(&g.curlevel).into_owned() };
        println!("gc{} lvl{} k{} x{} y{} st{} ss{} sc{} hp{} n{} mac{} {board}", g.gamecount, g.pl.level, p.kind, p.x, p.y, p.state, p.substate, p.statecount, g.pl.health, g.numobjs, g.mac.is_some() as u8);
    }
    println!("end t{t} score{} level{} board {}", g.pl.score, g.pl.level, String::from_utf8_lossy(&g.curlevel));
}
