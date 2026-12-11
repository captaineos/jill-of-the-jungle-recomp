//! Object handlers ported from DOS (batch c).

use crate::{kinds, Episode, Game};

/// `first_elev` slot in `Game::first` (set = hint already shown; DOS flag is 0).
const FIRST_ELEV: usize = 8;
/// `first_hitknight` slot in `Game::first` (set = hint already shown).
const FIRST_HITKNIGHT: usize = 9;

/// `xknightmsg`.
const XKNIGHTMSG: &[u8] = b"The knight slices Jill in half";
/// `s_YOUR_FEEBLE_ATTEMPT_FAILS_`.
const FEEBLE: &[u8] = b"YOUR FEEBLE ATTEMPT FAILS.";
/// `s_Press_UP_DOWN_to_use_elevator`.
const ELEVMSG: &[u8] = b"Press UP/DOWN to use elevator";

/// msg_snake head, body and tail frame tables.
const SNAKE_HEAD: [i16; 4] = [0, 1, 0, 2];
const SNAKE_BODY: [i16; 4] = [3, 5, 4, 6];
const SNAKE_TAIL: [i16; 4] = [7, 7, 8, 8];
/// msg_boll size per `counter`.
const BOLL_SIZE: [i16; 6] = [4, 6, 8, 10, 12, 14];
/// msg_bat y offset and frame per `counter / 2`.
const BAT_DY: [i16; 4] = [0, 8, 0, 8];
const BAT_SH: [i16; 4] = [1, 2, 3, 2];
/// msg_knight x offset and frame per `statecount`.
const KNIGHT_DX: [i16; 11] = [8, 8, 0, 0, 0, 0, 0, 0, 0, 0, 8];
const KNIGHT_SH: [i16; 11] = [0, 0, 1, 2, 3, 4, 4, 3, 2, 1, 0];
/// msg_beeswarm speed envelope.
const SWARM_MUL: [i16; 32] = [
    0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3, 3, 2, 2, 2, 2, 1, 1, 1, 1, 0, 0, 0,
];
/// msg_croc front and back frame tables.
const CROC_A: [i16; 4] = [4, 5, 6, 7];
const CROC_B: [i16; 4] = [0, 1, 2, 3];
/// msg_skull flame and body frames.
const SKULL_FLAME: [i16; 8] = [3, 4, 5, 6, 7, 6, 5, 4];
const SKULL_BODY: [i16; 4] = [0, 1, 2, 1];
/// msg_jellyfish frames.
const JELLY_SH: [i16; 10] = [9, 10, 11, 12, 13, 14, 13, 12, 11, 10];
/// msg_badfish frames.
const BADFISH_SH: [i16; 4] = [0, 1, 2, 1];
/// msg_firebullet vertical wobble.
const FIREBULLET_DY: [i16; 20] = [3, 2, 1, 1, 0, -1, -1, -2, -2, -3, -3, -2, -2, -1, -1, 0, 1, 1, 2, 3];
/// msg_mapdemo: two first-shape words then two shape counts (one stack block in DOS).
const MAPDEMO_TAB: [i16; 4] = [16, 20, 4, 3];

/// Local table read; out-of-range indices read 0.
fn tab(t: &[i16], i: i16) -> i32 {
    t.get(i as usize).map_or(0, |&v| i32::from(v))
}

/// `kindtable[kind] * 0x100`.
fn base(g: &Game, kind: u8) -> i32 {
    i32::from(g.kinds[kind as usize].table) * 0x100
}

/// `kindflags[objs[z].kind]`.
fn kflags(g: &Game, z: i16) -> u16 {
    g.kind(z).flags
}

/// `(0 < v) - (v < 0)`.
fn sgn(v: i16) -> i16 {
    (v > 0) as i16 - (v < 0) as i16
}

/// Ep2/Ep3 direct `bd[x][y] = v` (no bounds check, same index wrap as `Game::bd`).
fn bd_poke(g: &mut Game, x: i32, y: i32, v: u16) {
    let i = (x * 64 + y) as usize & 0x1fff;
    g.bd[i] = v;
}

/// `msg_stalag`: falling stalactite, dropped by trigger msg 3 or 5.
pub fn msg_stalag(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let (x, y) = (i32::from(g.objs[n as usize].x), i32::from(g.objs[n as usize].y));
    match msg {
        0 => {
            g.drawshape(0xe21, x, y);
            0
        }
        1 => {
            if z == 0 {
                g.p_ouch(2, 2);
            }
            msg
        }
        2 => {
            let yd = g.objs[n as usize].yd;
            if yd == 0 {
                return 0;
            }
            if !g.trymovey(n, x, y + i32::from(yd)) {
                g.snd_play(2, 0x1b);
                g.killobj(n);
            }
            let o = g.o(n);
            o.yd = o.yd.wrapping_add(2);
            if o.yd > 0x10 {
                o.yd = 0x10;
            }
            1
        }
        // Jump table: entries 3 and 5 share this case; 4 returns.
        3 | 5 => {
            if g.objs[n as usize].yd == 0 {
                g.o(n).yd = 2;
                g.snd_play(3, 0x2f);
            }
            g.killobj(z);
            0
        }
        _ => msg,
    }
}

/// `msg_snake`.
pub fn msg_snake(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let b = base(g, kinds::SNAKE);
    match msg {
        0 => {
            let o = g.objs[n as usize].clone();
            let (x, y, xl, c) = (i32::from(o.x), i32::from(o.y), i32::from(o.xl), o.counter);
            if o.xd < 1 {
                g.drawshape(tab(&SNAKE_HEAD, c) + b + 9, x, y);
                for i in 1..=(xl - 0x18) / 8 {
                    g.drawshape(tab(&SNAKE_BODY, c) + b, x + (i + 1) * 8, y + 0xc);
                }
                g.drawshape(tab(&SNAKE_TAIL, c) + b + 5, x + xl - 8, y + 0xc);
            } else {
                g.drawshape(tab(&SNAKE_HEAD, c) + b, x + xl - 0x10, y);
                for i in 1..=(xl - 0x18) / 8 {
                    g.drawshape(tab(&SNAKE_BODY, c) + b, x + i * 8, y + 0xc);
                }
                g.drawshape(tab(&SNAKE_TAIL, c) + b, x, y + 0xc);
            }
            0
        }
        1 => {
            if z != 0 {
                if kflags(g, z) & 0x4000 == 0 || g.objs[n as usize].state != 0 {
                    return msg;
                }
                g.notemod(n);
                let o = g.o(n);
                o.state = 0x10;
                o.xl = o.xl.wrapping_sub(8);
                if o.xl < 0x18 {
                    g.playerkill(n);
                } else {
                    g.snd_play(3, 0x1f);
                }
                return 1;
            }
            g.hitplayer(n);
            1
        }
        2 => {
            let o = g.o(n);
            if o.state > 0 {
                o.state -= 1;
            }
            o.counter = o.counter.wrapping_add(1) & 3;
            let xd = i32::from(o.xd);
            if !g.crawl(n, xd, 0) {
                let o = g.o(n);
                o.xd = o.xd.wrapping_neg();
            }
            1
        }
        _ => msg,
    }
}

