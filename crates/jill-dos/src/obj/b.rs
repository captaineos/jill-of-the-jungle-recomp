//! Object handlers ported from DOS (batch b).


use crate::kinds::{self, BOULDER, DEMON, EXPL1, EXPL2, FATSO, FIRE, FIREBALL, GEM, ROMAN, SWITCH};
use crate::{Draw, Episode, Game};

/// `first_*` hint flags as `g.first` slots, in DOS data order (true = hint already shown).
pub const FIRST_NOKEY: usize = 0;
/// `first_opendoor`.
pub const FIRST_OPENDOOR: usize = 1;
/// `first_apple`.
pub const FIRST_APPLE: usize = 2;
/// `first_knife`.
pub const FIRST_KNIFE: usize = 3;
/// `first_key`.
pub const FIRST_KEY: usize = 4;
/// `first_openmapdoor`.
pub const FIRST_OPENMAPDOOR: usize = 5;
/// `first_nogem`.
pub const FIRST_NOGEM: usize = 6;
/// `first_switch`.
pub const FIRST_SWITCH: usize = 7;
/// `first_elev`.
pub const FIRST_ELEV: usize = 8;
/// `first_hitknight`.
pub const FIRST_HITKNIGHT: usize = 9;
/// `first_touchgem`.
pub const FIRST_TOUCHGEM: usize = 10;

/// `inv_shape` (same in all episodes).
const INV_SHAPE: [i16; 11] = [38, 12, 13, 11, 14, 15, 18, 20, 35, 36, 37];
/// `inv_xfm` for Ep1 (item 6 is a pickup).
const INV_XFM_EP1: [i16; 11] = [1, 0, 0, 0, 1, 1, 0, 1, 0, 0, 0];
/// `inv_xfm` for Ep2 and Ep3 (item 6 transforms).
const INV_XFM_EP23: [i16; 11] = [1, 0, 0, 0, 1, 1, 1, 1, 0, 0, 0];
/// `inv_first` initial values (same in all episodes).
pub const INV_FIRST: [i16; 11] = [1, 1, 1, 1, -1, -1, -1, -1, 1, 1, 1];
/// `inv_getmsg` for Ep1.
const INV_GETMSG_EP1: [&[u8]; 11] = [
    b"FOOF!",
    b"USE KEYS TO OPEN DOORS",
    b"YOU FOUND A KNIFE",
    b"YOU FOUND A GEM",
    b"POOF!",
    b"ZZZZZZZT!",
    b"A BAG OF COINS!",
    b"KABOOM!",
    b"YOU FIND A SPINNING BLADE",
    b"EXTRA JUMPING POWER",
    b"SHIELD OF INVINCIBILITY",
];
/// `inv_getmsg` for Ep2.
const INV_GETMSG_EP2: [&[u8]; 11] = [
    b"FOOF!",
    b"USE KEYS TO OPEN DOORS",
    b"YOU FOUND A KNIFE",
    b"YOU FOUND A GEM",
    b"POOF!",
    b"ZZZZZZZT!",
    b"WHOOSH!",
    b"KABOOM!",
    b"YOU FOUND A SPINNING BLADE",
    b"EXTRA JUMPING POWER",
    b"SHIELD OF INVINCIBILITY",
];
/// `inv_getmsg` for Ep3.
const INV_GETMSG_EP3: [&[u8]; 11] = [
    b"FOOF!",
    b"USE KEYS TO OPEN DOORS",
    b"YOU FOUND A KNIFE",
    b"YOU FOUND A GEM",
    b"POOF!",
    b"ZZZZZZZT!",
    b"WHOOSH!",
    b"KABOOM!",
    b"YOU FIND A THROWING STAR",
    b"EXTRA JUMPING POWER",
    b"SHIELD OF INVINCIBILITY",
];
/// `msg_demon` frame table (SCOPY from DS:0e2a).
const DEMON_FRAMES: [i16; 6] = [0, 1, 2, 3, 2, 1];
/// `msg_fatso` frame table (SCOPY from DS:0e36).
const FATSO_FRAMES: [i16; 4] = [0, 1, 2, 1];
/// `msg_expl2` frame table (SCOPY from DS:110a).
const EXPL2_FRAMES: [i16; 9] = [32, 31, 30, 29, 28, 29, 30, 31, 32];


/// `kindtable[k] * 0x100`.
fn table(g: &Game, k: u8) -> i32 {
    i32::from(g.kinds[k as usize].table) * 0x100
}

/// 16-bit `a + b` as the DOS `int` argument.
fn add(a: i16, b: i16) -> i32 {
    i32::from(a.wrapping_add(b))
}

/// Direct `bd[x][y] = v` store (Ep2/Ep3 doors write the board without `setboard`).
fn bdset(g: &mut Game, x: i32, y: i32, v: u16) {
    g.bd[(x * 64 + y) as usize & 0x1fff] = v;
}

