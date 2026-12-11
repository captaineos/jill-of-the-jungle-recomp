//! Object handlers ported from DOS (batch a).

use crate::{kinds, Episode, Game};

/// Index of `first_apple` in [`Game::first`] (DOS symbol order from `first_nokey`).
const FIRST_APPLE: usize = 2;
/// Index of `first_knife` in [`Game::first`].
const FIRST_KNIFE: usize = 3;

/// `msg_fly` stack table (DS:0df2): wing frame per `counter & 3`.
const FLY_FRAME: [i16; 4] = [0, 1, 2, 1];
/// `msg_fly` stack table (DS:0dfa): bob per `counter`.
const FLY_BOB: [i16; 8] = [1, 2, 1, 0, -1, -2, -1, 0];
/// `msg_phoenix` stack table (DS:0e0a): frame per `counter`.
const PHOENIX_FRAME: [i16; 8] = [0, 1, 2, 3, 2, 1, 9, 9];
/// `msg_phoenix` stack table (DS:0e1a): left-facing offset per `counter`.
const PHOENIX_LEFT: [i16; 8] = [4, 4, 4, 4, 4, 4, -1, -1];

/// Bridge tile when `xd == 0`, else the alternate tile.
const BRIDGE_TILE_V: u16 = 0x8c;
/// Bridge tile when `xd != 0`.
const BRIDGE_TILE_H: u16 = 0x1b0;

/// `vocflag`: digitized sound present.
fn vocflag(g: &Game) -> bool {
    g.vocflag
}

/// `dotextmsg(num)`: queue the modal VCL text window for the host.
fn dotextmsg(g: &mut Game, num: i16) {
    g.textmsg = Some(num);
}

/// `macrecend()`: stop macro recording; the port does not record.
fn macrecend(_g: &mut Game) {}

/// C string bytes of an `inside` text (up to the first NUL; NULL reads as empty).
fn cstr(t: &Option<Vec<u8>>) -> Vec<u8> {
    match t {
        Some(v) => v.iter().copied().take_while(|&b| b != 0).collect(),
        None => Vec::new(),
    }
}

/// Shape word `kindtable[kind] << 8` plus `off`.
fn ksh(g: &Game, kind: u8, off: i16) -> i32 {
    i32::from((g.kinds[kind as usize].table << 8).wrapping_add(off))
}

/// `msg_null`.
pub fn msg_null(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = (g, n, msg, z);
    0
}

/// `msg_apple`.
pub fn msg_apple(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let i = n as usize;
    match msg {
        0 => {
            let sh = ksh(g, kinds::APPLE, g.objs[i].counter / 2);
            g.drawshape(sh, g.objs[i].x.into(), g.objs[i].y.into());
            0
        }
        1 => {
            if g.objs[i].state < 1 {
                if z != 0 {
                    return 0;
                }
                if g.pl.health < 8 {
                    g.pl.health += 1;
                }
                let s = g.kinds[kinds::APPLE as usize].score;
                g.addscore(s, g.objs[i].x.into(), g.objs[i].y.into());
                g.statmodflg |= 0xc000;
                g.snd_play(2, 0xb);
                g.killobj(n);
                if !g.first[FIRST_APPLE] {
                    g.putbotmsg(b"APPLES GIVE YOU HEALTH", 2);
                    g.first[FIRST_APPLE] = true;
                }
            } else {
                if g.objs[i].zaphold == 0 {
                    g.snd_play(6, 0x19);
                    let st = g.objs[i].state;
                    dotextmsg(g, st);
                }
                g.objs[i].zaphold = 4;
                g.killobj(n);
            }
            1
        }
        2 => {
            let d = if g.objs[i].xd < 1 { -1 } else { 1 };
            let o = &mut g.objs[i];
            o.counter = o.counter.wrapping_add(d) & 7;
            (o.counter & 1 == 0) as i16
        }
        _ => msg,
    }
}