/// `msg_boll`: bouncing balls that home on larger balls.
pub fn msg_boll(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    // The steering vector starts as (xd, 1); pointvect overwrites both.
    let mut v = (g.objs[n as usize].xd, 1i16);
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = base(g, kinds::BOLL) + i32::from(o.counter);
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
            }
            msg
        }
        2 => {
            let c = g.objs[n as usize].counter;
            let s = tab(&BOLL_SIZE, c) as i16;
            g.o(n).xl = s;
            g.o(n).yl = s;
            let mut best = -1i16;
            let mut bestd = 0x60i16;
            for k in 0..g.scrnobjs.len() {
                let m = g.scrnobjs[k];
                if g.objs[m as usize].kind == kinds::BOLL && c < g.objs[m as usize].counter {
                    let d = g.vectdist(n, m);
                    if d < bestd {
                        best = m;
                        bestd = d;
                    }
                }
            }
            if best > -1 {
                v = g.pointvect(best, n, 4);
            }
            let o = g.o(n);
            o.xd = o.xd.wrapping_add(v.0).clamp(-0xc, 0xc);
            o.yd = o.yd.wrapping_add(v.1).clamp(-0xc, 0xc);
            let (x, y, xd, yd, yl) = (o.x, o.y, o.xd, o.yd, o.yl);
            if !g.justmove(n, i32::from(x.wrapping_add(xd)), i32::from(y)) {
                g.o(n).xd = xd.wrapping_neg();
            }
            let x = g.objs[n as usize].x;
            let floor = ((y.wrapping_add(yd) as u16 & 0xfff0).wrapping_add(0x10) as i16).wrapping_sub(yl);
            if !g.justmove(n, i32::from(x), i32::from(y.wrapping_add(yd))) && !g.justmove(n, i32::from(x), i32::from(floor)) {
                g.o(n).yd = yd.wrapping_neg();
                g.snd_play(1, 9);
            }
            1
        }
        _ => msg,
    }
}

/// `msg_mega`: falling block, released by trigger msg 3.
pub fn msg_mega(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = z;
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = base(g, kinds::MEGA) + i32::from(o.xd);
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        2 => {
            if g.objs[n as usize].state == 0 {
                return 0;
            }
            let o = g.o(n);
            o.yd = o.yd.wrapping_add(2);
            if o.yd > 0x10 {
                o.yd = 0x10;
            }
            let (x, y, yd) = (o.x, o.y, o.yd);
            if !g.justmove(n, i32::from(x), i32::from(y.wrapping_add(yd))) {
                let o = g.o(n);
                o.yd = 2i16.wrapping_sub(o.yd);
                if o.yd == 0 {
                    return 0;
                }
                g.snd_play(2, 0x1c);
            }
            1
        }
        3 => {
            g.o(n).state = 1;
            1
        }
        _ => msg,
    }
}

/// `msg_bat`.
pub fn msg_bat(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let mut sh = base(g, kinds::BAT);
            let (dx, dy);
            if o.state == 0 {
                dx = 6;
                dy = 2;
            } else {
                dx = 0;
                dy = tab(&BAT_DY, o.counter / 2);
                sh += tab(&BAT_SH, o.counter / 2) + i32::from(o.xd < 0) * 3;
            }
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x + dx, y + dy);
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
            }
            1
        }
        2 => {
            let o = g.o(n);
            o.counter = o.counter.wrapping_add(1) & 7;
            if o.state == 0 {
                if g.rand() % 0x28 == 0 {
                    g.o(n).state = 1;
                    let r = g.rand();
                    let o = g.o(n);
                    o.xd = (r % 2) * 8 - 4;
                    o.yd = 2;
                    return 1;
                }
                return 0;
            }
            let o = &g.objs[n as usize];
            let r = g.trymove(n, i32::from(o.x.wrapping_add(o.xd)), i32::from(o.y.wrapping_add(o.yd)));
            if r == 1 {
                if g.rand() % 0x23 == 0 {
                    let o = g.o(n);
                    o.xd = o.xd.wrapping_neg();
                }
                if g.rand() % 0x14 != 0 {
                    return 1;
                }
            } else {
                let o = g.o(n);
                o.xd = o.xd.wrapping_neg();
                if r == 2 {
                    return 1;
                }
                if g.rand() % 3 == 0 && g.objs[n as usize].yd < 0 {
                    g.o(n).state = 0;
                    let (x, y) = (g.objs[n as usize].x, g.objs[n as usize].y);
                    g.trymove(n, i32::from(x), i32::from((y as u16 & 0xfff0) as i16));
                    return 1;
                }
            }
            let o = g.o(n);
            o.yd = o.yd.wrapping_neg();
            1
        }
        _ => msg,
    }
}

