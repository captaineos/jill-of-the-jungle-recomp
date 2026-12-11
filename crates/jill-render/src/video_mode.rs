//! VGA / EGA / CGA looks, as the DOS game drew them: each tileset's color map has a CGA, EGA and VGA column.

use jill_core::Palette;
use jill_data::sha::ShaFile;

/// Display adapter the picture imitates.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum VideoMode {
    /// 256-color VGA (the original's best mode).
    #[default]
    Vga,
    /// 16-color EGA.
    Ega,
    /// 4-color CGA (palette 1, low intensity, blue background).
    Cga,
}

impl VideoMode {
    /// The next mode in the VGA -> EGA -> CGA cycle.
    pub fn next(self) -> Self {
        match self {
            Self::Vga => Self::Ega,
            Self::Ega => Self::Cga,
            Self::Cga => Self::Vga,
        }
    }

    /// Mode from its saved index (0 VGA, 1 EGA, 2 CGA); anything else is VGA.
    pub fn from_index(index: u8) -> Self {
        match index {
            1 => Self::Ega,
            2 => Self::Cga,
            _ => Self::Vga,
        }
    }

    /// Saved index of the mode.
    pub fn index(self) -> u8 {
        self as u8
    }

    /// Short label for menus.
    pub fn label(self) -> &'static str {
        match self {
            Self::Vga => "VGA",
            Self::Ega => "EGA",
            Self::Cga => "CGA",
        }
    }
}

/// Standard EGA 16-color RGB.
pub const EGA_RGB: [[u8; 3]; 16] = [
    [0x00, 0x00, 0x00], [0x00, 0x00, 0xAA], [0x00, 0xAA, 0x00], [0x00, 0xAA, 0xAA],
    [0xAA, 0x00, 0x00], [0xAA, 0x00, 0xAA], [0xAA, 0x55, 0x00], [0xAA, 0xAA, 0xAA],
    [0x55, 0x55, 0x55], [0x55, 0x55, 0xFF], [0x55, 0xFF, 0x55], [0x55, 0xFF, 0xFF],
    [0xFF, 0x55, 0x55], [0xFF, 0x55, 0xFF], [0xFF, 0xFF, 0x55], [0xFF, 0xFF, 0xFF],
];

/// The DOS game's CGA colors (DOSBox capture 2026-12-06): palette 1, low intensity, with blue as color 0.
pub const CGA_RGB: [[u8; 3]; 4] = [[0x00, 0x00, 0xAA], [0x00, 0xAA, 0xAA], [0xAA, 0x00, 0xAA], [0xAA, 0xAA, 0xAA]];

/// Tiles and palette for `mode`, built from the VGA assets. Tile pixels stay palette indices (0 = transparent):
/// EGA color `e` becomes index `e` (opaque black a dark index above 15); CGA 1..3 become 3/5/7 and CGA 0 stays
/// transparent, as DOS `setcm_cga(0, ..)` masks it (so the MAP sign, all CGA 0, vanishes).
pub fn mode_assets(sha: &ShaFile, vga: &Palette, mode: VideoMode) -> (ShaFile, Palette) {
    if mode == VideoMode::Vga {
        return (sha.clone(), vga.clone());
    }
    let entries = vga.entries();
    let dist = |a: [u8; 3], b: [u8; 3]| (0..3).map(|i| (i32::from(a[i]) - i32::from(b[i])).pow(2)).sum::<i32>();
    // Opaque black must not be index 0 (transparent): use the darkest VGA entry above the EGA block.
    let black = (16..=255u8).min_by_key(|&i| dist(entries[usize::from(i)], [0, 0, 0])).unwrap_or(16);
    let colors: &[[u8; 3]] = if mode == VideoMode::Ega { &EGA_RGB } else { &CGA_RGB };
    let nearest = |rgb: [u8; 3]| (0..colors.len()).min_by_key(|&c| dist(colors[c], rgb)).unwrap_or(0);
    // Tile index for CGA color c; 3/5/7 because text uses 8..15 (the renderer brightens text colors 0..7).
    let cga_index = |c: usize| [0, 3, 5, 7][c & 3];
    let tiles = match mode {
        VideoMode::Ega => sha.remapped(|e| if e.ega() == 0 { black } else { e.ega() & 15 }, |raw| {
            let e = nearest(entries[usize::from(raw)]) as u8;
            if e == 0 { black } else { e }
        }),
        _ => sha.remapped(|e| cga_index(usize::from(e.cga())), |raw| cga_index(nearest(entries[usize::from(raw)]))),
    };
    let mut out = [[0u8; 3]; 256];
    for (i, rgb) in out.iter_mut().enumerate() {
        *rgb = match mode {
            VideoMode::Ega if i < 16 => EGA_RGB[i],
            _ if i == usize::from(black) => [0, 0, 0],
            _ => colors[nearest(entries[i])],
        };
    }
    if mode == VideoMode::Cga {
        // Low block: fills by nearest color, tile colors exact. Text 9..15 as the DOS CGA HUD shows those labels
        // (capture 2026-12-06: light blue -> magenta, green and cyan -> cyan, red/magenta/yellow/white -> grey, so the SHIFT/ALT/F1 caps (13) are grey); 8 is the
        // inventory panel fill, blue there.
        for (i, rgb) in out.iter_mut().enumerate().take(8) {
            *rgb = CGA_RGB[nearest(EGA_RGB[i])];
        }
        out[3] = CGA_RGB[1];
        out[5] = CGA_RGB[2];
        out[7] = CGA_RGB[3];
        for (i, c) in [0, 2, 1, 1, 3, 3, 3, 3].into_iter().enumerate() {
            out[8 + i] = CGA_RGB[c];
        }
        out[usize::from(black)] = CGA_RGB[0];
    }
    (tiles, Palette::new(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The EGA palette keeps the 16 EGA colors on their own indices and turns every other index into one of them.
    #[test]
    fn ega_palette_uses_only_ega_colors() {
        let sha = ShaFile::from_bytes(vec![0; 768]).expect("empty sha");
        let (_, p) = mode_assets(&sha, &Palette::jill_vga(), VideoMode::Ega);
        assert_eq!(p.entries()[4], EGA_RGB[4]);
        assert!(p.entries().iter().all(|c| EGA_RGB.contains(c)));
        let (_, c) = mode_assets(&sha, &Palette::jill_vga(), VideoMode::Cga);
        assert!(c.entries().iter().all(|x| CGA_RGB.contains(x)));
        assert_eq!(c.entries()[13], CGA_RGB[3], "key caps print grey in DOS CGA");
    }
}