/// `msg_knife`.
pub fn msg_knife(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let i = n as usize;
    match msg {
        0 => {
            let sh = ksh(g, kinds::KNIFE, 0);
            g.drawshape(sh, g.objs[i].x.into(), g.objs[i].y.into());
            0
        }
        1 => {
            if z == 0 {
                let sc = g.objs[i].statecount;
                if (sc < 1 || 10 < sc) && g.invcount(2) < 3 {
                    g.addinv(2);
                    g.snd_play(2, 7);
                    g.killobj(n);
                    if !g.first[FIRST_KNIFE] {
                        g.putbotmsg(b"YOU FOUND A KNIFE!", 2);
                        g.first[FIRST_KNIFE] = true;
                    }
                }
            } else if g.kind(z).flags & 0x80 != 0 && 0 < g.objs[i].statecount {
                let o = &mut g.objs[i];
                o.xd = 0;
                o.yd = 0;
                o.statecount = 0xf;
                g.playerkill(z);
                g.snd_play(3, 10);
            }
            1
        }
        2 => {
            if g.objs[i].statecount < 1 {
                if g.objs[i].statecount != -1 {
                    return 0;
                }
                let (x, y) = (i32::from(g.objs[i].x), i32::from(g.objs[i].y));
                if g.trymove(n, x, y + 1) == 0 {
                    g.objs[i].statecount = 0;
                }
            } else {
                g.objs[i].statecount += 1;
                if 0xe < g.objs[i].statecount {
                    let (dx, dy) = g.seekplayer(n);
                    let o = &mut g.objs[i];
                    o.xd = o.xd.wrapping_add(dx);
                    if o.xd >= 9 {
                        o.xd = 8;
                    } else if o.xd < -7 {
                        o.xd = -8;
                    }
                    o.yd = o.yd.wrapping_add(dy);
                    if o.yd >= 5 {
                        o.yd = 4;
                    } else if o.yd < -3 {
                        o.yd = -4;
                    }
                }
                let o = &g.objs[i];
                let (x, y) = (i32::from(o.x.wrapping_add(o.xd)), i32::from(o.y.wrapping_add(o.yd)));
                if g.trymove(n, x, y) == 0 || 0x40 < g.objs[i].statecount {
                    g.objs[i].statecount = -1;
                }
            }
            1
        }
        _ => msg,
    }
}

/// `msg_nullkind`: returns whatever AX held on entry; 0 here.
pub fn msg_nullkind(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = (g, n, msg, z);
    0
}

/// `msg_bigant`.
pub fn msg_bigant(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let i = n as usize;
    match msg {
        0 => {
            let o = &g.objs[i];
            let off = if o.state == 0 {
                ((0 < o.xd) as i16) * 10 + o.counter
            } else if o.xd < 0 {
                o.state + 4
            } else {
                10 - o.state
            };
            let sh = ksh(g, kinds::BIGANT, off);
            g.drawshape(sh, g.objs[i].x.into(), g.objs[i].y.into());
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
            }
            msg
        }
        2 => {
            if g.objs[i].state == 0 {
                g.objs[i].counter += 1;
                if 4 < g.objs[i].counter {
                    g.objs[i].counter = 0;
                }
                let xd = i32::from(g.objs[i].xd);
                if !g.crawl(n, xd, 0) {
                    g.objs[i].state = 5;
                    g.objs[i].xd = g.objs[i].xd.wrapping_neg();
                }
            } else {
                g.objs[i].state -= 1;
            }
            1
        }
        _ => msg,
    }
}

/// `msg_ant`.
pub fn msg_ant(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let i = n as usize;
    match msg {
        0 => {
            let o = &g.objs[i];
            let off = if o.state == 0 {
                ((o.xd < 0) as i16) * 5 + o.counter
            } else if o.xd < 0 {
                o.state.wrapping_mul(-5) + 0xe
            } else {
                o.state.wrapping_mul(5) - 1
            };
            let sh = ksh(g, kinds::ANT, off);
            g.drawshape(sh, g.objs[i].x.into(), g.objs[i].y.into());
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
            }
            msg
        }
        2 => {
            if g.objs[i].state == 0 {
                g.objs[i].counter += 1;
                if 3 < g.objs[i].counter {
                    g.objs[i].counter = 0;
                }
                let xd = i32::from(g.objs[i].xd);
                if !g.crawl(n, xd, 0) {
                    g.objs[i].state = 2;
                    g.objs[i].xd = g.objs[i].xd.wrapping_neg();
                }
            } else {
                g.objs[i].state -= 1;
            }
            1
        }
        _ => msg,
    }
}