/// `msg_knight`: swinging knight; trigger msgs 3/4/5 set the swing target.
pub fn msg_knight(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let b = base(g, kinds::KNIGHT);
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sc = o.statecount;
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(tab(&KNIGHT_SH, sc) + b, tab(&KNIGHT_DX, sc) + x, y);
            0
        }
        1 => {
            if z == 0 && g.objs[n as usize].state == 1 {
                g.putbotmsg(XKNIGHTMSG, 7);
                g.p_ouch(0x10, 2);
            } else if kflags(g, z) & 0x4000 != 0 && !g.first[FIRST_HITKNIGHT] {
                g.putbotmsg(FEEBLE, 2);
                g.first[FIRST_HITKNIGHT] = true;
            }
            msg
        }
        2 => {
            let gc = g.gamecount;
            let o = g.o(n);
            o.state = 0;
            if o.statecount == 6 {
                o.state = 1;
            }
            if gc & 1 == 0 || o.statecount == o.xd {
                return 0;
            }
            o.statecount = o.statecount.wrapping_add(1);
            if o.statecount > 9 {
                o.statecount = 0;
                o.xd = 0;
            }
            1
        }
        // Jump table order: 3 -> 10, 4 -> 0, 5 -> 6.
        3 => {
            g.o(n).xd = 10;
            n.wrapping_mul(0x1f)
        }
        4 => {
            g.o(n).xd = 0;
            n.wrapping_mul(0x1f)
        }
        5 => {
            g.o(n).xd = 6;
            n.wrapping_mul(0x1f)
        }
        _ => msg,
    }
}

/// `msg_beenest`.
pub fn msg_beenest(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let mut sh = base(g, kinds::BEENEST);
            if o.counter == 1 {
                sh += 1;
            } else if o.counter == 2 {
                sh += if o.xd < 1 { 2 } else { 3 };
            }
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        1 => {
            if kflags(g, z) & 0x4000 != 0 {
                let (x, y) = (i32::from(g.objs[n as usize].x), i32::from(g.objs[n as usize].y));
                let s = g.kinds[kinds::BEENEST as usize].score;
                g.addscore(s, x, y);
                g.explode1(x, y, 10);
                g.killobj(n);
                g.snd_play(3, 0x20);
            }
            msg
        }
        2 => {
            if g.gamecount & 3 == 2 {
                if g.objs[n as usize].counter == 0 {
                    if g.rand() % 0x20 != 0 {
                        return 0;
                    }
                    g.o(n).counter = 1;
                    let (dx, dy) = g.seekplayer(n);
                    g.o(n).xd = dx;
                    g.o(n).yd = dy;
                } else {
                    let o = g.o(n);
                    o.counter += 1;
                    if o.counter > 2 {
                        o.counter = 0;
                        let (x, y) = (i32::from(o.x) + i32::from(o.xd) * 8, i32::from(o.y));
                        g.addobj(kinds::BEESWARM, x, y);
                    }
                }
            }
            1
        }
        _ => msg,
    }
}

/// `msg_beeswarm`.
pub fn msg_beeswarm(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = base(g, kinds::BEESWARM) + i32::from(o.counter) + if o.xd < 1 { 0 } else { 3 } + 4;
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
            }
            msg
        }
        2 => {
            let o = g.o(n);
            o.state = o.state.wrapping_add(1);
            if o.state < 0xa1 {
                o.counter += 1;
                if o.counter > 2 {
                    o.counter = 0;
                }
                let (dx, dy) = g.seekplayer(n);
                g.o(n).xd = dx;
                g.o(n).yd = dy;
                let r = g.rand();
                let o = g.o(n);
                o.xd = ((r % 2 + o.xd * 2) * tab(&SWARM_MUL, o.state & 0x1f) as i16) / 2;
                let r = g.rand();
                let o = g.o(n);
                o.yd = ((r % 2 + o.yd * 2) * tab(&SWARM_MUL, (o.state + 0x10) & 0x1f) as i16) / 2;
                let (x, y) = (i32::from(o.x) + i32::from(o.xd), i32::from(o.y) + i32::from(o.yd));
                g.justmove(n, x, y);
            } else {
                g.killobj(n);
            }
            1
        }
        _ => msg,
    }
}

/// `msg_crab`.
pub fn msg_crab(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = i32::from(o.counter) + base(g, kinds::CRAB);
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
            }
            msg
        }
        2 => {
            let o = g.o(n);
            o.counter = o.counter.wrapping_add(1) & 3;
            if g.objs[n as usize].state == 0 {
                if g.objs[n as usize].xd == 0 {
                    let r = g.rand();
                    g.o(n).xd = (r % 2) * 8 - 4;
                }
                let (x, y) = (g.objs[n as usize].x, g.objs[n as usize].y);
                if x & 0xf == 0 && g.cando(n, i32::from(x), i32::from(y), 4) == 0 && g.rand() % 2 == 0 {
                    g.o(n).state = 1;
                }
                if g.objs[n as usize].state == 0 {
                    let xd = g.objs[n as usize].xd;
                    if !g.crawl(n, i32::from(xd), 0) {
                        g.o(n).xd = xd.wrapping_neg();
                    }
                }
            }
            if g.objs[n as usize].state == 1 {
                if g.objs[n as usize].yd == 0 {
                    let r = g.rand();
                    g.o(n).yd = (r % 2) * 4 - 2;
                }
                let o = &g.objs[n as usize];
                let (x, y, yd) = (i32::from(o.x), o.y, o.yd);
                if !g.justmove(n, x, i32::from(y.wrapping_add(yd))) {
                    g.o(n).yd = yd.wrapping_neg();
                    let o = &g.objs[n as usize];
                    let y2 = i32::from(o.y.wrapping_add(o.yd));
                    g.justmove(n, x, y2);
                }
                if g.objs[n as usize].y & 0xf == 0 {
                    let xd = g.objs[n as usize].xd;
                    if g.crawl(n, i32::from(xd), 0) {
                        g.o(n).state = 0;
                    } else if g.crawl(n, -i32::from(xd), 0) {
                        g.o(n).state = 0;
                        g.o(n).xd = xd.wrapping_neg();
                    }
                }
            }
            1
        }
        _ => msg,
    }
}