/// `seekplayer(n, &objs[n].xd, &objs[n].yd)`.
fn seek_into(g: &mut Game, n: i16) {
    let (dx, dy) = g.seekplayer(n);
    g.objs[n as usize].xd = dx;
    g.objs[n as usize].yd = dy;
}

/// `fontcolor` + `wprint` for TEXT6/TEXT8 (VGA: background is `yd`).
fn draw_text(g: &mut Game, n: i16, dy: i16, font: i16) {
    let o = &g.objs[n as usize];
    let d = Draw::Text {
        text: o.text.clone().unwrap_or_default(),
        x: o.x,
        y: o.y.wrapping_add(dy),
        font,
        // CGA fntcolor ignores the colour: fontcolor_cga(2,2,-1) prints magenta (EGA 9), else (3,1,0) grey (EGA 12) on colour 0.
        fg: match (g.cga, o.yd) {
            (false, _) => o.xd,
            (true, -1) => 1,
            (true, _) => 4,
        },
        bg: if g.cga && o.yd != -1 { 0 } else { o.yd },
    };
    g.draws.push(d);
}

/// Shows a one-time hint (`if (first_x) { first_x = 0; putbotmsg(..) }`).
fn hint(g: &mut Game, slot: usize, text: &[u8], col: i16) {
    if !g.first[slot] {
        g.first[slot] = true;
        g.putbotmsg(text, col);
    }
}

/// `msg_key`.
pub fn msg_key(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let (sh, x, y) = (i32::from(o.counter / 2) + 0xe06, o.x, o.y);
            g.drawshape(sh, x.into(), y.into());
            0
        }
        1 => {
            if z != 0 {
                return 0;
            }
            g.addinv(1);
            g.snd_play(3, 6);
            g.killobj(n);
            hint(g, FIRST_KEY, b"YOU FOUND A KEY!", 2);
            1
        }
        2 => {
            let o = g.o(n);
            o.counter = o.counter.wrapping_add(1) & 7;
            i16::from(o.counter & 1 == 0)
        }
        _ => msg,
    }
}

/// `msg_pad`.
pub fn msg_pad(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        // Drawn only in the level designer.
        0 => 0,
        1 => {
            if z == 0 {
                let m = match g.objs[n as usize].state {
                    -1 => 4,
                    1 => 5,
                    _ => 3,
                };
                g.sendtrig(g.objs[n as usize].counter, m, n);
            }
            1
        }
        2 => 0,
        _ => msg,
    }
}

/// `msg_demon`.
pub fn msg_demon(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let ep1 = g.episode == Episode::One;
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let f = DEMON_FRAMES.get((o.counter / 2) as usize).copied().unwrap_or(0);
            let sh = i32::from(f) + table(g, DEMON) + i32::from(o.xd < 0) * 4;
            let (x, y) = (o.x, o.y);
            g.drawshape(sh, x.into(), y.into());
            0
        }
        1 => {
            let weapon = if ep1 {
                g.objs[z as usize].kind == kinds::SPINBLAD
            } else {
                g.kind(z).flags & 0x4000 != 0
            };
            if z == 0 && (!ep1 || g.objs[n as usize].info1 == 0) {
                g.hitplayer(n);
            } else if weapon {
                if g.objs[n as usize].state == 0 {
                    let o = g.o(n);
                    o.statecount = o.statecount.wrapping_add(1);
                    if o.statecount < 6 {
                        let (x, y) = (o.x, o.y);
                        g.explode1(x.into(), y.into(), 4);
                    } else {
                        g.explode2(n);
                        g.killobj(n);
                    }
                }
                g.o(n).state = 4;
            }
            1
        }
        2 => {
            let o = g.o(n);
            o.counter = o.counter.wrapping_add(1);
            if o.counter > 0xb {
                o.counter = 0;
            }
            let (x, y) = (add(o.x, o.xd), add(o.y, o.yd));
            let blocked = !g.justmove(n, x, y) || g.rand() % 0x24 == 0;
            if blocked && (!ep1 || g.objs[n as usize].info1 == 0) {
                let (vx, vy) = g.pointvect(0, n, 4);
                g.o(n).xd = vx;
                g.o(n).yd = vy;
                let (ox, oy) = (g.objs[n as usize].x, g.objs[n as usize].y);
                g.addobj(FIREBALL, ox.into(), oy.into());
                let last = (g.numobjs - 1) as usize;
                g.objs[last].xd = vx;
                g.objs[last].yd = vy;
                if g.rand() % 2 == 0 {
                    let a = g.rand() % 5 - 2;
                    g.o(n).xd = a;
                    let b = g.rand() % 5 - 2;
                    g.o(n).yd = b;
                } else {
                    let o = g.o(n);
                    o.xd /= 2;
                    o.yd /= 2;
                }
            }
            let o = g.o(n);
            o.state -= i16::from(o.state > 0);
            1
        }
        _ => msg,
    }
}

