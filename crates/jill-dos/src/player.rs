//! Player module (DOS JPLAYER): Jill, `calc_scroll`, and her transformed forms.

use crate::{kinds, Draw, Episode, Game};

/// Climb frames by substate (SCOPY at DS:1386).
const CLIMB_SH: [i16; 7] = [24, 24, 25, 26, 26, 25, 25];
/// Climb-up step by substate (DS:138d).
const CLIMB_UP: [i16; 7] = [4, 0, 0, 6, 4, 4, 0];
/// Death-by-fall frames by statecount (DS:1394).
const DIE_SH: [i16; 21] = [72, 73, 72, 73, 72, 72, 73, 72, 73, 73, 72, 72, 72, 73, 73, 73, 74, 74, 74, 74, 74];
/// `fidgetseq[fidgetnum][step]`.
const FIDGETSEQ: [[i16; 4]; 4] = [[19, 19, 19, 19], [19, 16, 18, 16], [19, 16, 18, 16], [18, 18, 18, 18]];
/// `fidgetmsg[]`.
const FIDGETMSG: [&[u8]; 4] =
    [b"Look, an airplane!", b"Are you just gonna sit there?", b"Have you seen Jill anywhere?", b"Hey,  your shoes are untied."];
/// Fish swim frames (DS:13a9).
const FISH_SH: [i16; 4] = [0, 1, 2, 1];
/// Bird flap frames (DS:13b1).
const BIRD_SH: [i16; 6] = [0, 1, 2, 3, 2, 1];

/// `kindtable[k] << 8`.
fn ksh(g: &Game, k: u8) -> i16 {
    (g.kinds[k as usize].table as i16) << 8
}

/// Sign of `v` (C `(v > 0) - (v < 0)`).
fn sgn(v: i16) -> i16 {
    (v > 0) as i16 - (v < 0) as i16
}

impl Game {
    /// `calc_scroll(dy)`: fixed 8px horizontal steps; vertical follows the player within a band.
    pub fn calc_scroll(&mut self, dy: i16) {
        let step = if self.objs[0].xl == 4 { 4 } else { 8 };
        let (x0, y0) = (self.vp.x0, self.vp.y0);
        let (px, py) = (self.objs[0].x, self.objs[0].y);
        if px < x0 + 0x58 {
            if x0 > 7 {
                self.scrollxd = -step;
            }
        } else if x0 + self.scrnxs * 0x10 - 0x68 < px && x0 < (0x7f - self.scrnxs) * 0x10 {
            self.scrollxd = step;
        }
        let ymax = (0x41 - self.scrnys) * 0x10;
        let lo = (py - self.scrnys * 0x10 + 0x60).clamp(i16::MIN, ymax).max(0);
        let hi = (py - 0x20).clamp(i16::MIN, ymax).max(0);
        let want = y0 + dy;
        if want < lo || hi < want {
            if hi < y0 {
                self.scrollyd = hi - y0;
            } else if y0 < lo {
                self.scrollyd = lo - y0;
            }
        } else {
            self.scrollyd = dy;
        }
    }
}

