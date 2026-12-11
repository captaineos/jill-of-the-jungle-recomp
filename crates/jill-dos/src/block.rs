//! `msg_block(x, y, msg)`: special background cells (DOS module JOBJ3).
//! msg 0 = draw, 1 = touched by the player, 2 = update (returns redraw).

use crate::{kinds, Game};

/// `blinkshtab`: BLINK (0x81) frame per 8-tick step; 38 = gone.
const BLINKSHTAB: [u16; 16] = [8, 8, 8, 8, 9, 10, 11, 12, 38, 38, 38, 38, 38, 11, 10, 9];
/// `pooftab`: flame-jet (0x15f/0x160) frame offsets.
const POOFTAB: [i32; 4] = [-1, -2, -1, 0];

impl Game {
    /// `msg_block(x, y, msg)`.
    pub fn msg_block(&mut self, x: i32, y: i32, msg: i16) -> i16 {
        let raw = self.bd(x, y);
        let code = raw & 0x3fff;
        let phase = self.gamecount & 3;
        let (px, py) = (x << 4, y << 4);
        match msg {
            0 => self.block_draw(x, y, raw, code, px, py),
            1 => {
                self.block_touch(code);
                0
            }
            2 => self.block_update(x, y, code, phase, px, py),
            _ => 0,
        }
    }

    /// msg 0: animated or layered cell drawing.
    fn block_draw(&mut self, x: i32, y: i32, raw: u16, code: u16, px: i32, py: i32) -> i16 {
        let gc = self.gamecount as i32;
        let sh = i32::from(self.info_of(raw).sh);
        if code == 0x15f || code == 0x160 {
            let xx = if code == 0x160 { -x } else { x };
            let t = (gc + xx) & 0x1f;
            let s = if t < 0x10 { sh + POOFTAB[(t / 4) as usize] } else { sh };
            self.drawshape(s, px, py);
            return 0;
        }
        if (100..=0x66).contains(&code) {
            let left = i32::from(self.info_of(self.bd(x - 1, y)).sh);
            self.drawshape(left, px, py);
        } else if (0x67..=0x69).contains(&code) {
            let above = i32::from(self.info_of(self.bd(x, y - 1)).sh);
            self.drawshape(above, px, py);
        } else {
            let q = (gc >> 2) & 3;
            if matches!(code, 0xbe | 0xa6 | 0x6e) {
                let base = i32::from(self.info[code as usize].sh);
                self.drawshape(q + base, px, py);
                return 0;
            }
            if code != 0x2d {
                if !(0x14..=0x17).contains(&code) {
                    return 0;
                }
                let mut t = ((gc >> 3) - y) % 3;
                if t < 0 {
                    t += 3;
                }
                self.drawshape(sh + t, px, py);
                let mut bit = 1;
                let mut m = 0;
                for yy in y - 1..=y + 1 {
                    for xx in x - 1..=x + 1 {
                        let c = self.bd(xx, yy) & 0x3fff;
                        if !(0x14..=0x17).contains(&c) {
                            m += bit;
                        }
                        bit <<= 1;
                    }
                }
                let edge = if m & 0xaa == 0xaa {
                    0x2a05
                } else if m & 0x0a == 0x0a {
                    0x2a01
                } else if m & 0x22 == 0x22 {
                    0x2a02
                } else if m & 0x88 == 0x88 {
                    0x2a03
                } else if m & 0xa0 == 0xa0 {
                    0x2a04
                } else {
                    return 0;
                };
                self.drawshape(edge, px, py);
                return 0;
            }
        }
        self.drawshape(sh ^ 0x4000, px, py);
        0
    }

    /// msg 1: hazards and splash sound.
    fn block_touch(&mut self, code: u16) {
        if code > 0x185 && code < 0x18c {
            self.p_ouch(0x10, 1);
            self.explode2(0);
        } else if matches!(code, 0x141 | 0x142 | 0x155 | 0x156 | 0xa6) {
            self.p_ouch(0x10, 2);
        } else if (400..=0x197).contains(&code) {
            let k = self.objs[0].kind;
            if k != kinds::JILLFROG && k != kinds::JILLFISH {
                self.p_ouch(0x10, 1);
            }
        } else if (0x198..=0x1a3).contains(&code) {
            if (self.gamecount.wrapping_sub(self.lastwater) as i16) > 10 {
                self.snd_play(2, 4);
            }
            self.lastwater = self.gamecount;
        }
    }

    /// msg 2: per-tick cell animation; returns 1 when the cell must redraw.
    fn block_update(&mut self, x: i32, y: i32, code: u16, phase: u16, px: i32, py: i32) -> i16 {
        let gc = self.gamecount;
        if code > 0x185 && code < 0x18b && phase == 0 {
            let v = (self.bd(x, y) & 0x3fff) + 1;
            self.setboard(x, y, v);
            if self.bd(x, y) & 0x3fff > 0x18a {
                self.setboard(x, y, 0x186);
            }
            return 1;
        }
        match code {
            0xbe => return (phase == 1) as i16,
            0x6e if phase == 3 => return 1,
            0xa6 if phase == 1 => return 1,
            0x81 if gc & 7 == 2 => {
                let step = ((gc as i16 >> 3) & 0xf) as usize;
                let e = &mut self.info[0x81];
                e.sh = BLINKSHTAB[step].wrapping_add(e.sh & 0xff00);
                e.flags = if !(8..=12).contains(&step) { (e.flags | 2) ^ 2 } else { e.flags | 2 };
                return 1;
            }
            _ => {}
        }
        let fy = i32::from(self.kinds[kinds::FIRE as usize].yl);
        if code == 0x15f || code == 0x160 {
            let xx = if code == 0x160 { -x } else { x };
            let t = (i32::from(gc) + xx) & 0x1f;
            if t < 0x10 {
                return 1;
            }
            if t != 0x10 {
                return 0;
            }
            if code == 0x15f {
                self.addobj(kinds::FIRE, px, py - fy);
                let n = self.numobjs as usize - 1;
                self.objs[n].yd = -1;
            } else {
                self.addobj(kinds::FIRE, px, py + 0x10);
                let n = self.numobjs as usize - 1;
                self.objs[n].yd = 1;
            }
            self.snd_play(3, 0x1a);
            return 0;
        }
        if code == 0x21 && (gc & 0x3f) as i32 == (x & 0x3f) {
            self.addobj(kinds::FIRE, px, py - fy + 8);
            let n = self.numobjs as usize - 1;
            self.objs[n].yd = -1;
            self.snd_play(3, 0x1a);
            return 0;
        }
        if code > 399 && code < 0x1a6 && gc & 1 != 0 {
            let v = (self.bd(x, y) & 0x3fff) + 1;
            self.setboard(x, y, v);
            let wrap = match v {
                0x194 => 400,
                0x198 => 0x194,
                0x19c => 0x198,
                0x1a0 => 0x19c,
                0x1a3 => 0x1a0,
                0x1a6 => 0x1a3,
                _ => 0,
            };
            if wrap != 0 {
                self.setboard(x, y, wrap);
            }
            return 1;
        }
        if (0x14..=0x17).contains(&code) {
            return (gc & 7 == 2) as i16;
        }
        0
    }
}