/// `msg_fatso`.
pub fn msg_fatso(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let f = FATSO_FRAMES.get((o.counter / 4) as usize).copied().unwrap_or(0);
            let sh = table(g, FATSO) + i32::from(o.xd > 0) * 3 + i32::from(f);
            let (x, y) = (o.x, o.y);
            g.drawshape(sh, x.into(), y.into());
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
            o.counter = o.counter.wrapping_add(1);
            if o.counter > 0xf {
                o.counter = 0;
            }
            if o.counter & 1 != 0 {
                return 0;
            }
            if g.rand() % 0x1e == 0 {
                seek_into(g, n);
                let o = g.o(n);
                o.yd = 0;
                o.xd = o.xd.wrapping_shl(2);
            }
            let xd = g.objs[n as usize].xd;
            if g.crawl(n, xd.into(), 0) {
                g.snd_play(1, 0x11);
            } else {
                g.o(n).xd = xd.wrapping_neg();
            }
            1
        }
        _ => msg,
    }
}

/// `msg_roman`.
pub fn msg_roman(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = table(g, ROMAN) + i32::from(o.xd > 0) * 8 + i32::from(o.counter);
            let (x, y) = (o.x, o.y);
            g.drawshape(sh, x.into(), y.into());
            0
        }
        1 => {
            if z == 0 && (g.episode != Episode::One || g.objs[n as usize].info1 == 0) {
                g.hitplayer(n);
            }
            1
        }
        2 => {
            let o = g.o(n);
            o.counter = o.counter.wrapping_add(1) & 7;
            if g.rand() % 0x1e == 0 {
                // seekplayer(n, &dir, &objs[n].yd); then xd = |xd| * dir.
                let (dx, _) = g.seekplayer(n);
                let o = g.o(n);
                o.yd = 0;
                o.xd = o.xd.wrapping_abs().wrapping_mul(dx);
            }
            let xd = g.objs[n as usize].xd;
            if g.crawl(n, xd.into(), 0) {
                g.snd_play(1, 0x11);
            } else {
                g.o(n).xd = xd.wrapping_neg();
            }
            1
        }
        _ => msg,
    }
}

/// `msg_fireball`.
pub fn msg_fireball(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = table(g, FIREBALL) + i32::from(o.counter / 2);
            let (x, y) = (o.x, o.y);
            g.drawshape(sh, x.into(), y.into());
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
                g.explode2(0);
            }
            1
        }
        2 => {
            if g.onscreen(n) {
                let o = g.o(n);
                o.counter = o.counter.wrapping_add(1);
                if o.counter > 7 {
                    o.counter = 0;
                }
                let (x, y) = (add(o.x, o.xd), add(o.y, o.yd));
                if g.justmove(n, x, y) {
                    return 1;
                }
            }
            g.killobj(n);
            1
        }
        _ => msg,
    }
}

/// `msg_cloud`.
pub fn msg_cloud(g: &mut Game, n: i16, msg: i16, _z: i16) -> i16 {
    match msg {
        0 => {
            let (x, y) = (g.objs[n as usize].x, g.objs[n as usize].y);
            g.drawshape(0xe0a, x.into(), y.into());
            0
        }
        2 => {
            let o = g.o(n);
            o.counter = o.counter.wrapping_add(1) & 0xf;
            if o.counter & 1 == 0 {
                return 0;
            }
            let (x, y) = (add(o.x, o.xd), i32::from(o.y));
            if !g.justmove(n, x, y) {
                let o = g.o(n);
                o.xd = o.xd.wrapping_neg();
            }
            1
        }
        _ => msg,
    }
}

/// Shared update of `msg_text6`/`msg_text8`: count down and die at 0.
fn text_update(g: &mut Game, n: i16) -> i16 {
    let o = g.o(n);
    if o.counter > 0 {
        o.counter -= 1;
        if o.counter <= 0 {
            g.killobj(n);
            return 1;
        }
    }
    0
}

/// `msg_text6`.
pub fn msg_text6(g: &mut Game, n: i16, msg: i16, _z: i16) -> i16 {
    match msg {
        0 => {
            draw_text(g, n, 1, 2);
            0
        }
        2 => text_update(g, n),
        _ => msg,
    }
}