/// `msg_player`: Jill's draw (msg 0) and update (msg 2).
pub fn msg_player(g: &mut Game, n: i16, msg: i16, _z: i16) -> i16 {
    let u = n as usize;
    if msg == 0 {
        return player_draw(g, n);
    }
    if msg != 2 {
        return 0;
    }
    let (dx1, dy1) = (g.inp.dx1, g.inp.dy1);
    let mut redraw = 0i16;
    let mut scroll = 0i16;
    match g.objs[u].state {
        0 => 'st: {
            let (x, y) = (g.objs[u].x, g.objs[u].y);
            if g.cando(n, x.into(), y.into(), 1) == 0 {
                g.objs[u].substate = -1;
                g.objs[u].info1 = 0;
            }
            let yd = g.objs[u].yd;
            if yd != 0 {
                g.objs[u].yd = yd - sgn(yd);
                redraw = 1;
            }
            let o = &g.objs[u];
            if o.statecount < 0 {
                redraw = 1;
                if o.statecount == -1 {
                    g.objs[u].statecount = 3;
                }
            } else if o.xd == 0 {
                if dx1 != 0 {
                    // Starting to walk skips the rest of the standing update this tick.
                    let o = &mut g.objs[u];
                    o.substate = 7;
                    o.xd = dx1;
                    o.statecount = 0;
                    redraw = 1;
                    break 'st;
                }
                let sc = o.statecount;
                if sc >= 0x12d {
                    g.objs[u].info1 = 0;
                    g.objs[u].statecount = 0x14;
                    redraw = 1;
                } else if sc > 0x10b || sc == 3 {
                    redraw = 1;
                } else if sc == 0x102 {
                    g.fidgetnum = g.rand() % 4;
                    g.putbotmsg(FIDGETMSG[g.fidgetnum as usize], 2);
                    g.bottime = 0x19;
                }
                let o = &g.objs[u];
                if g.cando(n, o.x.into(), ((o.y as u16 & 0xfff0) as i16 + 0x10).into(), 3) == 3 {
                    redraw = 1;
                    let o = &mut g.objs[u];
                    o.state = 2;
                    o.yd = 0;
                    o.substate = 2;
                }
            } else if dx1 == 0 {
                if o.statecount > 1 && o.substate != 0 {
                    redraw = 1;
                    let o = &mut g.objs[u];
                    o.xd = 0;
                    o.substate = 0;
                    o.statecount = 0;
                }
            } else {
                redraw = 1;
                if o.xd == dx1 {
                    let (x, y) = (o.x, o.y);
                    if g.cando(n, (x + dx1 * 8).into(), y.into(), 1) != 0 {
                        g.objs[u].x = x + dx1 * 8;
                        g.objs[u].yd = 0;
                    }
                    g.objs[u].substate = (g.objs[u].substate + 1) & 7;
                    g.objs[0].statecount = 0;
                } else {
                    let o = &mut g.objs[u];
                    o.info1 = o.xd;
                    o.xd = 0;
                    o.statecount = 4;
                }
            }
            let o = &g.objs[u];
            if g.cando(n, o.x.into(), ((o.y as u16 & 0xfff0) as i16 + 0x10).into(), 3) == 3 {
                redraw = 1;
                let o = &mut g.objs[u];
                o.state = 2;
                o.yd = 0;
                o.substate = 0;
            }
            if g.inp.key == 0x20 && g.invcount(6) != 0 {
                let (x, y, f) = (g.objs[0].x, g.objs[0].y, g.objs[0].info1);
                g.addobj(kinds::TOKEN, (f * 0x10 + x).into(), (y + 0x10).into());
                let k = g.numobjs - 1;
                g.objs[k as usize].counter = 6;
                let (kx, ky) = (g.objs[k as usize].x, g.objs[k as usize].y);
                if g.trymove(k, kx.into(), ky.into()) == 0 {
                    g.killobj(k);
                } else {
                    for i in 0..g.numobjs - 1 {
                        if g.objs[i as usize].kind == kinds::TOKEN && g.objs[i as usize].counter == 6 {
                            g.killobj(i);
                        }
                    }
                }
            }
            if !g.inp.fire1 {
                if dy1 != 0 {
                    let (x, y) = (g.objs[u].x, g.objs[u].y);
                    let ny = y + dy1 * 4;
                    if x & 0xf == 0 && g.cando(n, x.into(), ny.into(), 1) != 0 && g.cando(n, x.into(), ny.into(), 4) == 0 {
                        redraw = 1;
                        g.moveobj(n, x.into(), ny.into());
                        g.objs[u].state = 3;
                        g.objs[u].substate = 3;
                    }
                    let o = &mut g.objs[u];
                    if o.state == 0 && o.xd == 0 {
                        o.yd = (o.yd + dy1 * 2).clamp(-3, 3);
                        o.xd = 0;
                        o.info1 = 0;
                        o.statecount = 3;
                        if o.yd >= 2 {
                            scroll = 2;
                        } else if o.yd < -1 {
                            scroll = -2;
                        }
                    }
                }
            } else {
                g.fire1off = true;
                let hi = g.invcount(9);
                let o = &mut g.objs[u];
                o.state = 2;
                o.yd = -(hi * 4 + 0x10);
                o.substate = 0;
                o.xd = dx1;
                redraw = 1;
                g.snd_play(1, 1);
            }
        }
        2 => {
            redraw = 1;
            g.objs[u].counter = 0;
            let (x, y) = (g.objs[u].x, g.objs[u].y);
            if x & 0xf == 0 && g.cando(n, x.into(), y.into(), 4) == 0 {
                g.objs[u].state = 3;
                g.objs[u].substate = 6;
            } else {
                g.objs[u].substate += 1;
                if g.objs[u].substate > 2 {
                    let o = &mut g.objs[u];
                    o.yd = (o.yd + 2).min(0x10);
                    if dx1 != 0 {
                        o.substate = 2;
                        o.xd = dx1;
                    }
                    if o.substate > 8 {
                        o.xd = 0;
                    }
                    let (yd, nx) = (o.yd, (o.x + dx1 * 8) as i32);
                    if !g.trymovey(n, nx, (y + yd).into()) {
                        if yd < 0 {
                            let t = ((y as u16).wrapping_sub(1) & 0xfff0) as i16;
                            if y == t || !g.trymovey(n, nx, t.into()) {
                                g.objs[u].yd = 0;
                            }
                        } else {
                            let land = y & 0xf == 0 || !g.trymovey(n, nx, ((y as u16 & 0xfff0) as i16 + 0x10).into());
                            if land {
                                let o = &mut g.objs[u];
                                o.state = 0;
                                o.counter = 6;
                                o.statecount = if o.yd < 0x10 { -4 } else { -7 } + (dx1 != 0) as i16;
                                o.xd = 0;
                                o.yd = 0;
                                g.snd_play(1, 2);
                            }
                        }
                    }
                }
            }
        }
        3 => {
            if dx1 == 0 {
                g.objs[u].xd = 0;
                if g.objs[u].substate == 6 {
                    g.objs[u].substate = 0;
                }
                if dy1 != 0 {
                    let (x, y, ss) = (g.objs[u].x, g.objs[u].y, g.objs[u].substate);
                    let mut ny = if dy1 < 0 { y - CLIMB_UP.get(ss as usize).copied().unwrap_or(0) } else { y + 4 };
                    if g.cando(n, x.into(), ny.into(), 1) == 0 {
                        ny = if dy1 < 1 { ((y as u16).wrapping_sub(1) & 0xfff0) as i16 } else { (y as u16 & 0xfff0) as i16 + 0x10 };
                        if g.cando(n, x.into(), ny.into(), 1) == 0 {
                            ny = 0;
                        }
                    }
                    if ny != 0 {
                        if dy1 < 0 {
                            g.objs[u].substate += dy1;
                            if g.objs[u].substate > 5 {
                                g.objs[u].substate = 0;
                            }
                        } else {
                            g.objs[u].substate = 2;
                        }
                        redraw = 1;
                        g.moveobj(n, x.into(), ny.into());
                        let y = g.objs[u].y;
                        if g.cando(n, x.into(), y.into(), 4) != 0 {
                            let o = &mut g.objs[u];
                            o.state = 0;
                            o.xd = 0;
                            o.info1 = 0;
                        }
                    }
                }
                if g.objs[u].substate < 0 {
                    g.objs[u].substate = 5;
                } else if g.objs[u].substate > 6 {
                    g.objs[u].substate = 6;
                }
            } else {
                let (x, y) = (g.objs[u].x, g.objs[u].y);
                if g.objs[u].substate != 6 && g.cando(n, (x + dx1 * 8).into(), y.into(), 1) != 0 {
                    g.objs[u].counter = 0;
                    redraw = 1;
                    g.moveobj(n, (x + dx1 * 8).into(), y.into());
                    let o = &mut g.objs[u];
                    o.state = 2;
                    o.substate = 2;
                    o.xd = dx1;
                    if g.inp.fire1 {
                        g.fire1off = true;
                        g.objs[u].yd = -12;
                        g.snd_play(1, 1);
                    } else {
                        g.objs[u].yd = -4;
                    }
                }
            }
        }
        4 => {
            redraw = 1;
            let k = g.kinds[kinds::PLAYER as usize];
            let o = &mut g.objs[u];
            o.xl = k.xl;
            o.yl = k.yl;
            if o.statecount > 0x1f {
                o.state = 0;
                o.xd = 0;
                o.info1 = 0;
                o.yd = 0;
            }
        }
        5 => {
            let o = &g.objs[u];
            if o.statecount == 0 && o.substate == 2 {
                let yd = (o.yd + 2).min(0x10);
                g.objs[u].yd = yd;
                let (x, y) = (g.objs[u].x, g.objs[u].y);
                // DOS keeps sinking while justmove succeeds; at the map's bottom moveobj clamps y, so it never lands (softlock).
                if g.justmove(n, x.into(), (y + yd).into()) && (!g.sink_fix || g.objs[u].y == y + yd) {
                    g.objs[u].statecount = -1;
                }
            } else if o.statecount == 1 && o.substate == 2 {
                let (x, y) = (o.x, o.y);
                g.objs[u].xl = 0x20;
                g.objs[u].yl = 0x20;
                g.moveobj(n, x.into(), (y + 0x10).into());
            } else if o.statecount > 0x13 {
                g.pl.health = 6;
                g.p_reenter(true);
            }
            g.objs[u].statecount += 1;
            return 1;
        }
        _ => {}
    }
    if g.objs[u].xd != 0 {
        g.objs[u].info1 = g.objs[u].xd;
    }
    if g.inp.fire2 && g.stinfo(g.objs[u].state) & 1 != 0 {
        g.fire2off = true;
        let f = g.objs[u].info1;
        if f != 0 {
            let blades = g.scrnobjs.iter().filter(|&&i| g.objs[i as usize].kind == kinds::SPINBLAD).count() as i16;
            let (x, y) = (g.objs[u].x, g.objs[u].y);
            if blades < g.invcount(8) {
                g.addobj(kinds::SPINBLAD, (x + f * 0xc + 4).into(), (y + 2).into());
                let k = g.numobjs as usize - 1;
                g.objs[k].xd = f * 6;
                g.snd_play(2, 0x22);
            } else {
                let mut thrown = false;
                if g.takeinv(2) {
                    let k = g.addobj(kinds::KNIFE, (x + f * 0xc + 4).into(), (y + 2).into());
                    if k == 0 {
                        thrown = true;
                    } else {
                        let (kx, ky) = (g.objs[k as usize].x, g.objs[k as usize].y);
                        if g.cando(k, kx.into(), ky.into(), 1) == 1 {
                            let l = g.numobjs as usize - 1;
                            g.objs[l].xd = f << 3;
                            g.objs[l].statecount = 3;
                            g.snd_play(2, 3);
                            thrown = true;
                        } else {
                            g.killobj(k);
                            g.addinv(2);
                        }
                    }
                }
                if !thrown {
                    g.snd_play(2, 8);
                }
            }
        }
    }
    g.objs[u].statecount = g.objs[u].statecount.wrapping_add(1);
    if g.objs[u].counter != 0 {
        redraw = 1;
        g.objs[u].counter -= 1;
    }
    g.touchbkgnd(0);
    g.calc_scroll(scroll);
    redraw
}

