//! Jill of the Jungle game logic ported from the DOS executables.
//!
//! The DOS game is Turbo C 2.0 (large model). Its symbol table names every
//! routine; this crate keeps those names (`cando`, `trymove`, `msg_boulder`,
//! ...) so each Rust function maps to one DOS routine. DOS `int` is 16-bit:
//! state is stored as `i16` and arithmetic wraps like the original.

pub mod block;
pub mod jn;
pub mod kinds;
pub mod obj;
pub mod play;
pub mod player;

use kinds::Kind;

/// Board width in cells.
pub const BOARD_W: usize = 128;
/// Board height in cells.
pub const BOARD_H: usize = 64;
/// Size of the DOS `objs[]` array.
pub const MAX_OBJS: usize = 258;

/// Info (DMA) flag: passable (in memory, DMA flags are XOR 0x4006).
pub const F_PASS: u16 = 0x0001;
/// Info flag: not a stair (inverted DMA STAIR bit).
pub const F_NOSTAIR: u16 = 0x0002;
/// Info flag: vine.
pub const F_VINE: u16 = 0x0004;
/// Info flag: `msg_block` on touch.
pub const F_MSGTOUCH: u16 = 0x0008;
/// Info flag: `msg_block` draws the cell.
pub const F_MSGDRAW: u16 = 0x0010;
/// Info flag: `msg_block` updates the cell.
pub const F_MSGUPDATE: u16 = 0x0020;
/// Info flag: water.
pub const F_WATER: u16 = 0x2000;

/// Which game's tables and rules apply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Episode {
    /// Jill of the Jungle.
    One,
    /// Jill Goes Underground.
    Two,
    /// Jill Saves the Prince.
    Three,
}

/// One entry of `objs[]` (the JN 31-byte record).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Obj {
    /// Object kind (index into the kind tables).
    pub kind: u8,
    /// World x in pixels.
    pub x: i16,
    /// World y in pixels.
    pub y: i16,
    /// X speed / kind-specific.
    pub xd: i16,
    /// Y speed / kind-specific.
    pub yd: i16,
    /// Width.
    pub xl: i16,
    /// Height.
    pub yl: i16,
    /// State.
    pub state: i16,
    /// Sub-state.
    pub substate: i16,
    /// State counter.
    pub statecount: i16,
    /// Counter / trigger id.
    pub counter: i16,
    /// Flags (0xc000 = redraw bits).
    pub flags: u16,
    /// `inside` string (checkpoint target, text), if any.
    pub text: Option<Vec<u8>>,
    /// Info field.
    pub info1: i16,
    /// Hit cool-down ticks.
    pub zaphold: i16,
}

/// The 70-byte player save block `pl`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pl {
    /// Current level number (0 = map).
    pub level: i16,
    /// Health 0..8.
    pub health: i16,
    /// Inventory length.
    pub numinv: i16,
    /// Inventory items.
    pub inv: [i16; 16],
    /// Score.
    pub score: i32,
    /// Remaining bytes (pad[0] = hurt flag, pad[2..6] = score at level entry).
    pub pad: [u8; 28],
}

/// One `info[]` entry (from the DMA file).
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    /// Shape: table << 8 | index (0x4000 = opaque).
    pub sh: u16,
    /// Flags (DMA flags XOR 0x4006).
    pub flags: u16,
    /// Name.
    pub name: String,
}

/// Player input for one tick (`dx1`, `dy1`, `fire1`, `fire2`, `key`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Input {
    /// -1 left, 1 right.
    pub dx1: i16,
    /// -1 up, 1 down.
    pub dy1: i16,
    /// Jump button.
    pub fire1: bool,
    /// Fire button.
    pub fire2: bool,
    /// Upper-case key pressed this tick (0 = none).
    pub key: u8,
}

/// Something drawn this frame, in DOS draw order.
#[derive(Clone, Debug, PartialEq)]
pub enum Draw {
    /// `drawshape(gamevp, sh, x, y)` in world coordinates.
    Shape {
        /// Shape word.
        sh: u16,
        /// World x.
        x: i16,
        /// World y.
        y: i16,
    },
    /// `drawshape` through a viewport whose bottom edge is world y `bottom` (player rising, state 4).
    Clipped {
        /// Shape word.
        sh: u16,
        /// World x.
        x: i16,
        /// World y.
        y: i16,
        /// World y below which nothing is drawn.
        bottom: i16,
    },
    /// `drawshape` of a font-tileset glyph after `fontcolor(gamevp, fg, -1)`.
    Glyph {
        /// Shape word.
        sh: u16,
        /// World x.
        x: i16,
        /// World y.
        y: i16,
        /// Foreground colour.
        fg: i16,
    },
    /// `wprint` text in world coordinates.
    Text {
        /// Text bytes.
        text: Vec<u8>,
        /// World x.
        x: i16,
        /// World y.
        y: i16,
        /// Font (1 = 6px, 2 = 8px).
        font: i16,
        /// Foreground colour.
        fg: i16,
        /// Background colour (-1 none).
        bg: i16,
    },
}

/// The DOS viewport (`gamevp`): position on screen, size, scroll origin.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    /// Width in pixels (232).
    pub w: i16,
    /// Height in pixels (160).
    pub h: i16,
    /// World x of the left edge.
    pub x0: i16,
    /// World y of the top edge.
    pub y0: i16,
}

