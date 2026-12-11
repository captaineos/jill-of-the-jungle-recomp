//! Per-kind tables set by `initobjinfo` (identical in Ep2 and Ep3; Ep1 differs in two flags).

/// Static data for one object kind.
#[derive(Clone, Copy, Debug)]
pub struct Kind {
    /// `kindname`.
    pub name: &'static str,
    /// `kindflags` (0x08 touch-test, 0x100 trigger target, 0x400 killable, 0x4000 weapon).
    pub flags: u16,
    /// `kindxl`.
    pub xl: i16,
    /// `kindyl`.
    pub yl: i16,
    /// `kindtable`: shape table the kind draws from.
    pub table: i16,
    /// `kindscore`.
    pub score: i16,
}

/// Kind 0.
pub const PLAYER: u8 = 0;
/// Kind 1.
pub const APPLE: u8 = 1;
/// Kind 2.
pub const KNIFE: u8 = 2;
/// Kind 3.
pub const KILLME: u8 = 3;
/// Kind 4.
pub const BIGANT: u8 = 4;
/// Kind 5.
pub const FLY: u8 = 5;
/// Kind 6.
pub const MACROTRIG: u8 = 6;
/// Kind 7.
pub const DEMON: u8 = 7;
/// Kind 8.
pub const BUNNY: u8 = 8;
/// Kind 9.
pub const INCHWORM: u8 = 9;
/// Kind 10.
pub const ZAPPER: u8 = 10;
/// Kind 11.
pub const BOBSLUG: u8 = 11;
/// Kind 12.
pub const CHECKPT: u8 = 12;
/// Kind 13.
pub const PAUL: u8 = 13;
/// Kind 14.
pub const KEY: u8 = 14;
/// Kind 15.
pub const PAD: u8 = 15;
/// Kind 16.
pub const WISEMAN: u8 = 16;
/// Kind 17.
pub const FATSO: u8 = 17;
/// Kind 18.
pub const FIREBALL: u8 = 18;
/// Kind 19.
pub const CLOUD: u8 = 19;
/// Kind 20.
pub const TEXT6: u8 = 20;
/// Kind 21.
pub const TEXT8: u8 = 21;
/// Kind 22.
pub const FROG: u8 = 22;
/// Kind 23.
pub const TINY: u8 = 23;
/// Kind 24.
pub const DOOR: u8 = 24;
/// Kind 25.
pub const FALLDOOR: u8 = 25;
/// Kind 26.
pub const BRIDGER: u8 = 26;
/// Kind 27.
pub const SCORE: u8 = 27;
/// Kind 28.
pub const TOKEN: u8 = 28;
/// Kind 29.
pub const ANT: u8 = 29;
/// Kind 30.
pub const PHOENIX: u8 = 30;
/// Kind 31.
pub const FIRE: u8 = 31;
/// Kind 32.
pub const SWITCH: u8 = 32;
/// Kind 33.
pub const GEM: u8 = 33;
/// Kind 34.
pub const TXTMSG: u8 = 34;
/// Kind 35.
pub const BOULDER: u8 = 35;
/// Kind 36.
pub const EXPL1: u8 = 36;
/// Kind 37.
pub const EXPL2: u8 = 37;
/// Kind 38.
pub const STALAG: u8 = 38;
/// Kind 39.
pub const SNAKE: u8 = 39;
/// Kind 40.
pub const SEAROCK: u8 = 40;
/// Kind 41.
pub const BOLL: u8 = 41;
/// Kind 42.
pub const MEGA: u8 = 42;
/// Kind 43.
pub const BAT: u8 = 43;
/// Kind 44.
pub const KNIGHT: u8 = 44;
/// Kind 45.
pub const BEENEST: u8 = 45;
/// Kind 46.
pub const BEESWARM: u8 = 46;
/// Kind 47.
pub const CRAB: u8 = 47;
/// Kind 48.
pub const CROC: u8 = 48;
/// Kind 49.
pub const EPIC: u8 = 49;
/// Kind 50.
pub const SPINBLAD: u8 = 50;
/// Kind 51.
pub const SKULL: u8 = 51;
/// Kind 52.
pub const BUTTON: u8 = 52;
/// Kind 53.
pub const PAC: u8 = 53;
/// Kind 54.
pub const JILLFISH: u8 = 54;
/// Kind 55.
pub const JILLSPIDER: u8 = 55;
/// Kind 56.
pub const JILLBIRD: u8 = 56;
/// Kind 57.
pub const JILLFROG: u8 = 57;
/// Kind 58.
pub const BUBBLE: u8 = 58;
/// Kind 59.
pub const JELLYFISH: u8 = 59;
/// Kind 60.
pub const BADFISH: u8 = 60;
/// Kind 61.
pub const ELEV: u8 = 61;
/// Kind 62.
pub const FIREBULLET: u8 = 62;
/// Kind 63.
pub const FISHBULLET: u8 = 63;
/// Kind 64.
pub const EYE: u8 = 64;
/// Kind 65.
pub const VINECLIMB: u8 = 65;
/// Kind 66.
pub const FLAG: u8 = 66;
/// Kind 67.
pub const MAPDEMO: u8 = 67;
/// Kind 68.
pub const ROMAN: u8 = 68;