/// `msg_player` msg 0: pick Jill's frame from state.
fn player_draw(g: &mut Game, n: i16) -> i16 {
    let o = g.objs[n as usize].clone();
    let mut s = ksh(g, kinds::PLAYER);
    match o.state {
        0 => {
            s += if o.statecount < 0 {
                let mut t = if o.info1 == 0 { 0x3c } else { (if o.info1 > 0 { 8 } else { 0 }) + 0x24 };
                if o.statecount == -4 || o.statecount == -5 {
                    t += 1;
                }
                t
            } else if o.yd < 0 {
                0x13
            } else if o.yd == 3 {
                0x3d
            } else if o.yd < 1 {
                if o.info1 == 0 || (o.xd == 0 && o.statecount > 2) {
                    if o.statecount < 0x14 && o.info1 != 0 {
                        (o.info1 > 0) as i16 + 0x14
                    } else if o.statecount < 0x10d {
                        if o.statecount < 0x97 { 0x10 } else { 0x11 }
                    } else {
                        FIDGETSEQ[(g.fidgetnum & 3) as usize][((o.statecount / 2) & 3) as usize]
                    }
                } else if o.substate == 8 {
                    (o.xd > 0) as i16 + 0x14
                } else {
                    (o.substate & 7) + if o.xd > 0 { 8 } else { 0 }
                }
            } else {
                0x12
            };
        }
        2 => {
            let t = match o.substate {
                0 => 0,
                1 => 1,
                _ if o.yd < 1 => 2,
                _ => 4,
            };
            s += if o.xd == 0 { 0x38 + t } else { 0x20 + t + if o.xd > 0 { 8 } else { 0 } };
        }
        3 => s += CLIMB_SH.get(o.substate as usize).copied().unwrap_or(0),
        4 => {
            s += if o.statecount < 0x10 {
                0x13
            } else if o.statecount < 0x18 {
                0x10
            } else {
                0x12
            };
            let bottom = g.objs[0].y + g.objs[0].yl;
            g.draws.push(Draw::Clipped { sh: s as u16, x: o.x, y: o.y + 0x21 - o.statecount, bottom });
            return 1;
        }
        5 => {
            if o.statecount == 0 {
                g.drawshape((s + 0x42).into(), o.x.into(), o.y.into());
                return 1;
            }
            match o.substate {
                0 => s += o.statecount / 4 + 0x30,
                1 => s += o.statecount / 4 + 0x40,
                2 => {
                    let f = DIE_SH.get(o.statecount as usize).copied().unwrap_or(0);
                    g.drawshape((s + f).into(), o.x.into(), (o.y + 0x10).into());
                    return 1;
                }
                _ => {}
            }
        }
        _ => {}
    }
    g.drawshape(s.into(), o.x.into(), o.y.into());
    if o.counter > 0 {
        g.drawshape((0xe29 - o.counter / 2).into(), o.x.into(), (o.y + 0x1a).into());
    }
    1
}