/// Whole-game state: the DOS globals that gameplay touches.
#[derive(Clone)]
pub struct Game {
    /// Episode rules.
    pub episode: Episode,
    /// Kind tables for the episode.
    pub kinds: &'static [Kind],
    /// `bd[x][y]` (128 x 64), low 14 bits = map code, 0xc000 = redraw.
    pub bd: Vec<u16>,
    /// `textposn[40]`: VCL text offsets; DOS keeps them just before `bd`, so a read left of the map sees them.
    pub textposn: [u32; 40],
    /// `objs[]`.
    pub objs: Vec<Obj>,
    /// Live object count.
    pub numobjs: i16,
    /// Player block.
    pub pl: Pl,
    /// `info[]` indexed by map code.
    pub info: Vec<Info>,
    /// Player state flags (bit 1: on ground, bit 2: invulnerable).
    pub stateinfo: [u16; 6],
    /// Viewport.
    pub vp: View,
    /// Port 75% zoom: the larger area shown (x0, y0, w, h); objects in it count as on screen. `None` = DOS.
    pub view_extra: Option<(i32, i32, i32, i32)>,
    /// Screen size in cells (15 x 11).
    pub scrnxs: i16,
    /// Screen height in cells.
    pub scrnys: i16,
    /// Scroll requested this tick.
    pub scrollxd: i16,
    /// Scroll requested this tick.
    pub scrollyd: i16,
    /// Previous tick's scroll.
    pub oldscrollxd: i16,
    /// Previous tick's scroll.
    pub oldscrollyd: i16,
    /// Player position before this tick's update.
    pub oldx0: i16,
    /// Player position before this tick's update.
    pub oldy0: i16,
    /// Objects in update range this tick.
    pub scrnobjs: Vec<i16>,
    /// The DOS `scrnobjs[]` array; entries past the live list keep stale values from earlier ticks.
    pub scrnbuf: [i16; 0xc1],
    /// Tick counter.
    pub gamecount: u16,
    /// Turbo C `rand` state.
    pub seed: u32,
    /// Input for this tick.
    pub inp: Input,
    /// Jump must be released before it counts again.
    pub fire1off: bool,
    /// Fire must be released before it counts again.
    pub fire2off: bool,
    /// Status-bar redraw flags.
    pub statmodflg: u16,
    /// Bottom message text.
    pub botmsg: Vec<u8>,
    /// Bottom message colour.
    pub botcol: i16,
    /// Bottom message ticks left.
    pub bottime: i16,
    /// Pending level change (`*song`, `#song`, `&mac`, `!`, or a board name).
    pub newlevel: Vec<u8>,
    /// 0 playing, 1 quit, 2 won (show ending pages).
    pub gameover: i16,
    /// Sounds requested since the host last took them, in order: (priority, number). Touch passes outside a tick (`drawboard`) add here too.
    pub sounds: Vec<(i16, i16)>,
    /// Old indices the last tick's `purgeobjs` removed, ascending (presentation pairs objects across the compaction).
    pub purged: Vec<usize>,
    /// Draw list built by [`Game::refresh`].
    pub draws: Vec<Draw>,
    /// Per-kind first-time hint flags (`first_*`).
    pub first: [bool; 16],
    /// Tick of the last splash sound.
    pub lastwater: u16,
    /// Board and macro file source for level changes.
    pub files: Option<Box<dyn play::Files>>,
    /// Name of the loaded board (`curlevel`).
    pub curlevel: Vec<u8>,
    /// Map snapshot saved on level entry (`tempname`).
    pub tempboard: Option<Vec<u8>>,
    /// Board of the restored save game.
    pub saveboard: Option<Vec<u8>>,
    /// Song change requested by `play()`.
    pub song_req: Option<play::SongReq>,
    /// Macro being played back.
    pub mac: Option<play::Mac>,
    /// 0 any key aborts the macro, 1 only Esc, 2 none.
    pub macabort: i16,
    /// A key aborted the macro.
    pub macaborted: bool,
    /// A board was loaded by the last `play_tick`.
    pub level_entered: bool,
    /// Idle fidget picked by the player (`fidgetnum`).
    pub fidgetnum: i16,
    /// First-pickup message counters (`inv_first`).
    pub inv_first: [i16; 11],
    /// Digitized sound on (`vocflag`): true, the Sound Blaster setup the port reproduces (checkpoints then play VCL 5).
    pub vocflag: bool,
    /// Cheat-key tracker: last key and repeat count.
    pub cheat: (u8, i16),
    /// VCL text window the host must show (`dotextmsg`).
    pub textmsg: Option<i16>,
    /// Port option: `p_ouch` does nothing.
    pub invincible: bool,
    /// Display is CGA (`x_ourmode == 0`): presentation only, it hides the MAPDEMO caption.
    pub cga: bool,
    /// Attract-mode demo (`play(1)`): keeps a MAPDEMO caption object alive.
    pub demo: bool,
    /// Animate Ep1 water and lava as v1.0 did, instead of 1.2(d)'s write-back bug (on by default).
    pub ep1_anim_fix: bool,
    /// End a drowning death held at the map's bottom edge, where DOS softlocks (on by default).
    pub sink_fix: bool,
    /// Re-arm used-up PADs and their bridges when a death respawn keeps the board (on by default).
    pub pad_fix: bool,
}