/// `msg_fly`.
pub fn msg_fly(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let i = n as usize;
    match msg {
        0 => {
            let o = &g.objs[i];
            let face = if o.xd < 1 { 0 } else { 4 };
            let off = FLY_FRAME[(o.counter & 3) as usize] + face;
            let sh = ksh(g, kinds::FLY, off);
            g.drawshape(sh, g.objs[i].x.into(), g.objs[i].y.into());
            0
        }
        1 => {
            if z == 0 {
                g.explode1(g.objs[i].x.into(), g.objs[i].y.into(), 4);
                g.p_ouch(1, 0);
                g.killobj(n);
            }
            msg
        }
        2 => {
            let o = &g.objs[i];
            // DOS indexes the 8-entry stack table unmasked; counter stays 0..7 after the first tick.
            let bob = FLY_BOB[(o.counter & 7) as usize];
            let (x, y) = (i32::from(o.x.wrapping_add(o.xd)), i32::from(bob.wrapping_add(o.y)));
            if !g.justmove(n, x, y) {
                g.objs[i].xd = g.objs[i].xd.wrapping_neg();
                g.snd_play(1, 0xf);
            }
            g.objs[i].counter = g.objs[i].counter.wrapping_add(1) & 7;
            1
        }
        _ => msg,
    }
}

/// `msg_phoenix`.
pub fn msg_phoenix(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let i = n as usize;
    match msg {
        0 => {
            let o = &g.objs[i];
            let c = (o.counter & 7) as usize;
            let left = if o.xd < 0 { PHOENIX_LEFT[c] } else { 0 };
            let sh = ksh(g, kinds::PHOENIX, PHOENIX_FRAME[c] + left);
            g.drawshape(sh, g.objs[i].x.into(), g.objs[i].y.into());
            0
        }
        1 => {
            if z == 0 {
                g.explode1(g.objs[i].x.into(), g.objs[i].y.into(), 4);
                g.p_ouch(1, 0);
                g.explode2(0);
                g.killobj(n);
            }
            msg
        }
        2 => {
            let (x, y, xd) = (g.objs[i].x, g.objs[i].y, g.objs[i].xd);
            if g.cando(n, x.into(), y.into(), 1) == 0 {
                return 0;
            }
            g.objs[i].counter += 1;
            if g.objs[i].counter == 6 || 7 < g.objs[i].counter {
                g.objs[i].counter = 0;
            }
            if !g.justmove(n, i32::from(x.wrapping_add(xd)), y.into()) {
                g.objs[i].xd = g.objs[i].xd.wrapping_neg();
                g.snd_play(1, 0xf);
            } else {
                let ax = i32::from(g.objs[i].x.wrapping_add(g.objs[i].xd));
                if g.cando(n, ax, y.into(), 1) == 0 {
                    g.objs[i].counter = 6;
                }
            }
            1
        }
        _ => msg,
    }
}

/// `msg_inchworm`.
pub fn msg_inchworm(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let i = n as usize;
    match msg {
        0 => {
            let o = &g.objs[i];
            let off = ((o.xd < 0) as i16) * 3 + o.statecount;
            let sh = ksh(g, kinds::INCHWORM, off);
            g.drawshape(sh, g.objs[i].x.into(), g.objs[i].y.into());
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
            }
            msg
        }
        2 => {
            g.objs[i].counter = g.objs[i].counter.wrapping_add(1) & 3;
            if g.objs[i].counter != 0 {
                return 0;
            }
            g.objs[i].statecount ^= 1;
            let xd = i32::from(g.objs[i].xd);
            if !g.crawl(n, xd, 0) {
                g.objs[i].xd = g.objs[i].xd.wrapping_neg();
            }
            1
        }
        _ => msg,
    }
}

/// `msg_zapper`.
pub fn msg_zapper(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = z;
    let i = n as usize;
    match msg {
        0 => {
            let sh = ksh(g, kinds::ZAPPER, g.objs[i].counter) + 0x4000;
            g.drawshape(sh, g.objs[i].x.into(), g.objs[i].y.into());
            0
        }
        1 => {
            // Any touching object (not only the player) triggers the hurt.
            g.p_ouch(0x10, 2);
            msg
        }
        2 => {
            g.objs[i].counter += 1;
            if 4 < g.objs[i].counter {
                g.objs[i].counter = 0;
            }
            1
        }
        _ => msg,
    }
}