/// `msg_score`.
pub fn msg_score(g: &mut Game, n: i16, msg: i16, _z: i16) -> i16 {
    match msg {
        0 => {
            // fontcolor(gamevp, (counter & 3) + 1, -1), then drawshape(char + 0x3d0) per digit of itoa(state).
            let o = &g.objs[n as usize];
            let (x, y, fg) = (o.x, o.y, (o.counter & 3) + 1);
            let digits = o.state.to_string().into_bytes();
            for (i, c) in digits.iter().enumerate() {
                let sh = (i32::from(*c as i8) + 0x3d0) as u16;
                g.draws.push(Draw::Glyph { sh, x: x.wrapping_add((i as i16) * 4), y, fg });
            }
            0
        }
        2 => {
            let old = g.objs[n as usize].counter;
            g.o(n).counter = old.wrapping_sub(1);
            if old >= 1 && g.onscreen(n) {
                let o = g.o(n);
                o.x = o.x.wrapping_add(o.xd);
                o.y = o.y.wrapping_add(o.yd);
                o.yd = o.yd.wrapping_sub(1);
                1
            } else {
                g.killobj(n);
                1
            }
        }
        _ => msg,
    }
}

/// `msg_text8`.
pub fn msg_text8(g: &mut Game, n: i16, msg: i16, _z: i16) -> i16 {
    match msg {
        0 => {
            draw_text(g, n, 0, 1);
            0
        }
        2 => text_update(g, n),
        _ => msg,
    }
}

/// `msg_frog` (also BUNNY).
pub fn msg_frog(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let mut sh = table(g, o.kind) + i32::from(o.xd < 0) * 3;
            if o.state == 1 {
                sh += i32::from(o.yd > 0) * 2 + i32::from(o.yd < 1);
            }
            let (x, y) = (o.x, o.y);
            g.drawshape(sh, x.into(), y.into());
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
            }
            1
        }
        2 => {
            if g.objs[n as usize].state == 0 {
                let o = g.o(n);
                o.counter = o.counter.wrapping_add(1);
                if o.counter <= 0x10 {
                    return 0;
                }
                o.state = 1;
                let (dx, _) = g.seekplayer(n);
                let o = g.o(n);
                o.xd = dx.wrapping_shl(2);
                o.yd = -10;
                return 1;
            }
            let o = g.o(n);
            o.yd = o.yd.wrapping_add(1);
            // DOS caps at 12 by resetting to 10.
            if o.yd > 0xc {
                o.yd = 10;
            }
            let nx = o.x.wrapping_add(o.xd);
            let ny = o.y.wrapping_add(o.yd);
            let r = g.trymove(n, nx.into(), ny.into());
            if r & 3 == 0 {
                if g.objs[n as usize].yd < 0 {
                    g.o(n).yd = 0;
                } else {
                    let yl = g.objs[n as usize].yl as u16;
                    let ly = ((ny as u16 & 0xfff0).wrapping_add(0x10)).wrapping_sub(yl) as i16;
                    g.trymove(n, nx.into(), ly.into());
                    let (dx, _) = g.seekplayer(n);
                    let o = g.o(n);
                    o.xd = dx;
                    o.state = 0;
                    o.counter = 0;
                    g.snd_play(1, 0x12);
                }
            }
            1
        }
        _ => msg,
    }
}

/// `msg_door`: opened by trigger message 3 with a key (or a gem on map gates).
pub fn msg_door(g: &mut Game, n: i16, msg: i16, _z: i16) -> i16 {
    let ep1 = g.episode == Episode::One;
    let (ox, oy) = (g.objs[n as usize].x, g.objs[n as usize].y);
    let x = i32::from(ox / 0x10);
    let y = i32::from(oy / 0x10);
    match msg {
        0 => {
            let st = g.objs[n as usize].state;
            if st == 0 {
                return 0;
            }
            g.drawcell(x, y);
            g.drawcell(x, y + 1);
            let (top, bot) = (g.info[0xa1].sh, g.info[0xa2].sh);
            g.drawshape(top.into(), ox.into(), oy.wrapping_sub(st).into());
            g.drawshape(bot.into(), ox.into(), oy.wrapping_add(st).wrapping_add(0x10).into());
            g.drawcell(x, y - 1);
            g.drawcell(x, y + 2);
            0
        }
        2 => {
            let o = g.o(n);
            if o.state == 0 {
                return 0;
            }
            o.state = o.state.wrapping_add(1);
            if o.state > 0x10 {
                g.killobj(n);
            }
            1
        }
        3 => {
            if g.objs[n as usize].state != 0 {
                return 0;
            }
            if g.bd(x, y) & 0x3fff == 0xbe {
                if !g.takeinv(3) {
                    if !g.first[FIRST_NOGEM] {
                        g.putbotmsg(b"YOU NEED A GEM TO PASS", 1);
                        g.first[FIRST_NOGEM] = true;
                    }
                    return 0;
                }
                g.snd_play(3, 0x24);
                hint(g, FIRST_OPENMAPDOOR, b"THE GATE OPENS", 1);
                let (xd, yd) = (i32::from(g.objs[n as usize].xd), i32::from(g.objs[n as usize].yd));
                let v = g.bd(xd + x, yd + y) & 0x3fff;
                if ep1 {
                    g.setboard(x, y, v);
                } else {
                    bdset(g, x, y, v | 0xc000);
                }
                g.killobj(n);
                return 0;
            }
            if !g.takeinv(1) {
                hint(g, FIRST_NOKEY, b"THE DOOR IS LOCKED", 2);
                return 0;
            }
            hint(g, FIRST_OPENDOOR, b"THE DOOR OPENS", 1);
            g.snd_play(3, 0xc);
            g.o(n).state = 1;
            for i in 0..2 {
                let v = g.bd(x - 1, y + i) & 0x3fff;
                if ep1 {
                    g.setboard(x, y + i, v);
                } else {
                    bdset(g, x, y + i, v | 0xc000);
                }
            }
            0
        }
        _ => msg,
    }
}