impl Game {
    /// Builds an empty game for `episode` with the DMA `info` table.
    pub fn new(episode: Episode, info: Vec<Info>) -> Self {
        let kinds: &'static [Kind] = match episode {
            Episode::One => &kinds::KINDS_EP1,
            _ => &kinds::KINDS_EP23,
        };
        let mut stateinfo = [0u16; 6];
        stateinfo[0] |= 1;
        stateinfo[2] |= 1;
        stateinfo[4] |= 2;
        stateinfo[5] |= 2;
        Game {
            episode,
            kinds,
            bd: vec![0; BOARD_W * BOARD_H],
            objs: vec![Obj::default(); MAX_OBJS],
            numobjs: 0,
            pl: Pl::default(),
            info,
            stateinfo,
            vp: View { w: 232, h: 160, x0: 0, y0: 0 },
            view_extra: None,
            scrnxs: 15,
            scrnys: 11,
            scrollxd: 0,
            scrollyd: 0,
            oldscrollxd: 0,
            oldscrollyd: 0,
            oldx0: 0,
            oldy0: 0,
            scrnobjs: Vec::new(),
            scrnbuf: [0; 0xc1],
            gamecount: 0,
            seed: 12345,
            inp: Input::default(),
            fire1off: false,
            fire2off: false,
            statmodflg: 0,
            botmsg: Vec::new(),
            botcol: 0,
            bottime: 0,
            newlevel: Vec::new(),
            gameover: 0,
            sounds: Vec::new(),
            purged: Vec::new(),
            draws: Vec::new(),
            first: [false; 16],
            lastwater: 0,
            files: None,
            curlevel: Vec::new(),
            tempboard: None,
            saveboard: None,
            song_req: None,
            mac: None,
            macabort: 0,
            macaborted: false,
            level_entered: false,
            fidgetnum: 0,
            inv_first: obj::b::INV_FIRST,
            vocflag: true,
            cheat: (0, 0),
            textmsg: None,
            textposn: [0; 40],
            invincible: false,
            cga: false,
            demo: false,
            ep1_anim_fix: true,
            sink_fix: true,
            pad_fix: true,
        }
    }

    // ---- helpers ------------------------------------------------------

    /// `bd[x][y]` unchecked as in DOS: one column past either edge reads the DS words beside the map.
    pub fn bd(&self, x: i32, y: i32) -> u16 {
        let i = x * 64 + y;
        if (0..0x2000).contains(&i) {
            return self.bd[i as usize];
        }
        self.ds_near_bd(i).unwrap_or(self.bd[i as usize & 0x1fff])
    }

    /// The DS word at `bd + 2 * i` for `i` just outside the map (measured in DOSBox for all three EXEs), else `None`.
    fn ds_near_bd(&self, i: i32) -> Option<u16> {
        let ep1 = self.episode == Episode::One;
        if (-64..0).contains(&i) {
            // Before bd: the tail of textposn[40] (u32), then the variables declared just before bd.
            let r = (i + 64) as usize;
            let (start, tail): (usize, Vec<u16>) = if ep1 {
                // soundptr, textmsglen (112 at play start), clockcount, soundcount, notepriority, samppriority.
                (52, vec![0, 112, 0, 0, 0, 0, self.lastwater, self.fidgetnum as u16, self.oldx0 as u16, self.oldy0 as u16])
            } else {
                // xtickrate, xclockval, xclockrate, textmsglen (100 at play start).
                (48, vec![3136, 196, 333, 100, self.lastwater, self.fidgetnum as u16, self.oldx0 as u16, self.oldy0 as u16])
            };
            let words = 64 - tail.len();
            return Some(if r < words {
                let b = start + 2 * r;
                (self.textposn[b / 4] >> (8 * (b % 4))) as u16
            } else {
                tail[r - words]
            });
        }
        let j = (i - 0x2000) as usize;
        if j < 35 {
            // After bd: pl (level, health, numinv, inv[16], score, pad[28]).
            let pl = &self.pl;
            return Some(match j {
                0 => pl.level as u16,
                1 => pl.health as u16,
                2 => pl.numinv as u16,
                3..=18 => pl.inv[j - 3] as u16,
                19 => pl.score as u16,
                20 => (pl.score >> 16) as u16,
                _ => u16::from_le_bytes([pl.pad[2 * (j - 21)], pl.pad[2 * (j - 21) + 1]]),
            });
        }
        if j < 35 + 32 {
            // Then info[]: sh, flags, far name pointer (info[0] from the DMA, malloc'd; 1..7 keep the default name in DS).
            let (e, f) = ((j - 35) / 4, (j - 35) % 4);
            let (def_off, ds_seg, info0_seg) = match self.episode {
                Episode::One => (6120, 9301, 13522),
                Episode::Two => (5924, 7898, 11946),
                _ => (5934, 7886, 12685),
            };
            return Some(match (f, e) {
                (0, _) => self.info[e].sh,
                (1, _) => self.info[e].flags,
                (2, 0) => 8,
                (2, _) => def_off,
                (_, 0) => info0_seg,
                _ => ds_seg,
            });
        }
        None
    }

    /// Sets `textposn` from the VCL file's text offset table (bytes 400..560).
    pub fn set_textposn(&mut self, vcl: &[u8]) {
        for (k, t) in self.textposn.iter_mut().enumerate() {
            if let Some(b) = vcl.get(400 + 4 * k..404 + 4 * k) {
                *t = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
        }
    }

    /// `info[bd[x][y]].flags`.
    pub fn cellflags(&self, x: i32, y: i32) -> u16 {
        self.info_of(self.bd(x, y)).flags
    }

    /// `info[code]` with the DOS 16-bit index wrap (`code * 8` keeps 13 bits).
    pub fn info_of(&self, code: u16) -> &Info {
        &self.info[(code & 0x1fff) as usize]
    }

    /// `stateinfo[state]`, reading on into `statmodflg`, `gamecount` and
    /// `kindflags` for states past 5 as the unchecked DOS index does.
    pub fn stinfo(&self, state: i16) -> u16 {
        match state {
            0..=5 => self.stateinfo[state as usize],
            6 => self.statmodflg,
            7 => self.gamecount,
            s if s >= 8 && ((s - 8) as usize) < self.kinds.len() => self.kinds[(s - 8) as usize].flags,
            _ => 0,
        }
    }

    /// Kind of object `n`.
    pub fn kind(&self, n: i16) -> &'static Kind {
        &self.kinds[self.objs[n as usize].kind as usize]
    }

    /// Object `n`.
    pub fn o(&mut self, n: i16) -> &mut Obj {
        &mut self.objs[n as usize]
    }

    /// Turbo C `rand()`.
    pub fn rand(&mut self) -> i16 {
        self.seed = self.seed.wrapping_mul(0x015A_4E35).wrapping_add(1);
        ((self.seed >> 16) & 0x7fff) as i16
    }

    /// Turbo C `srand()`.
    pub fn srand(&mut self, s: u16) {
        self.seed = u32::from(s);
    }

    /// `snd_play(pri, num)`.
    pub fn snd_play(&mut self, pri: i16, num: i16) {
        self.sounds.push((pri, num));
    }

    /// `drawshape(gamevp, sh, x, y)`.
    pub fn drawshape(&mut self, sh: i32, x: i32, y: i32) {
        self.draws.push(Draw::Shape { sh: sh as u16, x: x as i16, y: y as i16 });
    }

    /// `putbotmsg(text, col)`.
    pub fn putbotmsg(&mut self, text: &[u8], col: i16) {
        self.botmsg = text.to_vec();
        self.botcol = col;
        self.bottime = 0x50;
        self.statmodflg |= 0xc000;
    }

    // ---- JUNGLE: board -------------------------------------------------

    /// `setboard(x, y, v)`.
    pub fn setboard(&mut self, x: i32, y: i32, v: u16) {
        if (0..128).contains(&x) && (0..64).contains(&y) {
            self.bd[(x * 64 + y) as usize] = v;
        }
    }

    /// `modboard(x, y)`: mark a cell for redraw.
    pub fn modboard(&mut self, x: i32, y: i32) {
        if (0..128).contains(&x) && (0..64).contains(&y) {
            self.bd[(x * 64 + y) as usize] |= 0xc000;
        }
    }

    /// `notemod(n)`: mark the cells under object `n` for redraw.
    pub fn notemod(&mut self, n: i16) {
        let o = &self.objs[n as usize];
        let (x, y, xl, yl) = (o.x as i32, o.y as i32, o.xl as i32, o.yl as i32);
        for cy in (y >> 4)..((y + yl + 15) >> 4) {
            for cx in (x >> 4)..((x + xl + 15) >> 4) {
                self.modboard(cx, cy);
            }
        }
    }

    // ---- JUNGLE: objects -----------------------------------------------

    /// `countobj(kind)`.
    pub fn countobj(&self, kind: u8) -> i16 {
        self.objs[..self.numobjs as usize].iter().filter(|o| o.kind == kind).count() as i16
    }

    /// `findcheckpt(level)`: index of the checkpoint for `level`, or 0.
    pub fn findcheckpt(&self, level: i16) -> i16 {
        (0..self.numobjs)
            .find(|&i| self.objs[i as usize].kind == kinds::CHECKPT && self.objs[i as usize].counter == level)
            .unwrap_or(0)
    }

    /// `killobj(n)`.
    pub fn killobj(&mut self, n: i16) {
        let o = self.o(n);
        o.flags |= 0xc000;
        o.kind = kinds::KILLME;
    }

    /// `addobj(kind, x, y)`: returns the new index (DOS stops growing at 256).
    pub fn addobj(&mut self, kind: u8, x: i32, y: i32) -> i16 {
        let k = self.kinds[kind as usize];
        let n = self.numobjs as usize;
        self.objs[n] = Obj { kind, x: x as i16, y: y as i16, xl: k.xl, yl: k.yl, ..Obj::default() };
        if self.numobjs < 0x100 {
            self.numobjs += 1;
        }
        self.numobjs - 1
    }

    /// `setobjsize(n)`: size from the kind, or from the text for TEXT6/TEXT8/SCORE.
    pub fn setobjsize(&mut self, n: i16) {
        let k = *self.kind(n);
        let len = self.objs[n as usize].text.as_ref().map_or(0, |t| t.len() as i16);
        let o = &mut self.objs[n as usize];
        o.xl = k.xl;
        o.yl = k.yl;
        match o.kind {
            kinds::TEXT6 => o.xl = len * 6,
            kinds::TEXT8 => o.xl = len << 3,
            kinds::SCORE => {
                let digits = o.state.to_string().len() as i16;
                o.xl = (digits + 2) * self.kinds[kinds::SCORE as usize].xl;
            }
            _ => {}
        }
    }

    /// `moveobj(n, x, y)`: clamps to the board.
    pub fn moveobj(&mut self, n: i16, x: i32, y: i32) {
        let o = &mut self.objs[n as usize];
        let y = if y < 0 { 0 } else if 0x3f0 - (o.yl as i32) < y { 0x3f0 - o.yl as i32 } else { y };
        let x = if x < 0 { 0 } else if 0x7f0 - (o.xl as i32) < x { 0x7f0 - o.xl as i32 } else { x };
        o.x = x as i16;
        o.y = y as i16;
    }

    /// `cando(n, x, y, mask)`: AND of cell flags under the box at (x, y).
    /// Rows at or above the object's current feet count as not-stair.
    pub fn cando(&self, n: i16, x: i32, y: i32, mask: u16) -> u16 {
        let o = &self.objs[n as usize];
        let kyl = self.kinds[o.kind as usize].yl as i32;
        let mut below: u16 = 2;
        let mut r: u16 = 0xffff;
        for cy in (y >> 4)..((o.yl as i32 + y + 15) >> 4) {
            if (o.y as i32 + kyl + 15) >> 4 <= cy {
                below = 0;
            }
            for cx in (x >> 4)..((o.xl as i32 + x + 15) >> 4) {
                r &= (self.cellflags(cx, cy) | below) & mask;
            }
        }
        r
    }

    /// `objdo(n, x, y, mask)`: AND of cell flags under the box.
    pub fn objdo(&self, n: i16, x: i32, y: i32, mask: u16) -> u16 {
        let o = &self.objs[n as usize];
        let mut r: u16 = 0xffff;
        for cy in (y >> 4)..((o.yl as i32 + y + 15) >> 4) {
            for cx in (x >> 4)..((o.xl as i32 + x + 15) >> 4) {
                r &= self.cellflags(cx, cy) & mask;
            }
        }
        r
    }

    /// `standfloor(n, dx, dy)`: 1 when the box at (x+dx, y+dy) rests on a
    /// cell boundary and no cell under it is passable-and-not-stair.
    pub fn standfloor(&self, n: i16, dx: i32, dy: i32) -> bool {
        let o = &self.objs[n as usize];
        let x = o.x as i32 + dx;
        let y = o.y as i32 + dy;
        if (o.yl as i32 + y) & 0xf != 0 {
            return false;
        }
        let row = (o.yl as i32 + y - 1) / 16 + 1;
        for cx in (x >> 4)..((o.xl as i32 + x + 15) >> 4) {
            if self.cellflags(cx, row) & 3 == 3 {
                return false;
            }
        }
        true
    }

    /// `trymove(n, x, y)`: 1 moved, 2 only y, 4 only x, 0 blocked.
    pub fn trymove(&mut self, n: i16, x: i32, y: i32) -> i16 {
        let oy = self.objs[n as usize].y as i32;
        let ox = self.objs[n as usize].x as i32;
        let m = if oy < y { 3 } else { 1 };
        if self.cando(n, x, y, m) == m {
            self.moveobj(n, x, y);
            1
        } else if self.cando(n, ox, y, m) == m {
            self.moveobj(n, ox, y);
            2
        } else if self.cando(n, x, oy, m) == m {
            self.moveobj(n, x, oy);
            4
        } else {
            0
        }
    }

    /// `justmove(n, x, y)`.
    pub fn justmove(&mut self, n: i16, x: i32, y: i32) -> bool {
        let ok = self.cando(n, x, y, 1) != 0;
        if ok {
            self.moveobj(n, x, y);
        }
        ok
    }

    /// `trymovey(n, x, y)`: player vertical move carrying `dx1` as xd.
    pub fn trymovey(&mut self, n: i16, x: i32, y: i32) -> bool {
        if self.cando(n, x, y, 3) == 3 {
            self.moveobj(n, x, y);
            self.objs[n as usize].xd = self.inp.dx1;
            return true;
        }
        let ox = self.objs[n as usize].x as i32;
        if self.cando(n, ox, y, 3) != 3 {
            self.objs[n as usize].xd = 0;
            return false;
        }
        self.moveobj(n, ox, y);
        self.objs[n as usize].xd = 0;
        true
    }

    /// `crawl(n, dx, dy)`: move only while standing on a floor.
    pub fn crawl(&mut self, n: i16, dx: i32, dy: i32) -> bool {
        let x = self.objs[n as usize].x as i32 + dx;
        let y = self.objs[n as usize].y as i32 + dy;
        if !self.standfloor(n, dx, dy) || self.cando(n, x, y, 1) != 1 {
            return false;
        }
        self.moveobj(n, x, y);
        true
    }

    /// `fishdo(n, x, y)`: move only through passable water.
    pub fn fishdo(&mut self, n: i16, x: i32, y: i32) -> bool {
        let ok = self.objdo(n, x, y, 0x2001) == 0x2001;
        if ok {
            self.moveobj(n, x, y);
        }
        ok
    }

    /// `onscreen(n)`.
    pub fn onscreen(&self, n: i16) -> bool {
        let o = &self.objs[n as usize];
        let v = self.vp;
        !((o.x as i32 + o.xl as i32) < v.x0 as i32
            || (o.y as i32 + o.yl as i32) < v.y0 as i32
            || (v.x0 as i32 + v.w as i32) < o.x as i32
            || (v.y0 as i32 + v.h as i32) < o.y as i32)
            || self.view_extra.is_some_and(|(x0, y0, w, h)| {
                !((o.x as i32 + o.xl as i32) < x0 || (o.y as i32 + o.yl as i32) < y0 || x0 + w < o.x as i32 || y0 + h < o.y as i32)
            })
    }

    /// `seekplayer(n)`: sign of the direction from `n` to the player.
    pub fn seekplayer(&self, n: i16) -> (i16, i16) {
        let (a, p) = (&self.objs[n as usize], &self.objs[0]);
        (((a.x < p.x) as i16) - ((p.x < a.x) as i16), ((a.y < p.y) as i16) - ((p.y < a.y) as i16))
    }

    /// `pointvect(a, b, len)`: integer vector of length `len` from b to a.
    pub fn pointvect(&self, a: i16, b: i16, len: i32) -> (i16, i16) {
        let dx = (self.objs[a as usize].x as i32 - self.objs[b as usize].x as i32) as i16 as i32;
        let dy = (self.objs[a as usize].y as i32 - self.objs[b as usize].y as i32) as i16 as i32;
        let sg = |v: i32| (v > 0) as i32 - (v < 0) as i32;
        if dx == 0 {
            if dy == 0 {
                return (0, 0);
            }
            return (0, (sg(dy) * len) as i16);
        }
        if dy == 0 {
            return ((sg(dx) * len) as i16, 0);
        }
        if dx.abs() <= dy.abs() {
            ((((dx * len) as i16 as i32) / dy.abs()) as i16, (sg(dy) * len) as i16)
        } else {
            ((sg(dx) * len) as i16, (((dy * len) as i16 as i32) / dx.abs()) as i16)
        }
    }

    /// `vectdist(a, b)`: Manhattan distance.
    pub fn vectdist(&self, a: i16, b: i16) -> i16 {
        let dx = self.objs[a as usize].x.wrapping_sub(self.objs[b as usize].x);
        let dy = self.objs[a as usize].y.wrapping_sub(self.objs[b as usize].y);
        dx.wrapping_abs().wrapping_add(dy.wrapping_abs())
    }

    /// `trybreakwall(n, x, y)`: breaks map code 0xa7 cells under the box.
    pub fn trybreakwall(&mut self, n: i16, x: i32, y: i32) -> i16 {
        let (xl, yl) = (self.objs[n as usize].xl as i32, self.objs[n as usize].yl as i32);
        let mut hits = 0;
        for cx in x / 16..=(xl + x) / 16 {
            for cy in y / 16..=(yl + y) / 16 {
                if self.bd(cx, cy) & 0x3fff == 0xa7 {
                    self.setboard(cx, cy, 0);
                    hits += 1;
                    if hits == 1 {
                        self.explode1(cx << 4, cy << 4, 5);
                        self.snd_play(2, 0x31);
                    }
                }
            }
        }
        hits
    }

    /// `explode1(x, y, n)`: spawn `n` debris particles.
    pub fn explode1(&mut self, x: i32, y: i32, count: i32) {
        for _ in 0..count {
            self.addobj(kinds::EXPL1, x, y);
            let n = self.numobjs as usize - 1;
            self.objs[n].xd = self.rand() % 7 - 3;
            self.objs[n].yd = self.rand() % 11 - 8;
            self.objs[n].state = self.rand() % 3;
        }
    }

    /// `explode2(n)`: spawn a puff centred under object `n`.
    pub fn explode2(&mut self, n: i16) {
        let o = &self.objs[n as usize];
        let k = self.kinds[kinds::EXPL2 as usize];
        let x = o.x as i32 + (o.xl as i32 - k.xl as i32) / 2;
        let y = o.y as i32 + o.yl as i32 - k.yl as i32;
        self.addobj(kinds::EXPL2, x, y);
    }

    /// `hitplayer(n)`: hurt the player once per 3-tick `zaphold`.
    pub fn hitplayer(&mut self, n: i16) {
        if self.objs[n as usize].zaphold == 0 && self.stinfo(self.objs[0].state) & 2 == 0 {
            self.p_ouch(1, 0);
        }
        self.objs[n as usize].zaphold = 3;
    }

    /// `playerkill(n)`: score, redraw and remove object `n`.
    pub fn playerkill(&mut self, n: i16) {
        let s = self.kind(n).score;
        let (x, y) = (self.objs[n as usize].x as i32, self.objs[n as usize].y as i32);
        self.addscore(s, x, y);
        self.notemod(n);
        self.killobj(n);
    }

    /// `addscore(v, x, y)`: floating score and total.
    pub fn addscore(&mut self, v: i16, x: i32, y: i32) {
        let i = self.addobj(kinds::SCORE, x, y);
        if i != 0 {
            let px = self.objs[0].x as i32;
            let o = &mut self.objs[i as usize];
            o.state = v;
            o.counter = 0x10;
            o.xd = (((px < x) as i16) - ((x < px) as i16)) * 2;
            o.yd = 3;
            self.setobjsize(i);
        }
        self.statmodflg |= 0xc000;
        self.pl.score = self.pl.score.wrapping_add(i32::from(v));
    }

    /// `addtext(text, kind, x, y)`: floating text object.
    pub fn addtext(&mut self, text: &[u8], kind: u8, x: i32, y: i32) {
        let i = self.addobj(kind, x, y);
        if i != 0 {
            let o = &mut self.objs[i as usize];
            o.counter = 0x40;
            o.text = Some(text.to_vec());
            o.xd = 2;
            o.yd = -1;
            self.setobjsize(i);
        }
    }

    /// `sendtrig(counter, msg, z)`: message every trigger target with `counter`.
    pub fn sendtrig(&mut self, counter: i16, msg: i16, z: i16) {
        let mut i = 0;
        while i < self.numobjs {
            if self.kind(i).flags & 0x100 != 0 && self.objs[i as usize].counter == counter {
                self.objmsg(i, msg, z);
            }
            i += 1;
        }
    }

    // ---- JUNGLE: inventory --------------------------------------------

    /// `addinv(item)`.
    pub fn addinv(&mut self, item: i16) {
        if self.pl.numinv < 15 {
            self.statmodflg |= 0xc000;
            self.pl.inv[self.pl.numinv as usize] = item;
            self.pl.numinv += 1;
        }
    }

    /// `takeinv(item)`: remove the first `item`; true if found.
    pub fn takeinv(&mut self, item: i16) -> bool {
        let n = self.pl.numinv as usize;
        let Some(i) = self.pl.inv[..n].iter().position(|&v| v == item) else { return false };
        self.pl.inv.copy_within(i + 1..n, i);
        self.pl.numinv -= 1;
        self.statmodflg |= 0xc000;
        true
    }

    /// `invcount(item)`.
    pub fn invcount(&self, item: i16) -> i16 {
        self.pl.inv[..self.pl.numinv as usize].iter().filter(|&&v| v == item).count() as i16
    }

    /// `initinv()`: full health, drop the 0 items.
    pub fn initinv(&mut self) {
        self.pl.health = 6;
        while self.takeinv(0) {}
    }

    // ---- JUNGLE: player life ------------------------------------------

    /// `p_ouch(dmg, how)`: damage the player; `how` picks the death sound.
    pub fn p_ouch(&mut self, dmg: i16, how: i16) {
        let p = &self.objs[0];
        if self.invincible || p.kind == kinds::TINY || (p.kind == 0 && self.stinfo(p.state) & 2 != 0) {
            return;
        }
        let d = dmg - self.invcount(10);
        if d <= 0 {
            return;
        }
        self.statmodflg |= 0xc000;
        self.pl.health -= d;
        self.pl.pad[0] = 1;
        self.pl.pad[1] = 0;
        if self.pl.health < 1 {
            self.pl.health = 0;
            let p = &mut self.objs[0];
            p.kind = 0;
            p.xl = 0x10;
            p.yl = 0x20;
            p.state = 5;
            p.statecount = 0;
            p.substate = how;
            if how == 1 {
                p.y = ((p.y as u16).wrapping_sub(1) & 0xfff0) as i16;
            }
            p.yd = -0xc;
            let (x, y) = (p.x as i32, p.y as i32);
            self.snd_play(4, how + 0x27);
            self.explode1(x, y, 10);
        } else {
            self.snd_play(4, 0x13);
        }
    }

    /// `setorigin()`: centre the view on the player.
    pub fn setorigin(&mut self) {
        let p = &self.objs[0];
        let mut x = ((p.x as i32 + self.scrnxs as i32 * -8) & 0xfff8) as i16;
        if x < 0 {
            x = 0;
        } else if (0x80 - self.scrnxs) * 0x10 < x {
            x = (0x80 - self.scrnxs) * 0x10;
        }
        let mut y = (p.y as i32 + 0x10 + self.scrnys as i32 * -8) as i16;
        if y < 0 {
            y = 0;
        } else if (0x41 - self.scrnys) * 0x10 < y {
            y = (0x41 - self.scrnys) * 0x10;
        }
        self.vp.x0 = x;
        self.vp.y0 = y;
        self.oldscrollxd = 0;
        self.oldscrollyd = 0;
    }

    /// `touchbkgnd(n)`: `msg_block(touch)` for MSGTOUCH cells under `n`.
    pub fn touchbkgnd(&mut self, n: i16) {
        if self.stinfo(self.objs[n as usize].state) & 2 != 0 {
            return;
        }
        let o = &self.objs[n as usize];
        let (x, y, xl, yl) = (o.x as i32, o.y as i32, o.xl as i32, o.yl as i32);
        for cy in (y >> 4)..((y + yl + 15) >> 4) {
            for cx in (x >> 4)..((x + xl + 15) >> 4) {
                if self.cellflags(cx, cy) & F_MSGTOUCH != 0 {
                    self.msg_block(cx, cy, 1);
                }
            }
        }
    }

    // ---- main loop pieces ---------------------------------------------

    /// Dispatch `kindmsg[kind](n, msg, z)`.
    pub fn objmsg(&mut self, n: i16, msg: i16, z: i16) -> i16 {
        obj::dispatch(self, n, msg, z)
    }

    /// `updbkgnd()`: `msg_block(update)` for MSGUPDATE cells in view.
    pub fn updbkgnd(&mut self) {
        let x0 = (self.vp.x0 >> 4) as i32;
        let y0 = (self.vp.y0 >> 4) as i32;
        let x1 = (x0 + self.scrnxs as i32).min(0x7f);
        let y1 = (y0 + self.scrnys as i32).min(0x3f);
        for cx in x0..=x1 {
            for cy in y0..=y1 {
                if self.cellflags(cx, cy) & F_MSGUPDATE != 0 {
                    let v = self.bd(cx, cy);
                    let r = self.msg_block(cx, cy, 2);
                    // Ep1 1.2(d) writes back the value read before msg_block, undoing its animation step (water stays still);
                    // v1.0 (Ep2/Ep3) re-reads the cell, so water and lava animate. Ep1 follows v1.0 unless ep1_anim_fix is off.
                    let v = if self.episode == Episode::One && !self.ep1_anim_fix { v } else { self.bd(cx, cy) };
                    self.setboard(cx, cy, v | if r != 0 { 0xc000 } else { 0 });
                }
            }
        }
    }

    /// `updobjs(1)`: update objects near the view, then run touch tests.
    pub fn updobjs(&mut self) {
        self.updobjs_pass(true);
    }

    /// `drawboard()`'s game side: `updobjs(0)` runs the touch tests without updating (menu restore, new game, demo), then clears `statmodflg`.
    pub fn drawboard(&mut self) {
        self.updobjs_pass(false);
        self.statmodflg = 0;
    }

    /// `updobjs(upd)`: with `upd` each object gets msg 2 first; touch tests run either way.
    fn updobjs_pass(&mut self, upd: bool) {
        self.scrnobjs.clear();
        self.scrnobjs.push(0);
        self.scrnbuf[0] = 0;
        let v = self.vp;
        let mut i = 1;
        while i < self.numobjs && self.scrnobjs.len() < 0xc0 {
            let o = &mut self.objs[i as usize];
            if v.x0 as i32 - 0x60 <= o.x as i32 + o.xl as i32
                && o.x as i32 <= v.x0 as i32 + v.w as i32 + 0x60
                && v.y0 as i32 - 0x30 <= o.y as i32 + o.yl as i32
                && o.y as i32 <= v.y0 as i32 + v.h as i32 + 0x30
            {
                self.scrnbuf[self.scrnobjs.len()] = i;
                self.scrnobjs.push(i);
            }
            i += 1;
        }
        self.scrollxd = 0;
        self.scrollyd = 0;
        self.oldx0 = self.objs[0].x;
        self.oldy0 = self.objs[0].y;
        let mut k = 0;
        while k < self.scrnobjs.len() {
            let n = self.scrnobjs[k];
            if !upd {
                self.objs[n as usize].flags |= 0xc000;
            } else {
                if self.objs[n as usize].zaphold > 0 {
                    self.objs[n as usize].zaphold -= 1;
                }
                if self.objmsg(n, 2, 0) != 0 {
                    self.objs[n as usize].flags |= 0xc000;
                }
            }
            if self.kind(n).flags & 8 != 0 {
                // DOS loops `<= numscrnobjs`: the extra slot is stale from an earlier, longer list.
                let mut j = 0;
                while j <= self.scrnobjs.len() {
                    let m = self.scrnbuf[j];
                    let (a, b) = (&self.objs[n as usize], &self.objs[m as usize]);
                    if m != n && b.x < a.x + a.xl && a.x < b.x + b.xl && b.y < a.y + a.yl && a.y < b.y + b.yl {
                        self.objmsg(n, 1, m);
                        self.objs[n as usize].flags |= 0xc000;
                        self.objmsg(m, 1, n);
                        self.objs[m as usize].flags |= 0xc000;
                    }
                    j += 1;
                }
            }
            k += 1;
        }
    }

    /// `updbotmsg()`.
    pub fn updbotmsg(&mut self) {
        if !self.botmsg.is_empty() {
            let t = self.bottime;
            self.bottime -= 1;
            if t < 1 {
                self.botmsg.clear();
                self.statmodflg |= 0xc000;
            }
        }
    }

    /// `refresh(1)`: scroll the view and build the full draw list (cells,
    /// then objects from the last to the player).
    pub fn refresh(&mut self) {
        if self.scrollxd + self.oldscrollxd != 0 || self.scrollyd + self.oldscrollyd != 0 {
            self.vp.x0 = self.vp.x0.wrapping_add(self.scrollxd);
            self.vp.y0 = self.vp.y0.wrapping_add(self.scrollyd);
        }
        self.oldscrollxd = self.scrollxd;
        self.oldscrollyd = self.scrollyd;
        self.draws.clear();
        let x0 = (self.vp.x0 >> 4) as i32;
        let y0 = (self.vp.y0 >> 4) as i32;
        let x1 = (x0 + self.scrnxs as i32).min(0x7f);
        let y1 = (y0 + self.scrnys as i32).min(0x3f);
        for cx in x0..=x1 {
            for cy in y0..=y1 {
                self.drawcell(cx, cy);
            }
        }
        for n in (0..self.numobjs).rev() {
            if self.objs[n as usize].kind != kinds::KILLME && self.near_view(n) {
                self.objmsg(n, 0, 0);
            }
        }
        if self.pl.pad[0] != 0 || self.pl.pad[1] != 0 {
            self.pl.pad[0] = 0;
            self.pl.pad[1] = 0;
            self.statmodflg |= 0xc000;
        }
    }

    /// Presentation only (call on a copy): the draws for any view rectangle, each tagged with its object (-1 = board cell).
    pub fn compose_view(&mut self, x0: i32, y0: i32, w: i32, h: i32) -> Vec<(i16, Draw)> {
        self.vp = View { w: w as i16, h: h as i16, x0: x0 as i16, y0: y0 as i16 };
        self.draws.clear();
        for cx in (x0 >> 4)..=((x0 + w) >> 4) {
            for cy in (y0 >> 4)..=((y0 + h) >> 4) {
                self.drawcell(cx, cy);
            }
        }
        let mut owner = vec![-1; self.draws.len()];
        for n in (0..self.numobjs).rev() {
            if self.objs[n as usize].kind != kinds::KILLME && self.near_view(n) {
                self.objmsg(n, 0, 0);
                owner.resize(self.draws.len(), n);
            }
        }
        owner.into_iter().zip(std::mem::take(&mut self.draws)).collect()
    }

    /// True when object `n` overlaps the view (draw culling only).
    fn near_view(&self, n: i16) -> bool {
        let o = &self.objs[n as usize];
        let v = self.vp;
        o.x as i32 + o.xl as i32 + 64 >= v.x0 as i32
            && o.x as i32 <= v.x0 as i32 + v.w as i32 + 64
            && o.y as i32 + o.yl as i32 + 64 >= v.y0 as i32
            && o.y as i32 <= v.y0 as i32 + v.h as i32 + 64
    }

    /// `drawcell(x, y)`.
    pub fn drawcell(&mut self, x: i32, y: i32) {
        if !((0..128).contains(&x) && (0..64).contains(&y)) {
            return;
        }
        let code = self.bd(x, y);
        if self.info_of(code).flags & F_MSGDRAW == 0 {
            let sh = self.info_of(code).sh;
            self.drawshape(i32::from(sh), x << 4, y << 4);
        } else {
            self.msg_block(x, y, 0);
        }
    }

    /// `purgeobjs()`: compact out KILLME objects.
    pub fn purgeobjs(&mut self) {
        self.purged.clear();
        let mut j = 0usize;
        for i in 0..self.numobjs as usize {
            if i != j {
                self.objs[j] = self.objs[i].clone();
            }
            if self.objs[i].kind != kinds::KILLME {
                j += 1;
            } else {
                self.purged.push(i);
            }
        }
        self.numobjs = j as i16;
    }

    /// One game tick (the body of DOS `play()` after level changes).
    pub fn tick(&mut self, inp: Input) {
        self.tick_inner(inp, false);
    }

    /// [`Game::tick`]; macro input bypasses the fire latch as `getmac` does.
    pub fn tick_inner(&mut self, inp: Input, from_mac: bool) {
        self.gamecount = self.gamecount.wrapping_add(1);
        if from_mac {
            self.inp = inp;
        } else {
            self.checkctrl(inp);
        }
        if self.demo && self.countobj(kinds::MAPDEMO) == 0 {
            let (x, y) = (self.objs[0].x, self.objs[0].y);
            self.addobj(kinds::MAPDEMO, x.into(), y.into());
        }
        self.updbkgnd();
        self.updobjs();
        self.updbotmsg();
        self.refresh();
        self.purgeobjs();
    }

    /// `checkctrl(1)`: latch input; a held button that was consumed
    /// (`fire1off`) reads as released until it is let go.
    pub fn checkctrl(&mut self, inp: Input) {
        self.inp = inp;
        if !inp.fire1 {
            self.fire1off = false;
        } else if self.fire1off {
            self.inp.fire1 = false;
        }
        if !inp.fire2 {
            self.fire2off = false;
        } else if self.fire2off {
            self.inp.fire2 = false;
        }
    }
}