/// `msg_croc`.
pub fn msg_croc(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let b = base(g, kinds::CROC);
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let (x, y, c) = (i32::from(o.x), i32::from(o.y), o.counter);
            if o.xd < 1 {
                g.drawshape(tab(&CROC_A, c) + b + 8, x, y);
                g.drawshape(tab(&CROC_B, c) + b + 8, x + 0x20, y);
            } else {
                g.drawshape(tab(&CROC_A, c) + b, x + 0x20, y);
                g.drawshape(tab(&CROC_B, c) + b, x, y);
            }
            0
        }
        1 => {
            if z != 0 {
                // DOS bug kept: tests info[kind].flags (stride 8), not kindflags.
                let k = u16::from(g.objs[z as usize].kind);
                if g.info_of(k).flags & 0x4000 == 0 || g.objs[n as usize].state != 0 {
                    return msg;
                }
                g.notemod(n);
                g.o(n).state = 0x10;
                let (sx, _) = g.seekplayer(n);
                let xd = g.objs[n as usize].xd;
                if xd.wrapping_mul(sx) < 1 {
                    g.playerkill(n);
                } else {
                    g.o(n).xd = xd.wrapping_neg();
                }
                return 1;
            }
            g.hitplayer(n);
            1
        }
        2 => {
            let o = g.o(n);
            if o.state > 0 {
                o.state -= 1;
            }
            o.counter = o.counter.wrapping_add(1) & 3;
            let xd = i32::from(o.xd);
            if !g.crawl(n, xd, 0) {
                let o = g.o(n);
                o.xd = o.xd.wrapping_neg();
            }
            1
        }
        _ => msg,
    }
}

/// `msg_epic`: score block the player bumps (Ep1 25 points a hit, Ep2/3 2).
pub fn msg_epic(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = base(g, kinds::EPIC) + i32::from(g.gamecount & 7);
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        1 => {
            if z == 0 {
                let (x, y) = (i32::from(g.objs[n as usize].x), i32::from(g.objs[n as usize].y));
                let pts = if g.episode == Episode::One { 0x19 } else { 2 };
                g.addscore(pts, x, y);
                let o = g.o(n);
                o.state = o.state.wrapping_add(1);
                if o.state < 0xb {
                    g.snd_play(2, 0x20);
                } else {
                    g.explode1(x, y, 10);
                    g.killobj(n);
                    g.snd_play(3, 0x30);
                }
            }
            msg
        }
        2 => 1,
        _ => msg,
    }
}

/// `msg_spinblad`: the player's homing spin blade.
pub fn msg_spinblad(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = base(g, kinds::SPINBLAD) + i32::from(o.counter);
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        1 => {
            if z == 0 && g.objs[n as usize].substate > 7 {
                g.killobj(n);
                return 1;
            }
            if kflags(g, z) & 0x400 == 0 {
                return msg;
            }
            g.killobj(n);
            g.playerkill(z);
            g.snd_play(3, 10);
            1
        }
        2 => {
            let o = g.o(n);
            o.counter = (sgn(o.xd) + o.counter) & 3;
            o.substate = o.substate.wrapping_add(1);
            if g.objs[n as usize].substate < 0x40 && g.onscreen(n) {
                let mut v = (0i16, 0i16);
                let mut best = -1i16;
                let mut bestd = 0x7fffi16;
                for k in 0..g.scrnobjs.len() {
                    let m = g.scrnobjs[k];
                    if kflags(g, m) & 0x400 != 0 && m != 0 {
                        let d = g.vectdist(n, m);
                        if d < bestd && d < 0x60 {
                            best = m;
                            bestd = d;
                        }
                    }
                }
                if best > -1 {
                    v = g.pointvect(best, n, 3);
                }
                // The y pull is always 1 (gravity); pointvect's y is discarded.
                v.1 = 1;
                let o = g.o(n);
                o.xd = o.xd.wrapping_add(v.0).clamp(-0xc, 0xc);
                o.yd = o.yd.wrapping_add(v.1).clamp(-0xc, 0xc);
                let (x, y, xd, yd) = (o.x, o.y, o.xd, o.yd);
                let hits = g.trybreakwall(n, i32::from(x.wrapping_add(xd)), i32::from(y.wrapping_add(yd)));
                let o = g.o(n);
                o.substate = o.substate.wrapping_add(hits.wrapping_mul(10));
                if !g.justmove(n, i32::from(x.wrapping_add(xd)), i32::from(y)) {
                    g.o(n).xd = xd.wrapping_neg();
                }
                let x = g.objs[n as usize].x;
                let kyl = g.kinds[kinds::SPINBLAD as usize].yl;
                let target = ((y.wrapping_add(yd) as u16 & 0xfff0).wrapping_add(0x10) as i16).wrapping_sub(kyl);
                if !g.justmove(n, i32::from(x), i32::from(y.wrapping_add(yd))) {
                    g.snd_play(1, 0x23);
                    if g.objs[n as usize].y == target || !g.justmove(n, i32::from(x), i32::from(target)) {
                        let o = g.o(n);
                        o.yd = o.yd.wrapping_neg();
                    }
                }
                let (x, y) = (g.objs[n as usize].x, g.objs[n as usize].y);
                if g.justmove(n, i32::from(x), i32::from(y)) {
                    return 1;
                }
            }
            g.killobj(n);
            1
        }
        _ => msg,
    }
}

/// `msg_skull`: fire skull, lit by trigger msg 3.
pub fn msg_skull(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = z;
    let b = base(g, kinds::SKULL);
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let (x, y, sc, st) = (i32::from(o.x), i32::from(o.y), o.statecount, o.state);
            g.drawshape(tab(&SKULL_BODY, (sc / 2) & 3) + b, x, y);
            if st == 0 {
                return n.wrapping_mul(0x1f);
            }
            g.drawshape(tab(&SKULL_FLAME, sc) + b, x, y + 5);
            g.drawshape(tab(&SKULL_FLAME, sc.wrapping_add(4) & 7) + b, x + 10, y + 6);
            0
        }
        2 => {
            let o = g.o(n);
            if o.state != 0 {
                o.statecount = o.statecount.wrapping_add(1) & 7;
                return 1;
            }
            0
        }
        3 => {
            let o = g.o(n);
            if o.state == 0 {
                o.state = 1;
                o.statecount = 0;
                g.snd_play(4, 0x21);
                return 1;
            }
            0
        }
        _ => msg,
    }
}