/// `msg_bobslug`.
pub fn msg_bobslug(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let i = n as usize;
    match msg {
        0 => {
            let o = &g.objs[i];
            let off = if o.xd < 1 { 6 - o.state } else { o.state };
            let sh = ksh(g, kinds::BOBSLUG, off);
            g.drawshape(sh, g.objs[i].x.into(), g.objs[i].y.into());
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
            }
            msg
        }
        2 => {
            if g.objs[i].state == 0 {
                let xd = i32::from(g.objs[i].xd);
                if !g.crawl(n, xd, 0) {
                    g.objs[i].state = 1;
                }
            } else {
                g.objs[i].statecount ^= 1;
                if g.objs[i].statecount & 1 != 0 {
                    return 0;
                }
                g.objs[i].state += 1;
                if 5 < g.objs[i].state {
                    g.objs[i].state = 0;
                    g.objs[i].xd = g.objs[i].xd.wrapping_neg();
                }
            }
            1
        }
        _ => msg,
    }
}

/// `msg_checkpt`: level entry/exit point; copies `inside` to `newlevel` verbatim
/// (the `*`, `#`, `&`, `!` prefixes are decoded later by `play()`).
pub fn msg_checkpt(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let i = n as usize;
    match msg {
        // Only draws its number when `designflag` is set; it never is.
        0 => 0,
        1 => {
            if z != 0 {
                return 1;
            }
            if g.objs[i].state == 3 {
                macrecend(g);
                g.gameover = 2;
                return 0;
            }
            let c = g.objs[i].counter;
            if c == g.pl.level {
                return c;
            }
            let num = if vocflag(g) { 5 } else { c.wrapping_add(0x32) };
            g.snd_play(4, num);
            if c != 0 {
                g.pl.level = c;
            }
            if g.objs[0].kind == kinds::TINY {
                let (xd, yd) = (g.objs[i].xd, g.objs[i].yd);
                g.moveobj(0, xd.into(), yd.into());
            } else {
                let (x, y) = (g.objs[i].x, g.objs[i].y);
                let p = &mut g.objs[0];
                p.x = x;
                p.y = y.wrapping_sub(0x10);
                p.state = 4;
                p.statecount = 0;
            }
            if g.objs[i].text.is_some() {
                g.newlevel = cstr(&g.objs[i].text);
            }
            1
        }
        2 => {
            let (o, p) = (&g.objs[i], &g.objs[0]);
            if p.x < o.x.wrapping_add(o.xl)
                && o.x < p.x.wrapping_add(p.xl)
                && p.y < o.y.wrapping_add(o.yl)
                && o.y < p.y.wrapping_add(p.yl)
            {
                // Remember where the player stood (used to place TINY on return).
                let (px, py) = (p.x, p.y);
                g.objs[i].xd = px;
                g.objs[i].yd = py;
            }
            0
        }
        _ => msg,
    }
}

/// `msg_paul`.
pub fn msg_paul(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = z;
    let i = n as usize;
    match msg {
        0 => {
            let sh = ksh(g, kinds::PAUL, g.objs[i].state);
            g.drawshape(sh, g.objs[i].x.into(), g.objs[i].y.into());
            0
        }
        1 | 2 => 0,
        _ => msg,
    }
}

/// `msg_wiseman`.
pub fn msg_wiseman(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let i = n as usize;
    let mut r: i16 = 1;
    match msg {
        0 => {
            let o = &g.objs[i];
            let off = ((0 < o.xd) as i16) * 5 + o.state;
            let sh = ksh(g, kinds::WISEMAN, off);
            g.drawshape(sh, g.objs[i].x.into(), g.objs[i].y.into());
            return 0;
        }
        1 => {}
        2 => {
            if g.objs[i].counter == 0 {
                g.objs[i].state = g.objs[i].state.wrapping_add(1) & 3;
                g.objs[i].counter = 1;
                let xd = i32::from(g.objs[i].xd);
                if !g.crawl(n, xd, 0) {
                    g.objs[i].xd = g.objs[i].xd.wrapping_neg();
                }
                return 1;
            }
            // AX is left holding n * 31 from the address calculation.
            r = n.wrapping_mul(0x1f);
            g.objs[i].counter -= 1;
        }
        _ => return msg,
    }
    // Falls through from msg 2 too (z is 0 there): shows objs[z]'s text.
    if z == 0 {
        if g.objs[i].zaphold == 0 {
            let t = cstr(&g.objs[0].text);
            g.putbotmsg(&t, 7);
        }
        r = 0;
        g.objs[0].zaphold = 3;
    }
    r
}