/// DOS `mirrortab` (same bytes in all three EXEs): empty VCL slots that borrow another slot's sound.
pub const MIRRORTAB: [u8; 50] = [
    0, 0, 0, 0, 0, 0, 0, 23, 0, 28, 0, 0, 0, 24, 28, 0, 0, 0, 0, 0, 48, 0, 0, 0, 0, 0, 5, 48, 0, 23, 24, 18, 16, 0, 3, 0, 12, 0,
    8, 0, 41, 0, 32, 8, 24, 10, 0, 35, 0, 48,
];

/// The VCL slot DOS plays for sound `num` (after `mirrortab`).
pub fn voc_num(num: i16) -> usize {
    match MIRRORTAB.get(num as usize) {
        Some(&m) if m != 0 => m.into(),
        _ => num as usize,
    }
}

#[cfg(test)]
mod tests {
    /// Port 75% zoom: an object outside the DOS view but inside `view_extra` counts as on screen; without it, DOS rules.
    #[test]
    fn zoom_view_extends_onscreen() {
        let mut g = super::Game::new(super::Episode::Two, crate::jn::load_info(&[]));
        g.vp = super::View { w: 232, h: 160, x0: 400, y0: 300 };
        (g.objs[1].x, g.objs[1].y, g.objs[1].xl, g.objs[1].yl) = (400 + 232 + 20, 300, 16, 16);
        assert!(!g.onscreen(1));
        g.view_extra = Some((361, 274, 309, 213));
        assert!(g.onscreen(1));
        g.objs[1].x = 361 + 309 + 1;
        assert!(!g.onscreen(1));
    }