/// `msg_button`: toggles and sends trigger msg 4 (on) or 5 (off).
pub fn msg_button(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = z;
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = base(g, kinds::BUTTON) + 1 - i32::from(o.state) + i32::from(o.xd > 0) * 2;
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        1 => {
            if g.objs[n as usize].substate == 0 {
                let o = g.o(n);
                o.state = 1 - o.state;
                let (st, c) = (o.state, o.counter);
                g.sendtrig(c, if st == 1 { 4 } else { 5 }, n);
                g.snd_play(3, 0x2c);
            }
            g.o(n).substate = 3;
            1
        }
        2 => {
            let o = g.o(n);
            if o.substate > 0 {
                o.substate -= 1;
            }
            0
        }
        _ => msg,
    }
}

/// `msg_pac`: follows runs of its own map code.
pub fn msg_pac(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let mut sh = base(g, kinds::PAC);
            if o.xd < 0 {
                sh += 1;
            } else if o.yd >= 1 {
                sh += 3;
            } else if o.yd < 0 {
                sh += 2;
            }
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
            } else if g.objs[z as usize].kind == kinds::FIREBULLET {
                g.killobj(n);
            }
            msg
        }
        2 => {
            let o = &g.objs[n as usize];
            if o.x & 0xf == 0 && o.y & 0xf == 0 {
                let (cx, cy) = (i32::from(o.x / 0x10), i32::from(o.y / 0x10));
                let (oxd, oyd) = (o.xd, o.yd);
                let cur = g.bd(cx, cy) & 0x3fff;
                let mut dx = i32::from(sgn(oxd));
                let mut dy = i32::from(sgn(oyd));
                if dx == 0 && dy == 0 {
                    if g.rand() % 2 == 0 {
                        dx = 1;
                    } else {
                        dy = 1;
                    }
                }
                if g.bd(cx + dx, cy + dy) & 0x3fff != cur {
                    let s = i32::from(g.rand() % 2) * 2 - 1;
                    let t = dx * s;
                    dx = dy * s;
                    dy = t;
                    if g.bd(cx + dx, cy + dy) & 0x3fff != cur {
                        dx = -dx;
                        dy = -dy;
                        if g.bd(cx + dx, cy + dy) & 0x3fff != cur {
                            dx = -i32::from(sgn(oxd));
                            dy = -i32::from(sgn(oyd));
                            if g.bd(cx + dx, cy + dy) & 0x3fff != cur {
                                dx = 0;
                                dy = 0;
                            }
                        }
                    }
                }
                let o = g.o(n);
                o.xd = o.counter.wrapping_mul(dx as i16);
                o.yd = o.counter.wrapping_mul(dy as i16);
            }
            let o = &g.objs[n as usize];
            let (x, y) = (i32::from(o.x.wrapping_add(o.xd)), i32::from(o.y.wrapping_add(o.yd)));
            g.trymove(n, x, y);
            1
        }
        _ => msg,
    }
}

/// `msg_bubble`.
pub fn msg_bubble(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = z;
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = base(g, kinds::BUBBLE) + i32::from(o.counter) + 6;
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        2 => {
            if g.rand() % 0xf == 0 {
                g.o(n).counter += 1;
            }
            if g.objs[n as usize].counter < 3 && g.onscreen(n) {
                let o = &g.objs[n as usize];
                let y = i32::from(o.y.wrapping_sub(o.counter).wrapping_sub(1));
                let x0 = o.x;
                let x = i32::from((g.rand() % 3).wrapping_add(x0).wrapping_sub(1));
                if g.fishdo(n, x, y) {
                    return 1;
                }
            }
            g.killobj(n);
            1
        }
        _ => msg,
    }
}

/// `msg_jellyfish`.
pub fn msg_jellyfish(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = tab(&JELLY_SH, o.counter) + base(g, kinds::JELLYFISH);
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
            } else if kflags(g, z) & 0x4000 != 0 {
                let (x, y) = (i32::from(g.objs[n as usize].x), i32::from(g.objs[n as usize].y));
                g.explode1(x, y, 0x14);
                g.killobj(n);
            }
            msg
        }
        2 => {
            let o = g.o(n);
            o.counter += 1;
            if o.counter > 9 {
                o.counter = 0;
            }
            let r = g.rand();
            let o = g.o(n);
            o.xd = o.xd.wrapping_add((r % 3 - 1) * (i16::from(o.xd.wrapping_abs() < 3) + 1)).clamp(-6, 6);
            let r = g.rand();
            let o = g.o(n);
            // DOS reads `yd < 2` here, not `abs(yd) < 2`.
            o.yd = o.yd.wrapping_add((r % 3 - 1) * (i16::from(o.yd < 2) + 1)).clamp(-6, 6);
            let (x, y, xd) = (o.x, o.y, o.xd);
            if !g.fishdo(n, i32::from(x.wrapping_add(xd)), i32::from(y)) {
                g.o(n).xd = xd.wrapping_neg();
            }
            let o = &g.objs[n as usize];
            let (x, y, yd) = (o.x, o.y, o.yd);
            if !g.fishdo(n, i32::from(x), i32::from(y.wrapping_add(yd))) {
                g.o(n).yd = yd.wrapping_neg();
            }
            1
        }
        _ => msg,
    }
}

/// `msg_badfish`.
pub fn msg_badfish(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = tab(&BADFISH_SH, o.counter & 3) + base(g, kinds::BADFISH) + i32::from(o.xd > 0) * 3 + 0xf;
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
            } else if kflags(g, z) & 0x4000 != 0 {
                g.playerkill(n);
            }
            msg
        }
        2 => {
            let o = g.o(n);
            o.counter = o.counter.wrapping_add(1);
            if g.rand() % 0x14 == 0 {
                let r = g.rand();
                g.o(n).xd = (r % 3) * 4 - 4;
                if g.objs[n as usize].xd == 0 {
                    let r = g.rand();
                    g.o(n).yd = (r % 2) * 4 - 2;
                } else {
                    let r = g.rand();
                    g.o(n).yd = (r % 3) * 2 - 2;
                }
            }
            let o = &g.objs[n as usize];
            let (x, y, xd) = (o.x, o.y, o.xd);
            if !g.fishdo(n, i32::from(x.wrapping_add(xd)), i32::from(y)) {
                g.o(n).xd = xd.wrapping_neg();
            }
            let o = &g.objs[n as usize];
            let (x, y, yd) = (o.x, o.y, o.yd);
            if !g.fishdo(n, i32::from(x), i32::from(y.wrapping_add(yd))) {
                g.o(n).yd = yd.wrapping_neg();
            }
            if g.rand() % 4 == 0 {
                let o = &g.objs[n as usize];
                let (x, y) = (i32::from(o.x) + 6, i32::from(o.y) - 2);
                g.addobj(kinds::BUBBLE, x, y);
            }
            1
        }
        _ => msg,
    }
}

