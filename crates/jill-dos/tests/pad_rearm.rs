//! Ep3 level 12: its one-use PADs and bridge come back on a death respawn with `pad_fix`, as DOS never does.

use jill_dos::{jn, kinds, play::Files, Episode, Game};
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

/// Level 12 entered at its checkpoint, or `None` without Ep3 data.
fn level12(fix: bool) -> Option<Game> {
    let mut files = Dir(PathBuf::from(std::env::var_os("JILL_DATA_DIR_EP3")?));
    let dma = files.read(b"jill.dma")?;
    let mut g = Game::new(Episode::Three, jn::load_info(&dma));
    g.files = Some(Box::new(files));
    g.pad_fix = fix;
    assert!(g.load_named(b"12.jn3"));
    g.pl.level = 12;
    g.p_reenter(false);
    Some(g)
}

/// The start bridge's PADs (counter 1) on the board.
fn pads(g: &Game) -> Vec<(i16, i16)> {
    (0..g.numobjs as usize).filter(|&i| g.objs[i].kind == kinds::PAD && g.objs[i].counter == 1).map(|i| (g.objs[i].x, g.objs[i].y)).collect()
}

/// Index of the first start-bridge PAD.
fn first_pad(g: &Game) -> i16 {
    (0..g.numobjs).find(|&i| g.objs[i as usize].kind == kinds::PAD && g.objs[i as usize].counter == 1).unwrap()
}

/// Board codes along row 49 at the bridger (672, 784): the bridge.
fn bridge(g: &Game) -> Vec<u16> {
    (40..50).map(|x| g.bd(x, 49) & 0x3fff).collect()
}

#[test]
fn level12_pads_and_bridge_rearm_only_with_the_fix() {
    for fix in [false, true] {
        let Some(mut g) = level12(fix) else { return };
        let (start_pads, start_bridge) = (pads(&g), bridge(&g));
        if start_pads.len() != 2 {
            return; // v1.2 data: Epic left one PAD, so the bridge opens once and stays open.
        }
        // Step on the first PAD (opens the bridge, PAD used up), lose the second, as in a playtester's run.
        let first = first_pad(&g);
        let counter = g.objs[first as usize].counter;
        g.sendtrig(counter, 3, first);
        g.purgeobjs();
        let second = first_pad(&g);
        g.killobj(second);
        g.purgeobjs();
        assert!(pads(&g).is_empty());
        assert_ne!(bridge(&g), start_bridge, "bridge opened");
        g.p_reenter(true);
        if fix {
            assert_eq!(pads(&g), start_pads, "PADs re-armed");
            assert_eq!(bridge(&g), start_bridge, "bridge back as the level starts");
        } else {
            assert!(pads(&g).is_empty(), "DOS keeps them used up");
        }
    }
}