/// `msg_tiny`: the shrunken player; moves 2px, scrolls in 4px steps.
pub fn msg_tiny(g: &mut Game, n: i16, msg: i16, _z: i16) -> i16 {
    let u = n as usize;
    let step = 1;
    if msg == 0 {
        let o = &g.objs[u];
        let f = if o.xd == 0 {
            (if o.yd < 0 { 6 } else { 4 }) + (o.statecount & 1)
        } else {
            (if o.xd < 0 { 8 } else { 0 }) + (o.statecount & 3)
        };
        let (x, y) = (o.x, o.y);
        g.drawshape(i32::from(f) + 0x1000, x.into(), (y + 2).into());
        return 1;
    }
    if msg != 2 {
        return 1;
    }
    if g.inp.dx1 != 0 || g.inp.dy1 != 0 {
        g.objs[u].statecount = (g.objs[u].statecount + 1) & 3;
        g.objs[u].xd = g.inp.dx1;
        let (dx1, c) = (g.inp.dx1, g.objs[u].counter);
        if dx1 != 0 && c != 0 {
            // DOS edits the global dx1, so later objects this tick see it too.
            if dx1 > 0 && c > 0x10 {
                g.objs[u].counter -= 1;
                g.inp.dx1 = 0;
            } else if dx1 < 0 && c < 0x10 {
                g.objs[u].counter += 1;
                g.inp.dx1 = 0;
            } else if c == 0x10 {
                g.inp.dx1 = (step + 1) * dx1;
                g.objs[u].counter = 0;
            }
        }
        let (dx1, dy1) = (g.inp.dx1, g.inp.dy1);
        g.objs[u].yd = dy1;
        let (x, y) = (g.objs[u].x, g.objs[u].y);
        if g.cando(n, (x + dx1 * 2).into(), (y + dy1 * 2).into(), 0x200) != 0 {
            g.objs[u].x = x + dx1 * 2;
            g.objs[u].y = y + dy1 * 2;
        }
    }
    g.calc_scroll(0);
    if g.scrollxd > 0 {
        g.objs[u].counter = step + 0x10;
    } else if g.scrollxd < 0 {
        g.objs[u].counter = 0x10 - step;
    }
    g.touchbkgnd(0);
    1
}

