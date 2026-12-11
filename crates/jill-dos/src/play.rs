//! `play()` level changes, `p_reenter`, `dolevelsong` and `getmac` (DOS JILL.C / macro code).

use crate::{jn, kinds, Episode, Game, Input, Obj};

/// Board name `play()` saves the map under before entering a level (`tempname`).
pub const TEMPNAME: &[u8] = b"\0temp";
/// Board name of a restored save; a death after a restore reloads it, as DOS reloads JNnSAVE.n.
pub const SAVENAME: &[u8] = b"\0save";

/// Board and macro files the host can read.
pub trait Files: FilesClone {
    /// Bytes of a board or macro file, or `None` if missing.
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>>;
}

/// Lets a [`Game`] with its files be cloned (presentation composes from a copy).
pub trait FilesClone {
    /// A boxed copy.
    fn clone_box(&self) -> Box<dyn Files>;
}

impl<T: Files + Clone + 'static> FilesClone for T {
    fn clone_box(&self) -> Box<dyn Files> {
        Box::new(self.clone())
    }
}

impl Clone for Box<dyn Files> {
    fn clone(&self) -> Self {
        self.clone_box()
    }
}

/// `macptr/macofs/maclen` plus the start tick and next-event tick.
#[derive(Clone, Debug, Default)]
pub struct Mac {
    /// Macro bytes.
    pub data: Vec<u8>,
    /// Read offset.
    pub ofs: usize,
    /// `gamecount` when playback started.
    pub base: u16,
    /// Frame of the next event, relative to `base`.
    pub wait: i16,
    /// Latched input.
    pub inp: Input,
}

/// A song request from `play()`: (name, restart even if a song is playing).
pub type SongReq = (Vec<u8>, bool);

impl Game {
    /// `loadboard(name)`: `TEMPNAME` reads the in-memory map snapshot.
    pub fn load_named(&mut self, name: &[u8]) -> bool {
        let data = match name {
            TEMPNAME => self.tempboard.clone(),
            SAVENAME => self.saveboard.clone(),
            _ => self.files.as_mut().and_then(|f| f.read(name)),
        };
        let Some(data) = data else { return false };
        jn::loadboard(self, &data);
        self.curlevel = name.to_vec();
        true
    }

    /// The `newlevel` switch at the top of `play()`'s loop.
    pub fn do_newlevel(&mut self) {
        if self.newlevel.is_empty() {
            return;
        }
        let nl = std::mem::take(&mut self.newlevel);
        let rest = nl[1..].to_vec();
        match nl[0] {
            b'*' => self.song_req = Some((rest, true)),
            b'#' => self.song_req = Some((rest, false)),
            b'&' => {
                self.macabort = 2;
                self.playmac(&rest);
                self.song_req = Some((rest, false));
            }
            b'!' => {
                let gems = self.invcount(3);
                // DOS keeps only the low word of the score, sign-extended.
                let score = self.pl.score as i16 as i32;
                self.load_named(TEMPNAME);
                self.pl.score = score;
                self.tempboard = None;
                for _ in 0..gems {
                    self.addinv(3);
                }
                self.p_reenter(false);
                let c = self.findcheckpt(self.pl.level);
                if self.objs[c as usize].state == 1 && gems < 1 {
                    self.putbotmsg(b"YOU LEFT WITHOUT FINDING A GEM!", 4);
                    let (x, y) = (self.objs[c as usize].xd, self.objs[c as usize].yd);
                    self.moveobj(0, x.into(), y.into());
                    self.pl.level = 0;
                } else if c != 0 {
                    // DOS would killobj(0) (Jill) when no door matches; only pre-DOS-engine map saves get here.
                    self.killobj(c);
                }
                self.level_entered = true;
            }
            _ => {
                let lvl = self.pl.level;
                self.tempboard = Some(jn::saveboard(self));
                let score = self.pl.score as i16 as i32;
                self.load_named(&nl);
                self.pl.level = lvl;
                self.pl.score = score;
                self.p_reenter(false);
                self.level_entered = true;
            }
        }
    }