/// `msg_falldoor`: drops on trigger message 3, carrying the cell above it.
pub fn msg_falldoor(g: &mut Game, n: i16, msg: i16, _z: i16) -> i16 {
    let ep1 = g.episode == Episode::One;
    match msg {
        0 => {
            let (x, y) = (g.objs[n as usize].x, g.objs[n as usize].y);
            g.drawshape(0xe10, x.into(), y.into());
            0
        }
        2 => {
            if g.objs[n as usize].state == 0 {
                return 0;
            }
            let (x, y) = (g.objs[n as usize].x, g.objs[n as usize].y);
            let moved = g.justmove(n, x.into(), add(y, 4));
            let o = &g.objs[n as usize];
            let (oy, cx, cy, v) = (o.y, i32::from(o.x / 0x10), i32::from(o.y / 0x10), o.counter as u16);
            if !moved {
                g.snd_play(3, 0xe);
                if ep1 {
                    g.setboard(cx, cy, v);
                } else {
                    bdset(g, cx, cy, v | 0xc000);
                }
                g.killobj(n);
            } else if oy & 0xf == 0 {
                if ep1 {
                    g.setboard(cx, cy - 1, v);
                } else {
                    bdset(g, cx, cy - 1, v | 0xc000);
                }
            }
            1
        }
        3 => {
            let o = &g.objs[n as usize];
            let v = g.bd(i32::from(o.x >> 4), i32::from(o.y >> 4) - 1) & 0x3fff;
            let o = g.o(n);
            o.state = 1;
            o.counter = v as i16;
            g.snd_play(3, 0xd);
            0
        }
        _ => msg,
    }
}

/// `msg_token`: inventory pickup, or a player transform for `inv_xfm` items.
pub fn msg_token(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    let ep1 = g.episode == Episode::One;
    let item = g.objs[n as usize].counter;
    let idx = item as usize;
    match msg {
        0 => {
            let shp = INV_SHAPE.get(idx).copied().unwrap_or(0);
            let (x, y) = (g.objs[n as usize].x, g.objs[n as usize].y);
            g.drawshape(i32::from(shp) + 0xe00, x.into(), y.into());
            0
        }
        1 => {
            if z == 0 {
                let xfm = if ep1 { INV_XFM_EP1 } else { INV_XFM_EP23 };
                if xfm.get(idx).copied().unwrap_or(0) == 0 {
                    if let Some(f) = g.inv_first.get_mut(idx) {
                        if *f != 0 {
                            *f = f.wrapping_sub(1);
                            let text = match g.episode {
                                Episode::One => INV_GETMSG_EP1[idx],
                                Episode::Two => INV_GETMSG_EP2[idx],
                                Episode::Three => INV_GETMSG_EP3[idx],
                            };
                            g.putbotmsg(text, 7);
                        }
                    }
                    g.snd_play(3, 0x19);
                    // Ep1: only one item 6 can be held; a second stays in the level.
                    if !ep1 || item != 6 || g.invcount(6) == 0 {
                        g.addinv(item);
                        g.killobj(n);
                    }
                } else {
                    crate::player::playerxfm(g, item as u8);
                }
                g.statmodflg |= 0xc000;
            } else if ep1 && matches!(g.objs[z as usize].kind, kinds::ROMAN | kinds::DEMON) {
                // Ep1: a roman or demon touching a token is pacified (info1 = 1).
                g.killobj(n);
                g.o(z).info1 = 1;
            }
            1
        }
        2 => {
            if ep1 && item == 6 {
                let (x, y) = (g.objs[n as usize].x, g.objs[n as usize].y);
                g.trymove(n, x.into(), add(y, 1));
                1
            } else {
                0
            }
        }
        _ => msg,
    }
}

/// `msg_fire`.
pub fn msg_fire(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = table(g, FIRE) + i32::from(o.counter / 2) + i32::from(o.yd > 0) * 6;
            let (x, y) = (o.x, o.y);
            g.drawshape(sh, x.into(), y.into());
            0
        }
        1 => {
            if z == 0 && g.objs[n as usize].state != 1 {
                g.p_ouch(2, 0);
                g.explode2(0);
                g.o(n).state = 1;
            }
            1
        }
        2 => {
            let o = g.o(n);
            o.counter = o.counter.wrapping_add(1);
            let c = o.counter;
            if !(0..=0xb).contains(&c) {
                g.killobj(n);
            }
            i16::from(c & 1 == 0)
        }
        _ => msg,
    }
}