/// `msg_jillfish`: swims in water, falls out of it; fire2 shoots.
pub fn msg_jillfish(g: &mut Game, n: i16, msg: i16, _z: i16) -> i16 {
    let u = n as usize;
    if msg == 0 {
        let o = &g.objs[u];
        let sh = FISH_SH[(o.counter & 3) as usize] + ksh(g, kinds::JILLFISH) + (o.substate > 0) as i16 * 3;
        let (x, y) = (o.x, o.y);
        g.drawshape(sh.into(), x.into(), y.into());
        return 0;
    }
    if msg != 2 {
        return msg;
    }
    g.objs[u].counter = (g.objs[u].counter + 1) & 3;
    let (x, y) = (g.objs[u].x, g.objs[u].y);
    let wet = g.fishdo(n, x.into(), y.into());
    if g.objs[u].xd != 0 {
        g.objs[u].substate = g.objs[u].xd;
    }
    g.objs[u].xd = g.inp.dx1 << 3;
    if !wet {
        g.objs[u].yd = (g.objs[u].yd + 2).clamp(-0x10, 0x10);
    } else {
        g.objs[u].yd += g.inp.dy1 * 2 + (g.objs[u].yd < 2) as i16;
        if g.rand() % 4 == 0 {
            let (x, y) = (g.objs[u].x, g.objs[u].y);
            g.addobj(kinds::BUBBLE, (x + 6).into(), (y - 2).into());
        }
        g.objs[u].yd = g.objs[u].yd.clamp(-8, 8);
    }
    if g.inp.fire1 && wet {
        g.fire1off = true;
        g.snd_play(1, 0x25);
        g.objs[u].yd = -2;
    }
    if g.inp.fire2 {
        g.fire2off = true;
        g.snd_play(1, 0x26);
        let o = &g.objs[u];
        let (x, y, ss, xd) = (o.x, o.y, o.substate, o.xd);
        g.addobj(kinds::FISHBULLET, (x + (ss < 0) as i16 * 0x20 - 8).into(), y.into());
        let k = g.numobjs as usize - 1;
        g.objs[k].xd = sgn(ss) * 8 + sgn(xd) * 4;
    }
    g.objs[u].yd = g.objs[u].yd.clamp(-8, 8);
    let (x, xd, yd) = (g.objs[u].x, g.objs[u].xd, g.objs[u].yd);
    let y = g.objs[u].y + yd;
    if !g.justmove(n, x.into(), y.into()) && yd != 0 {
        let snap = if yd < 0 { (y as u16).wrapping_add(0x10) & 0xfff0 } else { ((y as u16 & 0xfff0) + 0x10).wrapping_sub(g.objs[u].yl as u16) };
        if !g.justmove(n, x.into(), (snap as i16).into()) {
            g.objs[u].yd = 0;
        }
    }
    let y = g.objs[u].y;
    g.fishdo(n, (x + xd).into(), y.into());
    g.calc_scroll(0);
    1
}