/// Episode 1 kinds.
pub static KINDS_EP1: [Kind; 69] = [
    Kind { name: "PLAYER", flags: 0x0008, xl: 16, yl: 32, table: 8, score: 0 },
    Kind { name: "APPLE", flags: 0x0000, xl: 12, yl: 12, table: 9, score: 12 },
    Kind { name: "KNIFE", flags: 0x4008, xl: 10, yl: 10, table: 13, score: 0 },
    Kind { name: "KILLME", flags: 0x0000, xl: 0, yl: 0, table: 0, score: 0 },
    Kind { name: "BIGANT", flags: 0x0480, xl: 24, yl: 16, table: 59, score: 8 },
    Kind { name: "FLY", flags: 0x0080, xl: 16, yl: 14, table: 60, score: 3 },
    Kind { name: "MACROTRIG", flags: 0x0008, xl: 0, yl: 0, table: 0, score: 0 },
    Kind { name: "DEMON", flags: 0x0000, xl: 32, yl: 32, table: 43, score: 20 },
    Kind { name: "BUNNY", flags: 0x0480, xl: 8, yl: 8, table: 58, score: 2 },
    Kind { name: "INCHWORM", flags: 0x0480, xl: 16, yl: 8, table: 22, score: 3 },
    Kind { name: "ZAPPER", flags: 0x0000, xl: 32, yl: 16, table: 28, score: 0 },
    Kind { name: "BOBSLUG", flags: 0x0400, xl: 24, yl: 24, table: 52, score: 5 },
    Kind { name: "CHECKPT", flags: 0x0040, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "PAUL", flags: 0x0000, xl: 24, yl: 32, table: 57, score: 0 },
    Kind { name: "KEY", flags: 0x0000, xl: 16, yl: 8, table: 14, score: 0 },
    Kind { name: "PAD", flags: 0x0000, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "WISEMAN", flags: 0x0040, xl: 16, yl: 24, table: 11, score: 0 },
    Kind { name: "FATSO", flags: 0x0480, xl: 20, yl: 28, table: 44, score: 12 },
    Kind { name: "FIREBALL", flags: 0x0000, xl: 16, yl: 16, table: 26, score: 0 },
    Kind { name: "CLOUD", flags: 0x0000, xl: 16, yl: 16, table: 10, score: 0 },
    Kind { name: "TEXT6", flags: 0x0040, xl: 6, yl: 7, table: 0, score: 0 },
    Kind { name: "TEXT8", flags: 0x0040, xl: 8, yl: 8, table: 0, score: 0 },
    Kind { name: "FROG", flags: 0x0480, xl: 14, yl: 10, table: 63, score: 15 },
    Kind { name: "TINY", flags: 0x0008, xl: 4, yl: 10, table: 16, score: 0 },
    Kind { name: "DOOR", flags: 0x0100, xl: 16, yl: 24, table: 0, score: 0 },
    Kind { name: "FALLDOOR", flags: 0x0100, xl: 16, yl: 16, table: 14, score: 0 },
    Kind { name: "BRIDGER", flags: 0x0100, xl: 0, yl: 0, table: 0, score: 0 },
    Kind { name: "SCORE", flags: 0x0000, xl: 4, yl: 5, table: 0, score: 0 },
    Kind { name: "TOKEN", flags: 0x0008, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "ANT", flags: 0x0480, xl: 32, yl: 16, table: 10, score: 6 },
    Kind { name: "PHOENIX", flags: 0x0480, xl: 16, yl: 16, table: 11, score: 4 },
    Kind { name: "FIRE", flags: 0x0000, xl: 16, yl: 32, table: 12, score: 0 },
    Kind { name: "SWITCH", flags: 0x0008, xl: 16, yl: 16, table: 60, score: 0 },
    Kind { name: "GEM", flags: 0x0000, xl: 16, yl: 16, table: 9, score: 23 },
    Kind { name: "TXTMSG", flags: 0x0008, xl: 16, yl: 16, table: 14, score: 0 },
    Kind { name: "BOULDER", flags: 0x0000, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "EXPL1", flags: 0x0000, xl: 16, yl: 32, table: 46, score: 0 },
    Kind { name: "EXPL2", flags: 0x0000, xl: 16, yl: 32, table: 14, score: 0 },
    Kind { name: "STALAG", flags: 0x0100, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "SNAKE", flags: 0x0400, xl: 56, yl: 16, table: 15, score: 35 },
    Kind { name: "SEAROCK", flags: 0x0000, xl: 16, yl: 16, table: 14, score: 0 },
    Kind { name: "BOLL", flags: 0x0000, xl: 14, yl: 14, table: 31, score: 0 },
    Kind { name: "MEGA", flags: 0x0100, xl: 20, yl: 24, table: 33, score: 0 },
    Kind { name: "BAT", flags: 0x0480, xl: 26, yl: 32, table: 35, score: 4 },
    Kind { name: "KNIGHT", flags: 0x0100, xl: 32, yl: 32, table: 36, score: 0 },
    Kind { name: "BEENEST", flags: 0x0000, xl: 16, yl: 16, table: 37, score: 11 },
    Kind { name: "BEESWARM", flags: 0x0000, xl: 16, yl: 16, table: 37, score: 0 },
    Kind { name: "CRAB", flags: 0x0480, xl: 16, yl: 16, table: 38, score: 2 },
    Kind { name: "CROC", flags: 0x0480, xl: 64, yl: 8, table: 39, score: 3 },
    Kind { name: "EPIC", flags: 0x0000, xl: 32, yl: 16, table: 40, score: 35 },
    Kind { name: "SPINBLAD", flags: 0x4008, xl: 16, yl: 16, table: 45, score: 0 },
    Kind { name: "SKULL", flags: 0x0100, xl: 22, yl: 26, table: 47, score: 0 },
    Kind { name: "BUTTON", flags: 0x0008, xl: 16, yl: 16, table: 49, score: 0 },
    Kind { name: "PAC", flags: 0x0400, xl: 16, yl: 16, table: 50, score: 0 },
    Kind { name: "JILLFISH", flags: 0x0008, xl: 24, yl: 16, table: 51, score: 0 },
    Kind { name: "JILLSPIDER", flags: 0x0008, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "JILLBIRD", flags: 0x0008, xl: 16, yl: 16, table: 11, score: 0 },
    Kind { name: "JILLFROG", flags: 0x0008, xl: 14, yl: 10, table: 63, score: 0 },
    Kind { name: "BUBBLE", flags: 0x0000, xl: 8, yl: 8, table: 51, score: 0 },
    Kind { name: "JELLYFISH", flags: 0x0000, xl: 16, yl: 24, table: 51, score: 0 },
    Kind { name: "BADFISH", flags: 0x0000, xl: 28, yl: 16, table: 51, score: 7 },
    Kind { name: "ELEV", flags: 0x0100, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "FIREBULLET", flags: 0x4008, xl: 16, yl: 16, table: 26, score: 0 },
    Kind { name: "FISHBULLET", flags: 0x4008, xl: 12, yl: 5, table: 51, score: 0 },
    Kind { name: "EYE", flags: 0x0180, xl: 16, yl: 12, table: 62, score: 3 },
    Kind { name: "VINECLIMB", flags: 0x0000, xl: 16, yl: 8, table: 61, score: 0 },
    Kind { name: "FLAG", flags: 0x0008, xl: 36, yl: 16, table: 5, score: 0 },
    Kind { name: "MAPDEMO", flags: 0x0000, xl: 64, yl: 16, table: 3, score: 0 },
    Kind { name: "ROMAN", flags: 0x0480, xl: 16, yl: 32, table: 44, score: 12 },
];