/// `msg_switch`: UP/DOWN toggles; sends 5 (off), 4 (on), or 3 (toggle) when `xd == 1`.
pub fn msg_switch(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = table(g, SWITCH) + i32::from(o.state);
            let (x, y) = (o.x, o.y);
            g.drawshape(sh, x.into(), y.into());
            0
        }
        1 => {
            if z != 0 {
                return 1;
            }
            let dy1 = g.inp.dy1;
            if dy1 != 0 {
                g.objs[0].yd = 0;
            }
            hint(g, FIRST_SWITCH, b"Press UP/DOWN to toggle switch", 2);
            let (st, xd, ctr) = (g.objs[n as usize].state, g.objs[n as usize].xd, g.objs[n as usize].counter);
            if dy1 < 0 && st == 1 {
                g.o(n).state = 0;
                g.snd_play(2, 0x17);
                g.sendtrig(ctr, if xd == 1 { 3 } else { 5 }, n);
            } else if dy1 > 0 && st == 0 {
                g.o(n).state = 1;
                g.snd_play(2, 0x18);
                g.sendtrig(ctr, if xd == 1 { 3 } else { 4 }, n);
            }
            1
        }
        2 => 0,
        _ => msg,
    }
}

/// `msg_gem`.
pub fn msg_gem(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = table(g, GEM) + i32::from(o.counter / 2) + 4;
            let (x, y) = (o.x, o.y);
            g.drawshape(sh, x.into(), y.into());
            0
        }
        1 => {
            if z == 0 {
                hint(g, FIRST_TOUCHGEM, b"USE GEMS TO OPEN DOORS ON THE MAP", 2);
                g.addinv(3);
                g.snd_play(3, 0x10);
                let s = g.kinds[GEM as usize].score;
                let (x, y) = (g.objs[n as usize].x, g.objs[n as usize].y);
                g.addscore(s, x.into(), y.into());
                g.killobj(n);
            }
            1
        }
        2 => {
            let o = g.o(n);
            o.counter = o.counter.wrapping_add(1) & 7;
            i16::from(o.counter & 1 == 0)
        }
        _ => msg,
    }
}

/// `msg_boulder`.
pub fn msg_boulder(g: &mut Game, n: i16, msg: i16, z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let (sh, x, y) = (i32::from(o.counter) + 0xe18, o.x, o.y);
            g.drawshape(sh, x.into(), y.into());
            0
        }
        1 => {
            if z == 0 {
                g.hitplayer(n);
            }
            1
        }
        2 => {
            let (x, y) = (g.objs[n as usize].x, g.objs[n as usize].y);
            if g.cando(n, x.into(), add(y, 1), 3) == 3 {
                let o = g.o(n);
                o.yd = o.yd.wrapping_add(2);
                if o.yd > 0xc {
                    o.yd = 0xc;
                }
                let (nx, ny) = (add(o.x, o.xd), add(o.y, o.yd));
                if g.trymove(n, nx, ny) != 1 {
                    let o = &g.objs[n as usize];
                    let land = (o.y.wrapping_add(o.yd) as u16).wrapping_sub(1) & 0xfff0;
                    let ly = land.wrapping_add((0x10 - g.kinds[BOULDER as usize].yl) as u16) as i16;
                    let ox = o.x;
                    g.trymove(n, ox.into(), ly.into());
                    g.o(n).xd = 0;
                }
            } else {
                if g.objs[n as usize].yd != 0 {
                    g.snd_play(2, 0x2d);
                }
                g.o(n).yd = 0;
                if g.objs[n as usize].xd == 0 {
                    seek_into(g, n);
                    let o = g.o(n);
                    o.xd = o.xd.wrapping_shl(2);
                }
                let o = g.o(n);
                let step: i16 = if o.xd < 1 { -1 } else { 1 };
                o.counter = o.counter.wrapping_add(step) & 3;
                o.yd = 0;
                let (nx, ny) = (add(o.x, o.xd), i32::from(o.y));
                if g.trymove(n, nx, ny) != 1 {
                    let o = g.o(n);
                    o.xd = o.xd.wrapping_neg();
                }
            }
            1
        }
        _ => msg,
    }
}

