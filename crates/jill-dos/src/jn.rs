//! `loadboard` / `saveboard` / `initinfo`: the JN and DMA files as DOS reads them.

use crate::{Game, Info, Obj, Pl, MAX_OBJS};

/// Reads a little-endian u16 at `at`, or 0 past the end.
fn w(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([*b.get(at).unwrap_or(&0), *b.get(at + 1).unwrap_or(&0)])
}

/// `initinfo()`: DMA records (code, sh, flags, name) over defaults
/// `sh = 0x4700`, `flags = 0x4006`; DMA flags are XORed into the default.
pub fn load_info(dma: &[u8]) -> Vec<Info> {
    let mut info = vec![Info { sh: 0x4700, flags: 0x4006, name: String::new() }; 0x2000];
    let mut at = 0;
    while at + 7 <= dma.len() {
        let code = w(dma, at) as usize;
        let sh = w(dma, at + 2);
        let flags = w(dma, at + 4);
        let len = dma[at + 6] as usize;
        let name = String::from_utf8_lossy(dma.get(at + 7..at + 7 + len).unwrap_or(&[])).into_owned();
        at += 7 + len;
        if let Some(e) = info.get_mut(code) {
            e.sh = sh;
            e.flags ^= flags;
            e.name = name;
        }
    }
    info
}

/// `loadboard(name)`: board, objects, player block, then object strings.
pub fn loadboard(g: &mut Game, jn: &[u8]) {
    for (i, c) in g.bd.iter_mut().enumerate() {
        *c = w(jn, i * 2);
    }
    let mut at = 0x4000;
    g.numobjs = (w(jn, at) as i16).clamp(0, MAX_OBJS as i16);
    at += 2;
    let mut has_text = vec![false; g.numobjs as usize];
    for i in 0..g.numobjs as usize {
        let r = &jn[at.min(jn.len())..];
        let s = |o: usize| w(r, o) as i16;
        g.objs[i] = Obj {
            kind: *r.first().unwrap_or(&0),
            x: s(1),
            y: s(3),
            xd: s(5),
            yd: s(7),
            xl: s(9),
            yl: s(11),
            state: s(13),
            substate: s(15),
            statecount: s(17),
            counter: s(19),
            flags: w(r, 21),
            text: None,
            info1: s(27),
            zaphold: s(29),
        };
        has_text[i] = w(r, 23) != 0 || w(r, 25) != 0;
        at += 31;
    }
    let p = &jn[at.min(jn.len())..];
    let mut pl = Pl { level: w(p, 0) as i16, health: w(p, 2) as i16, numinv: w(p, 4) as i16, ..Pl::default() };
    for k in 0..16 {
        pl.inv[k] = w(p, 6 + k * 2) as i16;
    }
    pl.score = i32::from(w(p, 38)) | (i32::from(w(p, 40)) << 16);
    for k in 0..28 {
        pl.pad[k] = *p.get(42 + k).unwrap_or(&0);
    }
    g.pl = pl;
    at += 70;
    for i in 0..g.numobjs as usize {
        if has_text[i] {
            let len = w(jn, at) as usize;
            let t = jn.get(at + 2..at + 2 + len).unwrap_or(&[]).to_vec();
            g.objs[i].text = Some(t);
            at += 2 + len + 1;
        }
    }
}

/// `saveboard(name)`: the inverse of [`loadboard`] (used for the map
/// snapshot and save games).
pub fn saveboard(g: &Game) -> Vec<u8> {
    let mut out = Vec::with_capacity(0x6000);
    for c in &g.bd {
        out.extend_from_slice(&c.to_le_bytes());
    }
    out.extend_from_slice(&(g.numobjs as u16).to_le_bytes());
    for o in &g.objs[..g.numobjs as usize] {
        out.push(o.kind);
        for v in [o.x, o.y, o.xd, o.yd, o.xl, o.yl, o.state, o.substate, o.statecount, o.counter] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&o.flags.to_le_bytes());
        out.extend_from_slice(&(u32::from(o.text.is_some())).to_le_bytes());
        out.extend_from_slice(&o.info1.to_le_bytes());
        out.extend_from_slice(&o.zaphold.to_le_bytes());
    }
    let p = &g.pl;
    for v in [p.level, p.health, p.numinv] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in p.inv {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&(p.score as u32).to_le_bytes());
    out.extend_from_slice(&p.pad);
    for o in &g.objs[..g.numobjs as usize] {
        if let Some(t) = &o.text {
            out.extend_from_slice(&(t.len() as u16).to_le_bytes());
            out.extend_from_slice(t);
            out.push(0);
        }
    }
    out
}