/// `msg_elev`: lift that rides a column of map code 0x8a.
pub fn msg_elev(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let cx = i32::from(g.objs[n as usize].x >> 4);
    let cy = i32::from(g.objs[n as usize].y >> 4);
    // Ep2/Ep3 poke bd directly and set the redraw bits; Ep1 uses setboard.
    let ep1 = g.episode == Episode::One;
    match msg {
        0 => {
            let (x, y) = (i32::from(g.objs[n as usize].x), i32::from(g.objs[n as usize].y));
            g.drawshape(0xe2c, x, y);
            0
        }
        1 => {
            if g.objs[z as usize].kind == kinds::PLAYER {
                g.o(n).state = 6;
                if !g.first[FIRST_ELEV] {
                    g.first[FIRST_ELEV] = true;
                    g.putbotmsg(ELEVMSG, 2);
                }
                let dy1 = g.inp.dy1;
                if dy1 < 0 {
                    g.o(z).yd = 0;
                    if g.objs[n as usize].substate != dy1 {
                        g.snd_play(2, 0x1d);
                    }
                    let px = i32::from(g.objs[0].x);
                    if g.justmove(0, px, (cy - 2) * 0x10) {
                        let (x, y) = (i32::from(g.objs[n as usize].x), i32::from(g.objs[n as usize].y));
                        g.moveobj(n, x, y - 0x10);
                        if ep1 {
                            g.setboard(cx, cy, 0x8a);
                        } else {
                            bd_poke(g, cx, cy, 0xc08a);
                        }
                    }
                } else if dy1 > 0 {
                    g.o(z).yd = 0;
                    if g.objs[n as usize].substate != dy1 {
                        g.snd_play(2, 0x1e);
                    }
                    if g.bd(cx, cy + 1) & 0x3fff == 0x8a {
                        let v = g.bd(cx, cy) & 0x3fff;
                        if ep1 {
                            g.setboard(cx, cy + 1, v);
                        } else {
                            bd_poke(g, cx, cy + 1, v | 0xc000);
                        }
                        let (x, y) = (i32::from(g.objs[n as usize].x), i32::from(g.objs[n as usize].y));
                        g.moveobj(n, x, y + 0x10);
                        let px = i32::from(g.objs[0].x);
                        g.justmove(0, px, cy << 4);
                    }
                }
                g.o(n).substate = dy1;
            }
            1
        }
        2 => {
            let o = g.o(n);
            if o.state > 0 {
                o.state -= 1;
            }
            if o.state != 0 || g.bd(cx, cy + 1) & 0x3fff != 0x8a || g.objs[n as usize].counter == -1 {
                return 0;
            }
            let v = g.bd(cx, cy) & 0x3fff;
            if ep1 {
                g.setboard(cx, cy + 1, v);
            } else {
                bd_poke(g, cx, cy + 1, v | 0xc000);
            }
            let (x, y) = (i32::from(g.objs[n as usize].x), i32::from(g.objs[n as usize].y));
            g.moveobj(n, x, y + 0x10);
            1
        }
        _ => msg,
    }
}

/// `msg_firebullet`: the player's wavy fireball.
pub fn msg_firebullet(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = base(g, kinds::FIREBULLET) + i32::from(o.counter);
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        1 => {
            if kflags(g, z) & 0x80 != 0 {
                g.killobj(n);
                g.playerkill(z);
                g.snd_play(3, 10);
            }
            1
        }
        2 => {
            if g.onscreen(n) {
                let o = g.o(n);
                o.counter = o.counter.wrapping_add(1) & 3;
                o.state = o.state.wrapping_add(1);
                if o.state > 0x13 {
                    o.state = 0;
                }
                let (x, y, xd, yd) = (o.x, o.y, o.xd, o.yd);
                g.trybreakwall(n, i32::from(x.wrapping_add(xd)), i32::from(y.wrapping_add(yd)));
                let o = &g.objs[n as usize];
                let (x, y, yd, st) = (o.x, o.y, o.yd, o.state);
                g.justmove(n, i32::from(x), tab(&FIREBULLET_DY, st) + i32::from(y.wrapping_add(yd)));
                let o = &g.objs[n as usize];
                let (x, y, xd) = (o.x, o.y, o.xd);
                if g.justmove(n, i32::from(x.wrapping_add(xd)), i32::from(y)) {
                    let o = g.o(n);
                    o.substate = o.substate.wrapping_add(1);
                    if o.substate < 0x50 {
                        return 1;
                    }
                }
            }
            g.killobj(n);
            1
        }
        _ => msg,
    }
}

/// `msg_fishbullet`.
pub fn msg_fishbullet(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = z;
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = base(g, kinds::FISHBULLET) + i32::from(o.xd > 0) + 0x15;
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        2 => {
            if !g.onscreen(n) {
                g.killobj(n);
                return 0;
            }
            let o = &g.objs[n as usize];
            let (x, y) = (i32::from(o.x.wrapping_add(o.xd)), i32::from(o.y));
            if !g.justmove(n, x, y) {
                g.killobj(n);
            }
            1
        }
        _ => msg,
    }
}

/// `msg_searock`: emits bubbles.
pub fn msg_searock(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = z;
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = base(g, kinds::SEAROCK) + 0x22;
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        2 => {
            if g.rand() % 0xc == 0 {
                let o = &g.objs[n as usize];
                let (x, y) = (i32::from(o.x) + 2, i32::from(o.y) + 4);
                g.addobj(kinds::BUBBLE, x, y);
                1
            } else {
                0
            }
        }
        _ => msg,
    }
}