/// `msg_expl1`: debris particle (`state` = frame set by `explode1`).
pub fn msg_expl1(g: &mut Game, n: i16, msg: i16, _z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let sh = table(g, EXPL1) + i32::from(o.state) + 0xc + i32::from(o.counter / 8) * -3;
            let (x, y) = (o.x, o.y);
            g.drawshape(sh, x.into(), y.into());
            0
        }
        2 => {
            let o = g.o(n);
            o.counter = o.counter.wrapping_add(1);
            if o.counter < 0x28 && g.onscreen(n) {
                let o = g.o(n);
                o.yd = o.yd.wrapping_add(1);
                if o.yd > 0xc {
                    o.yd = 0xc;
                }
                let (x, y) = (add(o.x, o.xd), add(o.y, o.yd));
                g.moveobj(n, x, y);
            } else {
                g.killobj(n);
            }
            1
        }
        _ => msg,
    }
}

/// `msg_expl2`: puff of smoke.
pub fn msg_expl2(g: &mut Game, n: i16, msg: i16, _z: i16) -> i16 {
    match msg {
        0 => {
            let o = &g.objs[n as usize];
            let f = usize::try_from(o.counter).ok().and_then(|i| EXPL2_FRAMES.get(i)).copied().unwrap_or(0);
            let sh = i32::from(f) + table(g, EXPL2);
            let (x, y) = (o.x, o.y);
            g.drawshape(sh, x.into(), y.into());
            0
        }
        2 => {
            let o = g.o(n);
            o.counter = o.counter.wrapping_add(1);
            if o.counter > 8 || !g.onscreen(n) {
                g.killobj(n);
            }
            1
        }
        _ => msg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Info, Obj, F_NOSTAIR, F_PASS};

    fn game(ep: Episode) -> Game {
        let info = (0..0x2000)
            .map(|_| Info { sh: 0, flags: F_PASS | F_NOSTAIR, name: String::new() })
            .collect();
        let mut g = Game::new(ep, info);
        g.numobjs = 1;
        g.objs[0] = Obj { kind: kinds::PLAYER, x: 400, y: 100, xl: 16, yl: 32, ..Obj::default() };
        g
    }

    fn put(g: &mut Game, kind: u8, x: i16, y: i16) -> i16 {
        g.addobj(kind, x.into(), y.into())
    }

    /// CGA fontcolor ignores the sign colour: transparent signs print magenta (EGA 9), others grey (EGA 12) on colour 0.
    #[test]
    fn cga_signs_ignore_their_colour() {
        let mut g = game(Episode::One);
        let a = put(&mut g, kinds::TEXT6, 32, 32);
        let b = put(&mut g, kinds::TEXT6, 32, 64);
        (g.o(a).xd, g.o(a).yd) = (5, -1);
        (g.o(b).xd, g.o(b).yd) = (2, 3);
        let colours = |g: &mut Game| {
            g.draws.clear();
            msg_text6(g, a, 0, 0);
            msg_text6(g, b, 0, 0);
            g.draws.iter().map(|d| match d { Draw::Text { fg, bg, .. } => (*fg, *bg), _ => panic!() }).collect::<Vec<_>>()
        };
        assert_eq!(colours(&mut g), [(5, -1), (2, 3)]);
        g.cga = true;
        assert_eq!(colours(&mut g), [(1, -1), (4, 0)]);
    }

    #[test]
    fn boulder_fall_speed_caps_at_12() {
        let mut g = game(Episode::One);
        let b = put(&mut g, BOULDER, 32, 0);
        g.o(b).xd = 0;
        g.o(b).yd = 11;
        msg_boulder(&mut g, b, 2, 0);
        assert_eq!(g.objs[b as usize].yd, 12);
        assert_eq!(g.objs[b as usize].y, 12);
    }

    #[test]
    fn frog_fall_speed_resets_to_10_past_12() {
        let mut g = game(Episode::One);
        let f = put(&mut g, kinds::FROG, 32, 0);
        g.o(f).state = 1;
        g.o(f).yd = 12;
        msg_frog(&mut g, f, 2, 0);
        assert_eq!(g.objs[f as usize].yd, 10);
    }

    #[test]
    fn key_anim_wraps_at_8_and_redraws_on_even() {
        let mut g = game(Episode::One);
        let k = put(&mut g, kinds::KEY, 32, 32);
        g.o(k).counter = 7;
        assert_eq!(msg_key(&mut g, k, 2, 0), 1);
        assert_eq!(g.objs[k as usize].counter, 0);
        assert_eq!(msg_key(&mut g, k, 2, 0), 0);
    }

    #[test]
    fn key_pickup_adds_item_1_and_hint_once() {
        let mut g = game(Episode::One);
        let k = put(&mut g, kinds::KEY, 32, 32);
        msg_key(&mut g, k, 1, 0);
        assert_eq!(g.invcount(1), 1);
        assert_eq!(g.objs[k as usize].kind, kinds::KILLME);
        assert_eq!(g.botmsg, b"YOU FOUND A KEY!");
        assert!(g.first[FIRST_KEY]);
    }

    #[test]
    fn switch_down_with_xd_1_sends_3_and_opens_door_with_key() {
        let mut g = game(Episode::One);
        let d = put(&mut g, kinds::DOOR, 64, 64);
        g.o(d).counter = 7;
        let s = put(&mut g, SWITCH, 32, 32);
        g.o(s).counter = 7;
        g.o(s).xd = 1;
        g.setboard(3, 4, 0x55);
        g.setboard(3, 5, 0x56);
        g.addinv(1);
        g.inp.dy1 = 1;
        msg_switch(&mut g, s, 1, 0);
        assert_eq!(g.objs[s as usize].state, 1);
        assert_eq!(g.objs[d as usize].state, 1);
        assert_eq!(g.invcount(1), 0);
        // Ep1 copies the left-hand cells via setboard, without redraw bits.
        assert_eq!(g.bd(4, 4), 0x55);
        assert_eq!(g.bd(4, 5), 0x56);
    }

    #[test]
    fn door_ep2_sets_redraw_bits() {
        let mut g = game(Episode::Two);
        let d = put(&mut g, kinds::DOOR, 64, 64);
        g.setboard(3, 4, 0x55);
        g.addinv(1);
        msg_door(&mut g, d, 3, 0);
        assert_eq!(g.bd(4, 4), 0x55 | 0xc000);
    }

    #[test]
    fn door_without_key_stays_shut() {
        let mut g = game(Episode::One);
        let d = put(&mut g, kinds::DOOR, 64, 64);
        msg_door(&mut g, d, 3, 0);
        assert_eq!(g.objs[d as usize].state, 0);
        assert_eq!(g.botmsg, b"THE DOOR IS LOCKED");
    }

    #[test]
    fn switch_up_without_xd_sends_5() {
        let mut g = game(Episode::One);
        let p = put(&mut g, kinds::FALLDOOR, 64, 64);
        g.o(p).counter = 9;
        let s = put(&mut g, SWITCH, 32, 32);
        g.o(s).counter = 9;
        g.o(s).state = 1;
        g.inp.dy1 = -1;
        msg_switch(&mut g, s, 1, 0);
        assert_eq!(g.objs[s as usize].state, 0);
        // FALLDOOR ignores 5; only 3 starts it falling.
        assert_eq!(g.objs[p as usize].state, 0);
    }

    #[test]
    fn ep1_token_6_not_taken_twice() {
        let mut g = game(Episode::One);
        g.addinv(6);
        let t = put(&mut g, kinds::TOKEN, 32, 32);
        g.o(t).counter = 6;
        msg_token(&mut g, t, 1, 0);
        assert_eq!(g.invcount(6), 1);
        assert_eq!(g.objs[t as usize].kind, kinds::TOKEN);
    }

    #[test]
    fn token_pickup_adds_counter_item() {
        let mut g = game(Episode::Three);
        let t = put(&mut g, kinds::TOKEN, 32, 32);
        g.o(t).counter = 3;
        msg_token(&mut g, t, 1, 0);
        assert_eq!(g.invcount(3), 1);
        assert_eq!(g.objs[t as usize].kind, kinds::KILLME);
        assert_eq!(g.statmodflg & 0xc000, 0xc000);
    }

    #[test]
    fn ep1_roman_touching_token_is_pacified() {
        let mut g = game(Episode::One);
        let t = put(&mut g, kinds::TOKEN, 32, 32);
        let r = put(&mut g, ROMAN, 32, 32);
        msg_token(&mut g, t, 1, r);
        assert_eq!(g.objs[r as usize].info1, 1);
        assert_eq!(g.objs[t as usize].kind, kinds::KILLME);
    }

    #[test]
    fn fire_burns_once_for_2() {
        let mut g = game(Episode::One);
        g.pl.health = 6;
        let f = put(&mut g, FIRE, 32, 32);
        msg_fire(&mut g, f, 1, 0);
        msg_fire(&mut g, f, 1, 0);
        assert_eq!(g.pl.health, 4);
    }

    #[test]
    fn falldoor_takes_cell_above_on_trigger() {
        let mut g = game(Episode::One);
        let f = put(&mut g, kinds::FALLDOOR, 32, 32);
        g.setboard(2, 1, 0x4077);
        msg_falldoor(&mut g, f, 3, 0);
        assert_eq!(g.objs[f as usize].state, 1);
        assert_eq!(g.objs[f as usize].counter, 0x77);
    }

    #[test]
    fn score_floats_up_and_dies_after_counter() {
        let mut g = game(Episode::One);
        let s = put(&mut g, kinds::SCORE, 100, 100);
        g.o(s).counter = 1;
        g.o(s).yd = 3;
        assert_eq!(msg_score(&mut g, s, 2, 0), 1);
        assert_eq!(g.objs[s as usize].y, 103);
        assert_eq!(g.objs[s as usize].yd, 2);
        msg_score(&mut g, s, 2, 0);
        assert_eq!(g.objs[s as usize].kind, kinds::KILLME);
    }
}
