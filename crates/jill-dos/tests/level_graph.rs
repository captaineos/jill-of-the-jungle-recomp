//! Progression check: from each episode's map, every CHECKPT on every reachable board is touched in turn; every board
//! it leads to must load and the episode's winning checkpoint (state 3) must be reachable.

use jill_dos::{jn, kinds, play::Files, Episode, Game, Input};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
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

/// Board name as a lowercase string.
fn board(g: &Game) -> String {
    String::from_utf8_lossy(&g.curlevel).to_ascii_lowercase()
}

/// Walks the board graph of one episode; returns (edges, won, unreached level files), or None without data.
fn walk(ep: Episode, n: u8, map: &[u8], start: i16) -> Option<(BTreeMap<String, BTreeSet<String>>, bool, Vec<String>)> {
    let var = if n == 1 { "JILL_DATA_DIR".to_owned() } else { format!("JILL_DATA_DIR_EP{n}") };
    let dir = PathBuf::from(std::env::var_os(var)?);
    let mut files = Dir(dir.clone());
    let dma = files.read(b"jill.dma")?;
    let mut g = Game::new(ep, jn::load_info(&dma));
    g.files = Some(Box::new(files));
    assert!(g.load_named(map));
    g.pl.level = start;
    g.p_reenter(false);
    g.start_play();
    g.invincible = true;
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut seen = BTreeSet::from([board(&g)]);
    let mut queue = VecDeque::from([g]);
    let mut won = false;
    while let Some(g0) = queue.pop_front() {
        let here = board(&g0);
        let cps: Vec<usize> = (0..g0.numobjs as usize).filter(|&i| i > 0 && g0.objs[i].kind == kinds::CHECKPT).collect();
        for i in cps {
            let mut g = g0.clone();
            (g.objs[0].x, g.objs[0].y) = (g.objs[i].x, g.objs[i].y);
            g.setorigin();
            for _ in 0..40 {
                g.pl.health = 8;
                g.play_tick(Input::default());
                if g.gameover != 0 || board(&g) != here {
                    break;
                }
            }
            if g.gameover == 2 {
                won = true;
                edges.entry(here.clone()).or_default().insert("WIN".into());
            } else if board(&g) != here {
                let to = board(&g);
                assert!(g.numobjs > 0 && g.objs[0].kind != kinds::KILLME, "{here} -> {to}: board did not load");
                edges.entry(here.clone()).or_default().insert(to.clone());
                if seen.insert(to) {
                    queue.push_back(g);
                }
            }
        }
    }
    let ext = format!(".jn{n}");
    let unreached = std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.file_name().to_string_lossy().to_ascii_lowercase()).filter(|f| f.ends_with(&ext) && !seen.contains(f)).collect();
    Some((edges, won, unreached))
}

#[test]
fn every_episode_can_be_finished_from_its_map() {
    for (ep, n, map, start) in [(Episode::One, 1, &b"map.jn1"[..], 127), (Episode::Two, 2, b"0.jn2", 0), (Episode::Three, 3, b"map.jn3", 0)] {
        let Some((edges, won, unreached)) = walk(ep, n, map, start) else {
            eprintln!("skip: no Ep{n} data");
            continue;
        };
        for (from, to) in &edges {
            eprintln!("ep{n} {from} -> {to:?}");
        }
        eprintln!("ep{n} boards never entered: {unreached:?}");
        assert!(won, "ep{n}: winning checkpoint not reachable");
        assert_eq!(unreached, vec![format!("intro.jn{n}")], "ep{n}: only the title board is never played");
    }
}