/// `msg_eyes`: eyes that follow the player.
pub fn msg_eyes(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = z;
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = base(g, kinds::EYE);
            let (x, y, xd, yd) = (i32::from(o.x), i32::from(o.y), i32::from(o.xd), i32::from(o.yd));
            g.drawshape(sh, x, y);
            g.drawshape(sh + 1, x + xd + 5, y + yd + 4);
            0
        }
        2 => {
            let (mut vx, mut vy) = g.pointvect(0, n, 3);
            if vy < 2 {
                if vy != 1 {
                    vy = -1;
                }
            } else {
                vy = 1;
            }
            if vx < -2 {
                vx = -2;
            }
            let o = g.o(n);
            if o.xd == vx && o.yd == vy {
                0
            } else {
                o.xd = vx;
                o.yd = vy;
                1
            }
        }
        _ => msg,
    }
}

/// `msg_vineclimb`: creature on a vine that knocks the player off.
pub fn msg_vineclimb(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = base(g, kinds::VINECLIMB) + i32::from(o.counter / 2);
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x, y);
            0
        }
        1 => {
            if z == 0 {
                if g.stinfo(g.objs[0].state) & 2 == 0 {
                    let (px, py) = (i32::from(g.objs[0].x), i32::from(g.objs[0].y));
                    if !g.justmove(0, px - 8, py) {
                        g.justmove(0, px + 8, py);
                    }
                    g.objs[0].state = 0;
                    g.objs[0].substate = 0;
                }
                g.hitplayer(n);
            }
            msg
        }
        2 => {
            let o = g.o(n);
            o.counter = o.counter.wrapping_add(1) & 7;
            if o.yd == 0 {
                o.yd = 2;
            }
            let (x, y, yd) = (i32::from(o.x), o.y, o.yd);
            let ny = i32::from(y.wrapping_add(yd));
            if g.objdo(n, x, ny, 4) == 0 {
                g.moveobj(n, x, ny);
            } else {
                g.o(n).yd = yd.wrapping_neg();
            }
            1
        }
        _ => msg,
    }
}

/// `msg_flag`: map flag for a finished level.
pub fn msg_flag(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = base(g, kinds::FLAG) + i32::from(o.counter / 2) + 1;
            let (x, y) = (i32::from(o.x), i32::from(o.y));
            g.drawshape(sh, x + 2, y);
            0
        }
        1 => {
            if z == 0 && g.objs[n as usize].state == 0 {
                g.o(n).state = 1;
                let (x, y) = (i32::from(g.objs[n as usize].x), i32::from(g.objs[n as usize].y));
                g.addscore(6, x, y);
                g.snd_play(2, 0x20);
                g.explode1(x, y, 5);
            }
            1
        }
        2 => {
            let o = g.o(n);
            o.counter += 1;
            if o.counter > 5 {
                o.counter = 0;
            }
            i16::from(o.counter & 1 == 0)
        }
        _ => msg,
    }
}

/// `msg_macrotrig`.
pub fn msg_macrotrig(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = (g, n, z);
    if msg == 1 {
        1
    } else {
        msg
    }
}

/// `msg_txtmsg`: bottom-line message on touch, 8-tick re-arm.
pub fn msg_txtmsg(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = z;
    match msg {
        1 => {
            if g.objs[n as usize].state == 0 {
                let t = g.objs[n as usize].text.clone().unwrap_or_default();
                g.putbotmsg(&t, 7);
                g.snd_play(3, 0x14);
            }
            g.o(n).state = 8;
            n.wrapping_mul(0x1f)
        }
        2 => {
            let o = g.o(n);
            if o.state > 0 {
                o.state -= 1;
            }
            n.wrapping_mul(0x1f)
        }
        _ => msg,
    }
}