/// `msg_jillspider`: an unfinished form; draws nothing.
pub fn msg_jillspider(_g: &mut Game, _n: i16, msg: i16, _z: i16) -> i16 {
    if msg == 2 { 0 } else { msg }
}

/// `msg_jillfrog`: hops; fire jumps higher.
pub fn msg_jillfrog(g: &mut Game, n: i16, msg: i16, _z: i16) -> i16 {
    let u = n as usize;
    if msg == 0 {
        let o = &g.objs[u];
        let mut sh = if o.info1 < 1 { 3 } else { 0 } + ksh(g, kinds::JILLFROG);
        if o.state == 1 {
            sh += if o.yd < 1 { 0 } else { 2 } + (o.yd < 1) as i16;
        }
        let (x, y) = (o.x, o.y);
        g.drawshape(sh.into(), x.into(), y.into());
        return 0;
    }
    if msg != 2 {
        return msg;
    }
    if g.objs[u].xd != 0 {
        g.objs[u].info1 = g.objs[u].xd;
    }
    g.objs[u].xd = if g.objs[u].x & 7 == 0 && g.objs[u].xd != 0 { g.inp.dx1 << 3 } else { g.inp.dx1 << 2 };
    let (x, y) = (g.objs[u].x, g.objs[u].y);
    if g.cando(n, x.into(), (y + 1).into(), 3) == 3 {
        g.objs[u].yd = (g.objs[u].yd + 1).min(0xc);
    } else if !g.inp.fire1 && !g.inp.fire2 {
        g.objs[u].yd = -8;
        g.snd_play(1, 0x12);
    } else {
        g.objs[u].yd = -12;
        g.snd_play(1, 0x2b);
    }
    let nx = x + g.objs[u].xd;
    let ny = y + g.objs[u].yd;
    if g.trymove(n, nx.into(), ny.into()) & 3 == 0 {
        if g.objs[u].yd >= 0 {
            let snap = ((ny as u16 & 0xfff0) + 0x10).wrapping_sub(g.objs[u].yl as u16) as i16;
            g.trymove(n, nx.into(), snap.into());
            g.objs[u].counter = 0;
        }
        g.objs[u].yd = 0;
    }
    g.calc_scroll(0);
    1
}