    /// `p_reenter(respawn)`: place the player at the level's checkpoint; on death in a level, reload it.
    pub fn p_reenter(&mut self, respawn: bool) {
        self.statmodflg |= 0xc000;
        let c = self.findcheckpt(self.pl.level);
        let entry = [self.pl.pad[2], self.pl.pad[3], self.pl.pad[4], self.pl.pad[5]];
        let lvl = self.pl.level;
        let (cx, mut cy) = (self.objs[c as usize].x, self.objs[c as usize].y);
        if self.objs[0].kind != kinds::TINY {
            cy -= 0x10;
        }
        if c > 0 && respawn && self.objs[c as usize].state == 1 {
            let name = self.curlevel.clone();
            self.load_named(&name);
            self.pl.score = i32::from_le_bytes(entry);
            self.pl.health = 6;
            self.pl.level = lvl;
        } else if respawn && self.pad_fix {
            self.rearm_pads();
        }
        let s = self.pl.score.to_le_bytes();
        self.pl.pad[2..6].copy_from_slice(&s);
        self.dolevelsong();
        self.objs[0].x = cx & !7;
        self.objs[0].y = cy;
        self.setorigin();
        for v in self.bd.iter_mut() {
            *v |= 0xc000;
        }
        self.objs[0].state = 4;
        self.objs[0].statecount = 0;
    }

    /// Not DOS: after a death that does not reload the board, put back the level file's used-up PADs and
    /// reset the bridge runs they switch, so one-use bridges (Ep3 level 12) can't trap Jill.
    fn rearm_pads(&mut self) {
        let name = match self.curlevel.as_slice() {
            // On the map (saved as tempname) there are no level PADs to re-arm.
            TEMPNAME => return,
            SAVENAME => {
                let ext = match self.episode { Episode::Two => 2, Episode::Three => 3, Episode::One => 1 };
                format!("{}.jn{ext}", self.pl.level).into_bytes()
            }
            n => n.to_vec(),
        };
        let mut fresh = self.clone();
        if !fresh.load_named(&name) {
            return;
        }
        let live = |g: &Game, p: &Obj| (0..g.numobjs as usize).any(|i| g.objs[i].kind == kinds::PAD && (g.objs[i].x, g.objs[i].y, g.objs[i].counter) == (p.x, p.y, p.counter));
        for i in 0..fresh.numobjs as usize {
            let p = fresh.objs[i].clone();
            if p.kind != kinds::PAD || live(self, &p) || self.numobjs >= 0x100 {
                continue;
            }
            let n = self.numobjs as usize;
            self.objs[n] = Obj { flags: p.flags | 0xc000, ..p.clone() };
            self.numobjs += 1;
            for b in 0..fresh.numobjs as usize {
                let o = &fresh.objs[b];
                if o.kind != kinds::BRIDGER || o.counter != p.counter || (o.xd, o.yd) == (0, 0) {
                    continue;
                }
                let (mut x, mut y) = (i32::from(o.x / 0x10), i32::from(o.y / 0x10));
                let start = fresh.bd(x, y) & 0x3fff;
                while fresh.bd(x, y) & 0x3fff == start && (0..0x80).contains(&x) && (0..0x40).contains(&y) {
                    self.bd[(x * 64 + y) as usize] = start | 0xc000;
                    x += i32::from(o.xd);
                    y += i32::from(o.yd);
                }
            }
        }
    }

    /// `dolevelsong()`: the level checkpoint's song, else checkpoint 0's.
    pub fn dolevelsong(&mut self) {
        let is_song = |t: &Option<Vec<u8>>| matches!(t.as_deref().and_then(|t| t.first()), Some(b'*' | b'#' | b'&'));
        let c = self.findcheckpt(self.pl.level);
        let pick = if c >= 1 && is_song(&self.objs[c as usize].text) { c } else { self.findcheckpt(0) };
        if is_song(&self.objs[pick as usize].text) {
            let t = self.objs[pick as usize].text.clone().unwrap_or_default();
            self.newlevel = t.split(|&b| b == 0).next().unwrap_or(&[]).to_vec();
        }
    }

    /// `playmac(name)`: `stopmac` (reseeds), then start playback from `gamecount` 0.
    pub fn playmac(&mut self, name: &[u8]) {
        self.stopmac();
        self.macaborted = false;
        if let Some(data) = self.files.as_mut().and_then(|f| f.read(name)) {
            self.mac = Some(Mac { data, ..Mac::default() });
            self.gamecount = 0;
        }
    }

    /// `play()` prologue: inventory, origin, level song.
    pub fn start_play(&mut self) {
        self.putbotmsg(b"PRESS F1 FOR HELP!", 4);
        self.initinv();
        self.setorigin();
        self.newlevel.clear();
        self.dolevelsong();
        self.gameover = 0;
    }