    /// One column past either map edge reads the DS words DOSBox showed beside `bd` (Ep3 1.JN3 / 7.JN3 dumps).
    #[test]
    fn cells_past_the_map_edge_read_the_words_beside_bd() {
        let mut g = super::Game::new(super::Episode::Three, crate::jn::load_info(&[]));
        let mut vcl = vec![0u8; 640];
        for k in 0..40 {
            vcl[400 + 4 * k..404 + 4 * k].copy_from_slice(&(0x1_2708u32 + k as u32).to_le_bytes());
        }
        g.set_textposn(&vcl);
        (g.pl.level, g.pl.health, g.lastwater, g.oldx0, g.oldy0) = (7, 6, 5, 48, 672);
        // Left: textposn[12..40] as words, then xtickrate, xclockval, xclockrate, textmsglen, lastwater, fidgetnum, oldx0, oldy0.
        assert_eq!((g.bd(-1, 0), g.bd(-1, 1), g.bd(-1, 42)), (0x2708 + 12, 1, 0x2708 + 33));
        assert_eq!((56..64).map(|y| g.bd(-1, y)).collect::<Vec<_>>(), [3136, 196, 333, 100, 5, 0, 48, 672]);
        // Right: pl, then info[0..] (sh, flags, name pointer).
        assert_eq!((g.bd(128, 0), g.bd(128, 1), g.bd(128, 35), g.bd(128, 36)), (7, 6, g.info[0].sh, g.info[0].flags));
        assert_eq!((g.bd(128, 37), g.bd(128, 38), g.bd(128, 39)), (8, 12685, g.info[1].sh));
        // Inside the map nothing changes; further out keeps the old wrap.
        (g.bd[5], g.bd[0x1fbf]) = (0x123, 0x456);
        assert_eq!((g.bd(0, 5), g.bd(-2, 63)), (0x123, 0x456));
    }