/// Episode 2 and 3 kinds.
pub static KINDS_EP23: [Kind; 69] = [
    Kind { name: "PLAYER", flags: 0x0008, xl: 16, yl: 32, table: 8, score: 0 },
    Kind { name: "APPLE", flags: 0x0000, xl: 12, yl: 12, table: 9, score: 12 },
    Kind { name: "KNIFE", flags: 0x4008, xl: 10, yl: 10, table: 13, score: 0 },
    Kind { name: "KILLME", flags: 0x0000, xl: 0, yl: 0, table: 0, score: 0 },
    Kind { name: "BIGANT", flags: 0x0480, xl: 24, yl: 16, table: 59, score: 8 },
    Kind { name: "FLY", flags: 0x0080, xl: 16, yl: 14, table: 60, score: 3 },
    Kind { name: "MACROTRIG", flags: 0x0008, xl: 0, yl: 0, table: 0, score: 0 },
    Kind { name: "DEMON", flags: 0x0480, xl: 32, yl: 32, table: 43, score: 20 },
    Kind { name: "BUNNY", flags: 0x0480, xl: 8, yl: 8, table: 58, score: 2 },
    Kind { name: "INCHWORM", flags: 0x0480, xl: 16, yl: 8, table: 22, score: 3 },
    Kind { name: "ZAPPER", flags: 0x0000, xl: 32, yl: 16, table: 28, score: 0 },
    Kind { name: "BOBSLUG", flags: 0x0400, xl: 24, yl: 24, table: 52, score: 5 },
    Kind { name: "CHECKPT", flags: 0x0040, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "PAUL", flags: 0x0000, xl: 24, yl: 32, table: 57, score: 0 },
    Kind { name: "KEY", flags: 0x0000, xl: 16, yl: 8, table: 14, score: 0 },
    Kind { name: "PAD", flags: 0x0000, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "WISEMAN", flags: 0x0040, xl: 16, yl: 24, table: 11, score: 0 },
    Kind { name: "FATSO", flags: 0x0480, xl: 20, yl: 28, table: 44, score: 12 },
    Kind { name: "FIREBALL", flags: 0x0000, xl: 16, yl: 16, table: 26, score: 0 },
    Kind { name: "CLOUD", flags: 0x0000, xl: 16, yl: 16, table: 10, score: 0 },
    Kind { name: "TEXT6", flags: 0x0040, xl: 6, yl: 7, table: 0, score: 0 },
    Kind { name: "TEXT8", flags: 0x0040, xl: 8, yl: 8, table: 0, score: 0 },
    Kind { name: "FROG", flags: 0x0480, xl: 14, yl: 10, table: 63, score: 15 },
    Kind { name: "TINY", flags: 0x0008, xl: 4, yl: 10, table: 16, score: 0 },
    Kind { name: "DOOR", flags: 0x0100, xl: 16, yl: 24, table: 0, score: 0 },
    Kind { name: "FALLDOOR", flags: 0x0100, xl: 16, yl: 16, table: 14, score: 0 },
    Kind { name: "BRIDGER", flags: 0x0100, xl: 0, yl: 0, table: 0, score: 0 },
    Kind { name: "SCORE", flags: 0x0000, xl: 4, yl: 5, table: 0, score: 0 },
    Kind { name: "TOKEN", flags: 0x0000, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "ANT", flags: 0x0480, xl: 32, yl: 16, table: 10, score: 6 },
    Kind { name: "PHOENIX", flags: 0x0480, xl: 16, yl: 16, table: 11, score: 4 },
    Kind { name: "FIRE", flags: 0x0000, xl: 16, yl: 32, table: 12, score: 0 },
    Kind { name: "SWITCH", flags: 0x0008, xl: 16, yl: 16, table: 60, score: 0 },
    Kind { name: "GEM", flags: 0x0000, xl: 16, yl: 16, table: 9, score: 23 },
    Kind { name: "TXTMSG", flags: 0x0008, xl: 16, yl: 16, table: 14, score: 0 },
    Kind { name: "BOULDER", flags: 0x0000, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "EXPL1", flags: 0x0000, xl: 16, yl: 32, table: 46, score: 0 },
    Kind { name: "EXPL2", flags: 0x0000, xl: 16, yl: 32, table: 14, score: 0 },
    Kind { name: "STALAG", flags: 0x0100, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "SNAKE", flags: 0x0400, xl: 56, yl: 16, table: 15, score: 35 },
    Kind { name: "SEAROCK", flags: 0x0000, xl: 16, yl: 16, table: 14, score: 0 },
    Kind { name: "BOLL", flags: 0x0000, xl: 14, yl: 14, table: 31, score: 0 },
    Kind { name: "MEGA", flags: 0x0100, xl: 20, yl: 24, table: 33, score: 0 },
    Kind { name: "BAT", flags: 0x0480, xl: 26, yl: 32, table: 35, score: 4 },
    Kind { name: "KNIGHT", flags: 0x0100, xl: 32, yl: 32, table: 36, score: 0 },
    Kind { name: "BEENEST", flags: 0x0000, xl: 16, yl: 16, table: 37, score: 11 },
    Kind { name: "BEESWARM", flags: 0x0000, xl: 16, yl: 16, table: 37, score: 0 },
    Kind { name: "CRAB", flags: 0x0480, xl: 16, yl: 16, table: 38, score: 2 },
    Kind { name: "CROC", flags: 0x0480, xl: 64, yl: 8, table: 39, score: 3 },
    Kind { name: "EPIC", flags: 0x0000, xl: 32, yl: 16, table: 40, score: 35 },
    Kind { name: "SPINBLAD", flags: 0x4008, xl: 16, yl: 16, table: 45, score: 0 },
    Kind { name: "SKULL", flags: 0x0100, xl: 22, yl: 26, table: 47, score: 0 },
    Kind { name: "BUTTON", flags: 0x0008, xl: 16, yl: 16, table: 49, score: 0 },
    Kind { name: "PAC", flags: 0x0400, xl: 16, yl: 16, table: 50, score: 0 },
    Kind { name: "JILLFISH", flags: 0x0008, xl: 24, yl: 16, table: 51, score: 0 },
    Kind { name: "JILLSPIDER", flags: 0x0008, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "JILLBIRD", flags: 0x0008, xl: 16, yl: 16, table: 11, score: 0 },
    Kind { name: "JILLFROG", flags: 0x0008, xl: 14, yl: 10, table: 63, score: 0 },
    Kind { name: "BUBBLE", flags: 0x0000, xl: 8, yl: 8, table: 51, score: 0 },
    Kind { name: "JELLYFISH", flags: 0x0000, xl: 16, yl: 24, table: 51, score: 0 },
    Kind { name: "BADFISH", flags: 0x0000, xl: 28, yl: 16, table: 51, score: 7 },
    Kind { name: "ELEV", flags: 0x0100, xl: 16, yl: 16, table: 0, score: 0 },
    Kind { name: "FIREBULLET", flags: 0x4008, xl: 16, yl: 16, table: 26, score: 0 },
    Kind { name: "FISHBULLET", flags: 0x4008, xl: 12, yl: 5, table: 51, score: 0 },
    Kind { name: "EYE", flags: 0x0180, xl: 16, yl: 12, table: 62, score: 3 },
    Kind { name: "VINECLIMB", flags: 0x0000, xl: 16, yl: 8, table: 61, score: 0 },
    Kind { name: "FLAG", flags: 0x0008, xl: 36, yl: 16, table: 5, score: 0 },
    Kind { name: "MAPDEMO", flags: 0x0000, xl: 64, yl: 16, table: 3, score: 0 },
    Kind { name: "ROMAN", flags: 0x0480, xl: 16, yl: 32, table: 44, score: 12 },
];