/// `msg_jillbird`: flaps up on any button; fire2 also shoots; touching a weapon hurts.
pub fn msg_jillbird(g: &mut Game, n: i16, msg: i16, _z: i16) -> i16 {
    let u = n as usize;
    if msg == 0 {
        let o = &g.objs[u];
        let sh = ksh(g, kinds::PHOENIX) + BIRD_SH.get(o.counter as usize).copied().unwrap_or(0) + if o.substate < 0 { 4 } else { 0 };
        let (x, y) = (o.x, o.y);
        g.drawshape(sh.into(), x.into(), y.into());
        return 0;
    }
    if msg != 2 {
        return msg;
    }
    if g.objs[u].xd != 0 {
        g.objs[u].substate = g.objs[u].xd;
    }
    g.objs[u].counter += 1;
    if g.objs[u].counter > 5 {
        g.objs[u].counter = 0;
    }
    g.objs[u].xd = if g.objs[u].x & 7 == 0 && g.objs[u].xd != 0 { g.inp.dx1 << 3 } else { g.inp.dx1 << 2 };
    g.objs[u].yd += 1;
    if g.inp.fire1 || g.inp.fire2 {
        g.fire1off = true;
        g.snd_play(1, 0xf);
        g.objs[u].yd = -6;
    }
    if g.inp.fire2 {
        g.fire2off = true;
        g.snd_play(1, 0x22);
        let (x, y, ss) = (g.objs[u].x, g.objs[u].y, g.objs[u].substate);
        g.addobj(kinds::FIREBULLET, (sgn(ss) * 0x18 + x).into(), y.into());
        let k = g.numobjs as usize - 1;
        g.objs[k].xd = sgn(ss) * 8;
        g.objs[k].yd = g.inp.dy1 << 1;
    }
    g.objs[u].yd = g.objs[u].yd.clamp(-8, 8);
    let y0 = g.objs[u].y;
    let mut nx = g.objs[u].x + g.objs[u].xd;
    if !g.justmove(n, nx.into(), y0.into()) {
        nx = g.objs[u].x;
    }
    let yd = g.objs[u].yd;
    if yd != 0 {
        let y = g.objs[u].y + yd;
        if !g.justmove(n, nx.into(), y.into()) {
            let snap = if yd < 0 { ((y as u16).wrapping_add(0x10) & 0xfff0) as i16 } else { ((y as u16 & 0xfff0) + 0x10).wrapping_sub(g.objs[u].yl as u16) as i16 };
            if snap == y || !g.justmove(n, nx.into(), snap.into()) {
                g.objs[u].yd = 0;
            }
        }
    }
    let (x, y) = (g.objs[u].x, g.objs[u].y);
    if g.objdo(n, x.into(), y.into(), 0x4000) != 0x4000 {
        g.p_ouch(0x100, 1);
    }
    g.calc_scroll(0);
    1
}