/// `msg_mapdemo`: map-screen banner pinned to the view.
pub fn msg_mapdemo(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let _ = z;
    match msg {
        // DOS draws the banner only when x_ourmode is not CGA.
        0 if g.cga => 0,
        0 => {
            let o = &g.objs[n as usize];
            let (x, y, xd) = (i32::from(o.x), i32::from(o.y), o.xd);
            let b = base(g, kinds::MAPDEMO);
            let mut i = 0;
            while i < tab(&MAPDEMO_TAB, xd.wrapping_add(2)) {
                g.drawshape(tab(&MAPDEMO_TAB, xd) + b + i + 0x4000, x + i * 0x10, y);
                i += 1;
            }
            0
        }
        // designflag is false.
        2 => {
            let (x0, y0) = (g.vp.x0, g.vp.y0);
            let (sx, sy) = (g.scrollxd, g.scrollyd);
            let o = g.o(n);
            o.x = x0.wrapping_add(sx).wrapping_add(0x10);
            o.y = y0.wrapping_add(sy).wrapping_add(4);
            1
        }
        _ => msg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Info, Obj};

    /// Game with every map code passable (`F_PASS | F_NOSTAIR`).
    fn game(ep: Episode) -> Game {
        let info = (0..0x2000).map(|_| Info { sh: 0, flags: 3, name: String::new() }).collect();
        let mut g = Game::new(ep, info);
        g.objs[0] = Obj { kind: kinds::PLAYER, x: 0x200, y: 0x100, xl: 16, yl: 32, ..Obj::default() };
        g.numobjs = 1;
        g
    }

    fn add(g: &mut Game, kind: u8, x: i32, y: i32) -> i16 {
        g.addobj(kind, x, y)
    }

    #[test]
    fn stalag_drops_on_msg_3_and_5_not_4_and_caps_at_16() {
        let mut g = game(Episode::One);
        let s = add(&mut g, kinds::STALAG, 0x40, 0x40);
        let t = add(&mut g, kinds::SWITCH, 0x80, 0x40);
        msg_stalag(&mut g, s, 4, t);
        assert_eq!(g.objs[s as usize].yd, 0);
        assert_eq!(msg_stalag(&mut g, s, 2, 0), 0);
        msg_stalag(&mut g, s, 5, t);
        assert_eq!(g.objs[s as usize].yd, 2);
        // The trigger sender is killed.
        assert_eq!(g.objs[t as usize].kind, kinds::KILLME);
        assert_eq!(g.sounds, vec![(3, 0x2f)]);
        for _ in 0..10 {
            msg_stalag(&mut g, s, 2, 0);
        }
        assert_eq!(g.objs[s as usize].yd, 0x10);
    }

    #[test]
    fn knight_trigger_targets_and_deadly_frame() {
        let mut g = game(Episode::One);
        let k = add(&mut g, kinds::KNIGHT, 0x40, 0x40);
        msg_knight(&mut g, k, 3, 0);
        assert_eq!(g.objs[k as usize].xd, 10);
        msg_knight(&mut g, k, 4, 0);
        assert_eq!(g.objs[k as usize].xd, 0);
        msg_knight(&mut g, k, 5, 0);
        assert_eq!(g.objs[k as usize].xd, 6);
        // Advances only on odd ticks, stops at xd, and is deadly at statecount 6.
        for t in 0..20u16 {
            g.gamecount = t;
            msg_knight(&mut g, k, 2, 0);
        }
        assert_eq!(g.objs[k as usize].statecount, 6);
        assert_eq!(g.objs[k as usize].state, 1);
        msg_knight(&mut g, k, 1, 0);
        assert_eq!(g.botmsg, XKNIGHTMSG.to_vec());
        // p_ouch(0x10, 2) is fatal: death state 5, substate 2.
        assert_eq!((g.pl.health, g.objs[0].state, g.objs[0].substate), (0, 5, 2));
    }

    #[test]
    fn knight_full_swing_wraps_and_clears_target() {
        let mut g = game(Episode::One);
        let k = add(&mut g, kinds::KNIGHT, 0x40, 0x40);
        msg_knight(&mut g, k, 3, 0);
        for t in 0..20u16 {
            g.gamecount = 2 * t + 1;
            msg_knight(&mut g, k, 2, 0);
        }
        assert_eq!(g.objs[k as usize].statecount, 0);
        assert_eq!(g.objs[k as usize].xd, 0);
    }

    #[test]
    fn elev_drops_one_cell_after_6_idle_ticks_ep1_no_redraw_bits() {
        let mut g = game(Episode::One);
        let e = add(&mut g, kinds::ELEV, 0x40, 0x40);
        g.setboard(4, 4, 0x12);
        g.setboard(4, 5, 0x8a);
        g.o(e).state = 2;
        assert_eq!(msg_elev(&mut g, e, 2, 0), 0);
        assert_eq!(msg_elev(&mut g, e, 2, 0), 1);
        assert_eq!(g.objs[e as usize].y, 0x50);
        assert_eq!(g.bd(4, 5), 0x12);
    }

    #[test]
    fn elev_ep3_sets_redraw_bits() {
        let mut g = game(Episode::Three);
        let e = add(&mut g, kinds::ELEV, 0x40, 0x40);
        g.setboard(4, 4, 0x12);
        g.setboard(4, 5, 0x8a);
        assert_eq!(msg_elev(&mut g, e, 2, 0), 1);
        assert_eq!(g.bd(4, 5), 0xc012);
    }

    #[test]
    fn elev_up_marks_vacated_cell_0x8a() {
        let mut g = game(Episode::One);
        let e = add(&mut g, kinds::ELEV, 0x200, 0x120);
        g.inp.dy1 = -1;
        msg_elev(&mut g, e, 1, 0);
        assert_eq!(g.objs[e as usize].y, 0x110);
        assert_eq!(g.bd(0x20, 0x12), 0x8a);
        assert_eq!(g.objs[e as usize].state, 6);
        assert_eq!(g.objs[e as usize].substate, -1);
        assert_eq!(g.sounds, vec![(2, 0x1d)]);
        assert_eq!(g.botmsg, ELEVMSG.to_vec());
    }

    #[test]
    fn epic_score_differs_by_episode() {
        for (ep, pts) in [(Episode::One, 0x19), (Episode::Two, 2), (Episode::Three, 2)] {
            let mut g = game(ep);
            let e = add(&mut g, kinds::EPIC, 0x40, 0x40);
            msg_epic(&mut g, e, 1, 0);
            assert_eq!(g.pl.score, pts);
        }
    }

    #[test]
    fn snake_shrinks_by_8_per_weapon_hit() {
        let mut g = game(Episode::One);
        let s = add(&mut g, kinds::SNAKE, 0x40, 0x40);
        let k = add(&mut g, kinds::KNIFE, 0x40, 0x40);
        msg_snake(&mut g, s, 1, k);
        assert_eq!(g.objs[s as usize].xl, 48);
        assert_eq!(g.objs[s as usize].state, 0x10);
        msg_snake(&mut g, s, 1, k);
        assert_eq!(g.objs[s as usize].xl, 48);
    }

    #[test]
    fn button_toggles_and_debounces() {
        let mut g = game(Episode::One);
        let b = add(&mut g, kinds::BUTTON, 0x40, 0x40);
        let s = add(&mut g, kinds::SKULL, 0x80, 0x40);
        g.o(s).counter = 7;
        g.o(b).counter = 7;
        msg_button(&mut g, b, 1, 0);
        assert_eq!(g.objs[b as usize].state, 1);
        msg_button(&mut g, b, 1, 0);
        assert_eq!(g.objs[b as usize].state, 1);
        assert_eq!(g.objs[b as usize].substate, 3);
    }

    #[test]
    fn eyes_clamp_vertical_to_plus_minus_one() {
        let mut g = game(Episode::One);
        let e = add(&mut g, kinds::EYE, 0x200, 0x100);
        // Player directly level: y component 0 becomes -1.
        g.objs[0].x = 0x210;
        assert_eq!(msg_eyes(&mut g, e, 2, 0), 1);
        assert_eq!((g.objs[e as usize].xd, g.objs[e as usize].yd), (3, -1));
        g.objs[0].x = 0x100;
        msg_eyes(&mut g, e, 2, 0);
        assert_eq!(g.objs[e as usize].xd, -2);
    }

    #[test]
    fn mapdemo_draws_count_from_second_half_of_table() {
        let mut g = game(Episode::One);
        let m = add(&mut g, kinds::MAPDEMO, 0x40, 0x40);
        msg_mapdemo(&mut g, m, 0, 0);
        assert_eq!(g.draws.len(), 4);
        g.draws.clear();
        g.o(m).xd = 1;
        msg_mapdemo(&mut g, m, 0, 0);
        assert_eq!(g.draws.len(), 3);
        g.draws.clear();
        g.cga = true;
        msg_mapdemo(&mut g, m, 0, 0);
        assert!(g.draws.is_empty());
    }
}