    /// `dodemo()` for one demo: load the board, enter at `level`, start the macro.
    pub fn start_demo(&mut self, board: &[u8], level: i16, mac: &[u8]) -> bool {
        self.gamecount = 0;
        self.macabort = 0;
        if !self.load_named(board) {
            return false;
        }
        self.demo = true;
        self.pl.level = level;
        self.p_reenter(false);
        self.drawboard();
        self.playmac(mac);
        if self.mac.is_none() {
            return false;
        }
        self.start_play();
        true
    }

    /// `stopmac()`.
    pub fn stopmac(&mut self) {
        self.mac = None;
        self.srand(12345);
    }

    /// `getmac()`: next tick of macro input; `keyhit` aborts per `macabort`.
    pub fn getmac(&mut self, keyhit: u8) -> Input {
        if keyhit != 0 && (self.macabort == 0 || (self.macabort == 1 && keyhit == 0x1b)) {
            self.stopmac();
            self.macaborted = true;
            return Input::default();
        }
        let gc = self.gamecount;
        let Some(m) = self.mac.as_mut() else { return Input::default() };
        m.inp.key = 0;
        if m.ofs == 0 {
            m.inp = Input::default();
            m.base = gc;
            m.wait = 0;
        }
        let b = |m: &Mac, at: usize| *m.data.get(at).unwrap_or(&0) as i8;
        if i32::from(m.wait) <= i32::from(gc.wrapping_sub(m.base) as i16) {
            let f = b(m, m.ofs) as u8;
            m.ofs += 1;
            if f & 1 != 0 {
                m.inp.dx1 = b(m, m.ofs).into();
                m.ofs += 1;
            }
            if f & 2 != 0 {
                m.inp.dy1 = b(m, m.ofs).into();
                m.ofs += 1;
            }
            if f & 4 != 0 {
                m.inp.fire1 = b(m, m.ofs) != 0;
                m.ofs += 1;
            }
            if f & 8 != 0 {
                m.inp.fire2 = b(m, m.ofs) != 0;
                m.ofs += 1;
            }
            if f & 0x10 != 0 {
                m.inp.key = b(m, m.ofs) as u8;
                m.ofs += 1;
            }
            let w = b(m, m.ofs);
            m.ofs += 1;
            m.wait = if w < 0 {
                let hi = b(m, m.ofs);
                m.ofs += 1;
                i16::from(hi) * 0x80 + (i16::from(w) & 0x7f)
            } else {
                w.into()
            };
        }
        let inp = m.inp;
        if m.ofs >= m.data.len() {
            self.stopmac();
        }
        inp
    }

    /// One pass of `play()`'s loop: level change, input (macro or live), tick.
    pub fn play_tick(&mut self, live: Input) {
        self.level_entered = false;
        self.do_newlevel();
        let next = self.gamecount.wrapping_add(1);
        let inp = if self.mac.is_some() {
            // getmac reads at the incremented gamecount, as checkctrl runs after gamecount++.
            let save = self.gamecount;
            self.gamecount = next;
            let i = self.getmac(live.key);
            self.gamecount = save;
            i
        } else {
            live
        };
        let from_mac = self.mac.is_some();
        self.cheatkeys(inp.key);
        self.tick_inner(inp, from_mac);
    }

    /// `play()`'s triple-key cheats: XXX heals and gives items 10 and 1, ZZZ toggles debug.
    fn cheatkeys(&mut self, key: u8) {
        if key == 0 {
            return;
        }
        let (last, cnt) = self.cheat;
        self.cheat = if key == last { (key, cnt + 1) } else { (key, 1) };
        if self.cheat == (b'X', 3) {
            self.pl.health = 8;
            if self.invcount(10) == 0 {
                self.addinv(10);
            }
            if self.invcount(1) == 0 {
                self.addinv(1);
            }
            self.cheat = (0, 0);
            self.statmodflg |= 0xc000;
        } else if self.cheat == (b'Z', 3) {
            self.cheat = (0, 0);
            self.statmodflg |= 0xc000;
        }
    }
}

#[cfg(test)]
mod tests {
    /// play() opens with putbotmsg("PRESS F1 FOR HELP!", 4): the string in all three EXEs (and DOSBox frames) ends with '!'.
    #[test]
    fn start_play_prints_the_dos_help_line() {
        for ep in [super::super::Episode::One, super::super::Episode::Two, super::super::Episode::Three] {
            let mut g = super::super::Game::new(ep, crate::jn::load_info(&[]));
            g.start_play();
            assert_eq!(g.botmsg, b"PRESS F1 FOR HELP!");
        }
    }
}