/// `inv_xfm[]`: items that are forms (cleared on every transform).
fn inv_xfm(ep: Episode) -> [bool; 11] {
    let six = ep != Episode::One;
    [true, false, false, false, true, true, six, true, false, false, false]
}

/// `playerxfm(item)`: become the form for inventory `item` (4 frog, 5 bird, 6 spider in Ep2/3, 7 fish, else Jill).
pub fn playerxfm(g: &mut Game, item: u8) {
    let item = i16::from(item);
    let to = match item {
        4 => kinds::JILLFROG,
        5 => kinds::JILLBIRD,
        6 if g.episode != Episode::One => kinds::JILLSPIDER,
        7 => kinds::JILLFISH,
        _ => kinds::PLAYER,
    };
    if g.objs[0].kind == to {
        return;
    }
    let (kind, xl, yl) = (g.objs[0].kind, g.objs[0].xl, g.objs[0].yl);
    let k = g.kinds[to as usize];
    g.objs[0].kind = to;
    g.objs[0].xl = k.xl;
    let x = g.objs[0].x & !7;
    let mut y = g.objs[0].y + yl - k.yl;
    g.objs[0].yl = k.yl;
    let ok = if g.cando(0, x.into(), y.into(), 1) != 0 {
        true
    } else {
        y = g.objs[0].y;
        g.cando(0, x.into(), y.into(), 1) != 0
    };
    if !ok {
        g.objs[0].kind = kind;
        g.objs[0].xl = xl;
        g.objs[0].yl = yl;
        return;
    }
    g.addinv(item);
    let o = &mut g.objs[0];
    o.state = 0;
    o.substate = 0;
    o.counter = 0;
    o.xd = 0;
    o.yd = 0;
    o.x = x;
    o.y = y;
    for (i, xfm) in inv_xfm(g.episode).iter().enumerate() {
        if *xfm {
            while g.takeinv(i as i16) {}
        }
    }
    g.explode1(x.into(), y.into(), 10);
    let msg: &[u8] = match (g.episode, item) {
        (_, 4) => b"POOF!",
        (_, 5) => b"ZZZZZZZT!",
        (_, 7) => b"KABOOM!",
        (Episode::Two | Episode::Three, 6) => b"WHOOSH!",
        _ => b"FOOF!",
    };
    g.putbotmsg(msg, 7);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Game, Info};

    fn game() -> Game {
        let mut g = Game::new(Episode::One, vec![Info { sh: 0x4700, flags: 0x4006 ^ 0, name: String::new() }; 0x2000]);
        g.numobjs = 1;
        g.objs[0].xl = 16;
        g.objs[0].yl = 32;
        g
    }

    #[test]
    fn calc_scroll_steps_8px_and_stops_at_left_edge() {
        let mut g = game();
        g.vp.x0 = 0x40;
        g.objs[0].x = 0x40;
        g.calc_scroll(0);
        assert_eq!(g.scrollxd, -8);
        g.vp.x0 = 7;
        g.scrollxd = 0;
        g.calc_scroll(0);
        assert_eq!(g.scrollxd, 0);
    }

    #[test]
    fn dying_player_respawns_after_20_ticks_with_health_6() {
        let mut g = game();
        g.objs[0].state = 5;
        g.objs[0].substate = 0;
        g.objs[0].statecount = 0x14;
        g.pl.health = 0;
        msg_player(&mut g, 0, 2, 0);
        assert_eq!(g.pl.health, 6);
        assert_eq!(g.objs[0].state, 4);
    }
}