/// `msg_bridger`: msg 3 toggles (and eats a PAD), 4 removes, 5 builds the bridge.
pub fn msg_bridger(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let i = n as usize;
    let mut x = i32::from(g.objs[i].x / 0x10);
    let mut y = i32::from(g.objs[i].y / 0x10);
    let tile = if g.objs[i].xd == 0 { BRIDGE_TILE_V } else { BRIDGE_TILE_H };
    let (from, mut to);
    match msg {
        // msg 0 draws a marker only when `designflag` is set; 1 and 2 do nothing.
        3 => {
            let cur = g.bd(x, y) & 0x3fff;
            if cur == tile {
                to = 0;
                from = tile;
            } else {
                from = cur;
                to = tile;
            }
            if g.objs[z as usize].kind == kinds::PAD {
                g.killobj(z);
            }
        }
        4 => {
            to = 0;
            from = tile;
        }
        5 => {
            from = g.bd(x, y) & 0x3fff;
            to = tile;
        }
        _ => return 0,
    }
    let (xd, yd) = (i32::from(g.objs[i].xd), i32::from(g.objs[i].yd));
    if to == 0 {
        // Removing: refill with a passable, non-stair neighbour across the run (last one wins).
        let mut s = -1;
        while s < 2 {
            let (cx, cy) = (yd * s + x, xd * s + y);
            if g.cellflags(cx, cy) & 3 == 3 {
                to = g.bd(cx, cy) & 0x3fff;
            }
            s += 2;
        }
    }
    while g.bd(x, y) & 0x3fff == from {
        if g.episode == Episode::One {
            g.setboard(x, y, to);
        } else {
            // Ep2/Ep3 write bd directly (no bounds check) and mark the cell for redraw.
            g.bd[(x * 64 + y) as usize & 0x1fff] = to | 0xc000;
        }
        x += xd;
        y += yd;
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Info;

    fn game(ep: Episode) -> Game {
        let info = (0..0x200u16)
            .map(|c| Info {
                sh: c,
                flags: if c == BRIDGE_TILE_V || c == BRIDGE_TILE_H { 0 } else { 3 },
                name: String::new(),
            })
            .collect();
        let mut g = Game::new(ep, info);
        g.numobjs = 1;
        g.objs[0].xl = 16;
        g.objs[0].yl = 32;
        g
    }

    #[test]
    fn checkpt_sets_level_newlevel_and_player() {
        let mut g = game(Episode::One);
        let n = g.addobj(kinds::CHECKPT, 0x100, 0x80);
        g.objs[n as usize].counter = 5;
        g.objs[n as usize].text = Some(b"#SONG\0junk".to_vec());
        assert_eq!(msg_checkpt(&mut g, n, 1, 0), 1);
        assert_eq!(g.pl.level, 5);
        assert_eq!(g.newlevel, b"#SONG");
        assert_eq!((g.objs[0].x, g.objs[0].y, g.objs[0].state), (0x100, 0x70, 4));
        assert_eq!(g.sounds, vec![(4, 5)], "Sound Blaster: VCL 5");
        g.vocflag = false;
        g.sounds.clear();
        g.objs[n as usize].counter = 6;
        msg_checkpt(&mut g, n, 1, 0);
        assert_eq!(g.sounds, vec![(4, 6 + 0x32)], "PC speaker: tune counter + 0x32");
    }

    #[test]
    fn checkpt_same_level_returns_counter_and_keeps_newlevel() {
        let mut g = game(Episode::One);
        let n = g.addobj(kinds::CHECKPT, 0x100, 0x80);
        g.objs[n as usize].counter = 3;
        g.objs[n as usize].text = Some(b"!".to_vec());
        g.pl.level = 3;
        assert_eq!(msg_checkpt(&mut g, n, 1, 0), 3);
        assert!(g.newlevel.is_empty());
        assert!(g.sounds.is_empty());
    }

    #[test]
    fn checkpt_state3_wins_game() {
        let mut g = game(Episode::Three);
        let n = g.addobj(kinds::CHECKPT, 0, 0);
        g.objs[n as usize].state = 3;
        assert_eq!(msg_checkpt(&mut g, n, 1, 0), 0);
        assert_eq!(g.gameover, 2);
    }

    #[test]
    fn checkpt_without_text_leaves_newlevel() {
        let mut g = game(Episode::One);
        let n = g.addobj(kinds::CHECKPT, 0, 0);
        g.objs[n as usize].counter = 0;
        g.pl.level = 2;
        assert_eq!(msg_checkpt(&mut g, n, 1, 0), 1);
        assert_eq!(g.pl.level, 2);
        assert!(g.newlevel.is_empty());
    }

    #[test]
    fn knife_homing_speed_caps_at_8() {
        let mut g = game(Episode::One);
        g.objs[0].x = 0x400;
        let n = g.addobj(kinds::KNIFE, 0x100, 0x100);
        g.objs[0].y = 0x100;
        let o = &mut g.objs[n as usize];
        o.statecount = 0xe;
        o.xd = 8;
        msg_knife(&mut g, n, 2, 0);
        assert_eq!(g.objs[n as usize].xd, 8);
        assert_eq!(g.objs[n as usize].x, 0x108);
    }

    #[test]
    fn apple_health_caps_at_8() {
        let mut g = game(Episode::One);
        g.pl.health = 8;
        let n = g.addobj(kinds::APPLE, 0x40, 0x40);
        assert_eq!(msg_apple(&mut g, n, 1, 0), 1);
        assert_eq!(g.pl.health, 8);
        assert_eq!(g.objs[n as usize].kind, kinds::KILLME);
        assert_eq!(g.botmsg, b"APPLES GIVE YOU HEALTH");
        assert!(g.first[FIRST_APPLE]);
    }

    #[test]
    fn phoenix_counter_skips_6_and_7() {
        let mut g = game(Episode::One);
        let n = g.addobj(kinds::PHOENIX, 0x100, 0x100);
        g.objs[n as usize].xd = 2;
        g.objs[n as usize].counter = 5;
        assert_eq!(msg_phoenix(&mut g, n, 2, 0), 1);
        assert_eq!(g.objs[n as usize].counter, 0);
    }

    fn bridge(ep: Episode) -> Game {
        let mut g = game(ep);
        let n = g.addobj(kinds::BRIDGER, 10 * 16, 10 * 16);
        g.objs[n as usize].xd = 0;
        g.objs[n as usize].yd = 1;
        for y in 10..13 {
            g.setboard(10, y, BRIDGE_TILE_V);
        }
        g.setboard(10, 13, 0x7);
        g.setboard(9, 10, 0x4);
        g.setboard(11, 10, 0x5);
        let pad = g.addobj(kinds::PAD, 0, 0);
        assert_eq!(msg_bridger(&mut g, n, 3, pad), 1);
        assert_eq!(g.objs[pad as usize].kind, kinds::KILLME);
        g
    }

    #[test]
    fn bridger_toggle_off_refills_from_last_neighbour_ep1() {
        let g = bridge(Episode::One);
        for y in 10..13 {
            assert_eq!(g.bd(10, y), 0x5);
        }
        assert_eq!(g.bd(10, 13), 0x7);
    }

    #[test]
    fn bridger_toggle_off_marks_redraw_ep3() {
        let g = bridge(Episode::Three);
        for y in 10..13 {
            assert_eq!(g.bd(10, y), 0x5 | 0xc000);
        }
    }

    #[test]
    fn wiseman_update_shows_player_text_every_other_tick() {
        let mut g = game(Episode::One);
        g.objs[0].text = Some(b"HELLO".to_vec());
        let n = g.addobj(kinds::WISEMAN, 0x100, 0x100);
        g.objs[n as usize].counter = 1;
        assert_eq!(msg_wiseman(&mut g, n, 2, 0), 0);
        assert_eq!(g.objs[n as usize].counter, 0);
        assert_eq!(g.botmsg, b"HELLO");
        assert_eq!(g.objs[0].zaphold, 3);
    }
}