    /// Water (0x190..0x193) steps on odd ticks; Ep1 1.2(d)'s `updbkgnd` writes the old code back (stays still) only with the fix off.
    #[test]
    fn water_animates_unless_the_ep1_bug_is_kept() {
        for (ep, fix, want) in [(super::Episode::One, false, 0x190), (super::Episode::One, true, 0x191), (super::Episode::Two, true, 0x191), (super::Episode::Three, true, 0x191)] {
            let mut g = super::Game::new(ep, crate::jn::load_info(&[]));
            g.ep1_anim_fix = fix;
            g.info[0x190].flags |= super::F_MSGUPDATE;
            (g.scrnxs, g.scrnys, g.gamecount) = (14, 10, 1);
            g.bd[2 * 64 + 3] = 0x190;
            g.updbkgnd();
            assert_eq!(g.bd(2, 3) & 0x3fff, want, "{ep:?}");
        }
    }

    /// A drowning death at the map's bottom edge (Ep3 level 12 save): DOS never lands it; with `sink_fix` it lands and counts on.
    #[test]
    fn drowning_at_the_map_bottom_lands_only_with_the_fix() {
        for (fix, want) in [(false, 0), (true, 2)] {
            let mut g = super::Game::new(super::Episode::Three, crate::jn::load_info(&[]));
            g.sink_fix = fix;
            for i in g.info.iter_mut() {
                i.flags |= super::F_PASS;
            }
            let p = &mut g.objs[0];
            (p.kind, p.x, p.y, p.xl, p.yl, p.state, p.substate, p.statecount, p.yd) = (0, 600, 976, 16, 32, 5, 2, 0, 16);
            g.numobjs = 1;
            for _ in 0..2 {
                crate::player::msg_player(&mut g, 0, 2, 0);
            }
            assert_eq!((g.objs[0].y, g.objs[0].statecount), (976, want), "fix {fix}");
        }
    }

    /// A zero-speed tick of a drowning fall (yd passing 0) still sinks on, fix or not, as in DOS.
    #[test]
    fn drowning_with_zero_speed_keeps_sinking() {
        let mut g = super::Game::new(super::Episode::Three, crate::jn::load_info(&[]));
        for i in g.info.iter_mut() {
            i.flags |= super::F_PASS;
        }
        let p = &mut g.objs[0];
        (p.kind, p.x, p.y, p.xl, p.yl, p.state, p.substate, p.statecount, p.yd) = (0, 600, 500, 16, 32, 5, 2, 0, -2);
        g.numobjs = 1;
        crate::player::msg_player(&mut g, 0, 2, 0);
        assert_eq!((g.objs[0].y, g.objs[0].statecount), (500, 0));
    }

    /// Empty slots borrow a sound (7 -> 23, 49 -> 48); others and out-of-table numbers stay.
    #[test]
    fn voc_num_follows_mirrortab() {
        assert_eq!((super::voc_num(7), super::voc_num(49), super::voc_num(2), super::voc_num(60)), (23, 48, 2, 60));
    }
}
