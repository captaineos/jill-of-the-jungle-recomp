//! Gameplay through `jill-dos`, the port of the DOS game code: one screen runs the map and every level, as DOS `play()` does.

use std::path::PathBuf;

use jill_core::{
    ActiveInput, ClipRect, FontSize, InputCommand, InventoryObject, RenderCommand, RuntimeState,
    ScreenHandler, ScreenTransition, SoundEvent, TickResult,
};
use jill_core::layout::{GAME_AREA_H, GAME_AREA_W, GAME_AREA_X, GAME_AREA_Y};
use jill_dos::{jn, play::Files, play::SAVENAME, play::TEMPNAME, Draw, Episode, Game, Input};

use super::level_screen::{wide_hud, widen_message_bar};
use super::motion;
use super::level_screen::{
    lookup_message_text, render_control_menu, render_hint_box, render_level_message, render_level_status, step_control_menu, ControlMenu, ControlMenuKind, HintBox,
};
use crate::asset_cache::AssetCache;

/// Board files read case-insensitively from the episode folder.
#[derive(Clone)]
struct Dir(PathBuf);

impl Files for Dir {
    fn read(&mut self, name: &[u8]) -> Option<Vec<u8>> {
        let want = String::from_utf8_lossy(name).to_ascii_lowercase();
        let e = std::fs::read_dir(&self.0).ok()?.flatten().find(|e| e.file_name().to_string_lossy().to_ascii_lowercase() == want)?;
        std::fs::read(e.path()).ok()
    }
}

/// Game-area clip rectangle.
const CLIP: ClipRect = ClipRect { x: GAME_AREA_X, y: GAME_AREA_Y, width: GAME_AREA_W, height: GAME_AREA_H };

/// DOS `mapboard` and `xstartlevel` per episode.
fn map_board(ep: Episode) -> (&'static [u8], i16) {
    match ep {
        Episode::One => (b"map.jn1", 127),
        Episode::Two => (b"0.jn2", 0),
        Episode::Three => (b"map.jn3", 0),
    }
}

/// The whole DOS game session (map and levels) on one screen.
pub struct DosPlayScreen {
    /// Ported DOS state.
    game: Game,
    /// Episode JN extension (status-bar label rules).
    jn_ext: &'static str,
    /// Song the current board asked for.
    music: Option<String>,
    /// Open save / restore / quit overlay; the game is frozen while it is up.
    menu: Option<ControlMenu>,
    /// Last tick's input, for key edges.
    previous: ActiveInput,
    /// CFG save names for the slot picker.
    slot_names: Vec<String>,
    /// VCL texts by index, for `dotextmsg`.
    texts: Vec<(usize, String)>,
    /// Small SHA font for the text box.
    font: Option<jill_render::ShaFontTiles>,
    /// Open `dotextmsg` box; the game waits while it is up.
    hint: Option<HintBox>,
    /// DOS `dx1hold`/`dy1hold`: input is ignored until every key is released.
    hold: bool,
    /// Turtle mode: DOS waits two clock ticks per frame, so every other host tick is idle.
    turtle_wait: bool,
    /// Camera and object positions before the last frame, for in-between pictures.
    prev: Option<((i32, i32), Vec<(u8, i16, i16)>)>,
    /// Commands this screen returned last tick, and how many of them are the playfield.
    frame_len: (usize, usize),
    /// Ending page on show after a win (DOS `pageview(200)`).
    ending: Option<EndPage>,
    /// DOS `putlevelmsg` box shown over the old board while `donelevelmsg` waits.
    level_msg: Option<LevelMsg>,
    /// Last tick's playfield commands: the board the level message covers.
    last_world: Vec<RenderCommand>,
    /// DOS `demonum` while the menu's demo loop runs.
    demo: Option<usize>,
    /// A key went down this tick; passed to `getmac` as `keyhit` to abort the demo.
    demo_key: bool,
}

/// DOS `demoboard`/`demolvl`/`demoname` per episode (read from each EXE's data segment).
fn demo_table(ep: Episode) -> &'static [(&'static [u8], i16, &'static [u8])] {
    match ep {
        Episode::One => &[(b"intro.jn1", 100, b"jn1demo.mac")],
        Episode::Two => &[(b"3.jn2", 3, b"jn2dem1.mac"), (b"9.jn2", 9, b"jn2dem2.mac"), (b"17.jn2", 17, b"jn2dem3.mac")],
        Episode::Three => &[(b"1.jn3", 1, b"jn3dem1.mac"), (b"5.jn3", 5, b"jn3dem2.mac"), (b"12.jn3", 12, b"jn3dem3.mac")],
    }
}

/// An open level-change message (DOS `putlevelmsg` / `donelevelmsg`).
struct LevelMsg {
    /// Text lines from the episode's level table.
    lines: Vec<String>,
    /// Clock ticks since it came up.
    ticks: u32,
}

/// One `pageview` page: the board drawn full screen at a CHECKPT whose counter names the page.
#[derive(Clone, Copy, Debug)]
struct EndPage {
    /// Board position at the screen's top left.
    at: (i32, i32),
    /// Next page's counter (`xd`; 0 ends).
    next: i16,
    /// Frames shown; DOS waits at least 18 clock ticks.
    ticks: u32,
    /// All keys were let go since the page came up (`fire1off`).
    released: bool,
}

impl DosPlayScreen {
    /// DOS "Play": load the map board, enter at `xstartlevel`, `drawboard()`, start `play()`.
    pub fn new_game(data_dir: PathBuf, cache: &AssetCache) -> Option<Self> {
        let mut s = Self::load_map(data_dir, cache)?;
        s.game.drawboard();
        s.game.start_play();
        s.take_song();
        Some(s)
    }

    /// DOS `dodemo` from the menu: plays demo 0, then each next one, until a key aborts.
    pub fn new_demo(data_dir: PathBuf, cache: &AssetCache) -> Option<Self> {
        let mut s = Self::load_map(data_dir, cache)?;
        s.start_demo(0).then_some(s)
    }

    /// Starts demo `n` (wrapping to 0 past the table's end, as `demolvl == 0` does).
    fn start_demo(&mut self, n: usize) -> bool {
        let table = demo_table(self.game.episode);
        let n = if n < table.len() { n } else { 0 };
        let (board, level, mac) = table[n];
        self.game.gameover = 0;
        self.game.macaborted = false;
        self.prev = None;
        self.demo = Some(n);
        let started = self.game.start_demo(board, level, mac);
        self.take_song();
        started
    }

    /// The screen with the map board loaded and entered at `xstartlevel` (`p_reenter(0)`), before `drawboard()`.
    fn load_map(data_dir: PathBuf, cache: &AssetCache) -> Option<Self> {
        let jn_ext = cache.jn_ext;
        let ep = match jn_ext.to_ascii_uppercase().as_str() {
            "JN2" => Episode::Two,
            "JN3" => Episode::Three,
            _ => Episode::One,
        };
        let mut files = Dir(data_dir);
        let dma = files.read(b"jill.dma")?;
        let mut game = Game::new(ep, jn::load_info(&dma));
        // DOS keeps the VCL text offsets beside the map; reads one column left of it see them.
        let vcl = format!("jill{}.vcl", match ep { Episode::Two => 2, Episode::Three => 3, _ => 1 });
        if let Some(bytes) = files.read(vcl.as_bytes()) {
            game.set_textposn(&bytes);
        }
        game.files = Some(Box::new(files));
        let (map, start) = map_board(ep);
        if !game.load_named(map) {
            return None;
        }
        game.pl.level = start;
        game.p_reenter(false);
        let texts = cache.vcl.text_entries().iter().map(|e| (e.index(), e.text().to_owned())).collect();
        let font = cache.sha.tilesets().iter().filter(|t| t.is_font()).nth(1).and_then(|t| jill_render::ShaFontTiles::from_tileset(t).ok());
        Some(Self { game, jn_ext, music: None, menu: None, previous: ActiveInput::new(), slot_names: Vec::new(), texts, font, hint: None, hold: false, turtle_wait: false, prev: None, frame_len: (0, 0), ending: None, level_msg: None, last_world: Vec::new(), demo: None, demo_key: false })
    }

    /// DOS `loadgame`: the saved board as is and, inside a level, the saved map as `tempname`. From the menu DOS then
    /// enters `play()` (initinv: health 6, type-0 items dropped); the in-game R key only redraws, keeping both.
    pub fn restore(data_dir: PathBuf, cache: &AssetCache, board: &[u8], map: Option<Vec<u8>>, in_game: bool) -> Option<Self> {
        let mut s = Self::load_map(data_dir, cache)?;
        let g = &mut s.game;
        g.saveboard = Some(board.to_vec());
        if !g.load_named(SAVENAME) {
            return None;
        }
        g.tempboard = map.map(|mut m| {
            repair_map_level(&mut m, g.pl.level);
            m
        });
        if in_game {
            g.dolevelsong();
            g.setorigin();
        } else {
            // jmenu RESTORE: setorigin(), drawboard() (touch tests, no updates), then play().
            g.setorigin();
            g.drawboard();
            g.start_play();
        }
        s.take_song();
        Some(s)
    }

    /// Enters `board` as level `level` the way a map door does.
    #[cfg(test)]
    pub(crate) fn enter_level_for_test(&mut self, board: &[u8], level: i16) -> bool {
        self.game.pl.level = level;
        self.game.newlevel = board.to_vec();
        self.game.do_newlevel();
        self.game.curlevel == board
    }

    /// Top left of the ending page on show, if any.
    #[cfg(test)]
    pub(crate) fn ending_at(&self) -> Option<(i32, i32)> {
        self.ending.map(|p| p.at)
    }

    /// The ported game state, for test setup.
    #[cfg(test)]
    pub(crate) fn game_mut(&mut self) -> &mut Game {
        &mut self.game
    }

    /// One DOS frame: input (held back after a text box), `play()`'s tick, then what the host must show or play.
    fn step(&mut self, input: &ActiveInput, result: &mut TickResult) {
        self.hold &= !input.is_empty();
        let (board, cam) = (self.game.curlevel.clone(), self.camera());
        let mut prev: Vec<_> = self.game.objs[..self.game.numobjs.max(0) as usize].iter().map(|o| (o.kind, o.x, o.y)).collect();
        self.game.purged.clear();
        let mut inp = if self.hold { Input::default() } else { Self::dos_input(input) };
        inp.key = u8::from(self.demo_key);
        self.game.play_tick(inp);
        // Pair objects across purgeobjs' compaction (an opened door's neighbour must not slide from its slot); none across a board change.
        drop_purged(&mut prev, &self.game.purged);
        let same_board = self.game.curlevel == board && !self.game.level_entered;
        self.prev = same_board.then_some((cam, prev));
        if self.game.level_entered {
            // putlevelmsg(0) on '!' back to the map, else putlevelmsg(pl.level).
            let level = if self.game.tempboard.is_none() { jill_core::MAP_LEVEL } else { i32::from(self.game.pl.level) };
            let lines = lookup_message_text(level, self.jn_ext);
            self.level_msg = (!lines.is_empty()).then_some(LevelMsg { lines, ticks: 0 });
        }
        if let Some(n) = self.game.textmsg.take() {
            self.hint = self.texts.iter().find(|(i, _)| *i as i16 == n).and_then(|(_, t)| HintBox::from_vcl_text(t));
        }
        self.take_song();
        result.sound_events = std::mem::take(&mut self.game.sounds).into_iter().map(|(pri, n)| SoundEvent::Vcl { index: jill_dos::voc_num(n), pri }).collect();
        if let Some(n) = self.demo {
            // play(1) ends when the macro stops (gameover = 1) or the game ends; dodemo then aborts or plays the next.
            if self.game.mac.is_none() || self.game.gameover != 0 {
                let aborted = self.game.macaborted;
                self.game.stopmac();
                if aborted || !self.start_demo(n + 1) {
                    result.transition = Some(ScreenTransition::StartMenu);
                }
            }
        } else if self.game.gameover == 2 {
            self.ending = self.page(200);
            if self.ending.is_none() {
                result.transition = Some(ScreenTransition::EpisodeComplete);
            }
        } else if self.game.gameover != 0 {
            result.transition = Some(ScreenTransition::StartMenu);
        }
    }

    /// Picks up a `*song`/`#song` request from the engine.
    fn take_song(&mut self) {
        if let Some((name, _restart)) = self.game.song_req.take() {
            self.music = Some(String::from_utf8_lossy(&name).into_owned());
        }
    }

    /// DOS input from the port's commands.
    fn dos_input(input: &ActiveInput) -> Input {
        let has = |c| input.contains(&c);
        Input {
            dx1: i16::from(has(InputCommand::MoveRight)) - i16::from(has(InputCommand::MoveLeft)),
            dy1: i16::from(has(InputCommand::Duck)) - i16::from(has(InputCommand::Up)),
            fire1: has(InputCommand::Jump),
            fire2: has(InputCommand::ThrowItem),
            key: 0,
        }
    }

    /// Copies the DOS player block into the status-bar state.
    fn sync_state(&self, state: &mut RuntimeState) {
        let pl = &self.game.pl;
        state.level = i32::from(pl.level);
        state.health = i32::from(pl.health);
        state.score = pl.score;
        state.inventory = pl.inv[..pl.numinv.clamp(0, 16) as usize].iter().filter_map(|&i| InventoryObject::from_index(i as u16)).collect();
        // The control panel relabels SHIFT/ALT for a transformed player (DOS bird9: FLAP / FIRE).
        state.player_form = match self.game.objs[0].kind {
            jill_dos::kinds::JILLBIRD => jill_core::PlayerForm::Firebird,
            jill_dos::kinds::JILLFISH => jill_core::PlayerForm::Fish,
            jill_dos::kinds::JILLFROG => jill_core::PlayerForm::Frog,
            _ => jill_core::PlayerForm::Jill,
        };
    }

    /// The engine's draw list as renderer commands in game-area coordinates.
    fn render(&self) -> Vec<RenderCommand> {
        let cam = self.camera();
        let mut out = vec![RenderCommand::FillRect { x: GAME_AREA_X, y: GAME_AREA_Y, width: GAME_AREA_W, height: GAME_AREA_H, color: 0 }];
        out.extend(self.game.draws.iter().flat_map(|d| draw_commands(d, cam, (0, 0), CLIP)));
        out
    }

    /// `pageview`'s page `counter`: the last CHECKPT with that counter, never object 0.
    fn page(&self, counter: i16) -> Option<EndPage> {
        let objs = &self.game.objs[..self.game.numobjs.max(0) as usize];
        let n = objs.iter().rposition(|o| o.kind == jill_dos::kinds::CHECKPT && o.counter == counter).filter(|&n| n >= 1)?;
        Some(EndPage { at: (objs[n].x.into(), objs[n].y.into()), next: objs[n].xd, ticks: 0, released: false })
    }

    /// One frame of the ending pages: a key after 18 frames turns the page; after the last comes the high-score table.
    fn tick_ending(&mut self, input: &ActiveInput) -> TickResult {
        let mut result = TickResult::empty();
        if let Some(p) = self.ending.as_mut() {
            p.ticks += 1;
            p.released |= input.is_empty();
            if p.ticks >= 18 && p.released && !input.is_empty() {
                let next = p.next;
                self.ending = if next == 0 { None } else { self.page(next) };
            }
        }
        match self.ending {
            Some(p) => result.commands = self.render_page(p.at),
            None => result.transition = Some(ScreenTransition::EpisodeComplete),
        }
        self.frame_len = (result.commands.len(), result.commands.len());
        result
    }

    /// A page: the board over the whole 320x200 screen with its top left at `at` (DOS `scrnxs` 20 x `scrnys` 13 cells).
    fn render_page(&self, at: (i32, i32)) -> Vec<RenderCommand> {
        let (w, h) = (jill_core::layout::SCREEN_WIDTH, 200);
        let clip = ClipRect { x: 0, y: 0, width: w, height: h };
        let cam = (at.0 + GAME_AREA_X, at.1 + GAME_AREA_Y);
        let mut out = vec![RenderCommand::FillRect { x: 0, y: 0, width: w, height: h, color: 0 }];
        out.extend(self.game.clone().compose_view(at.0, at.1, w as i32, 13 * 16).iter().flat_map(|(_, d)| draw_commands(d, cam, (0, 0), clip)));
        out
    }

    /// DOS view origin.
    fn camera(&self) -> (i32, i32) {
        (self.game.vp.x0.into(), self.game.vp.y0.into())
    }

    /// The playfield from a copy of the game, at camera `cam` and `width`, objects placed `phase` of the way from their last positions.
    fn compose(&self, cam: (i32, i32), width: u32, phase: f64) -> Vec<RenderCommand> {
        self.compose_at(cam, (GAME_AREA_X, GAME_AREA_Y), width, GAME_AREA_H, phase)
    }

    /// [`Self::compose`] for a `width` x `height` world area drawn with its top left at screen `origin`.
    fn compose_at(&self, cam: (i32, i32), origin: (i32, i32), width: u32, height: u32, phase: f64) -> Vec<RenderCommand> {
        let clip = ClipRect { x: origin.0, y: origin.1, width, height };
        let prev = self.prev.as_ref().map_or(&[][..], |(_, p)| p.as_slice());
        let mut out = vec![RenderCommand::FillRect { x: origin.0, y: origin.1, width, height, color: 0 }];
        // draw_command places world `cam` at GAME_AREA; shift it so `cam` lands on `origin`.
        let shifted = (cam.0 - (origin.0 - GAME_AREA_X), cam.1 - (origin.1 - GAME_AREA_Y));
        for (n, d) in self.game.clone().compose_view(cam.0, cam.1, width as i32, height as i32) {
            let o = usize::try_from(n).ok().and_then(|n| Some((self.game.objs.get(n)?, prev.get(n)?)));
            let banner = usize::try_from(n).ok().and_then(|n| self.game.objs.get(n)).filter(|o| o.kind == jill_dos::kinds::MAPDEMO);
            let delta = match o {
                // msg_mapdemo pins the banner to the view's top left (+16, +4); keep it on the view shown, not DOS's.
                _ if banner.is_some() => banner.map_or((0, 0), |b| (cam.0 + 16 - i32::from(b.x), cam.1 + 4 - i32::from(b.y))),
                Some((o, &(kind, px, py))) if kind == o.kind => {
                    let cur = (i32::from(o.x), i32::from(o.y));
                    let at = motion::position((px.into(), py.into()), cur, phase);
                    (at.0 - cur.0, at.1 - cur.1)
                }
                _ => (0, 0),
            };
            out.extend(draw_commands(&d, shifted, delta, clip));
        }
        out
    }

    /// The 75% zoom playfield: its HUD area (x, y, w, h; 16:9 when `wide`) and the world size shown in it at `scale`.
    fn zoom_geometry(wide: bool, scale: jill_core::ZoomScale) -> ((i32, i32, u32, u32), u32, u32) {
        let base_w = GAME_AREA_W + if wide { jill_render::WIDE_FRAMEBUFFER_WIDTH as u32 - jill_core::layout::SCREEN_WIDTH } else { 0 };
        let (w, h) = scale.view(base_w, GAME_AREA_H);
        ((GAME_AREA_X, GAME_AREA_Y, base_w, GAME_AREA_H), w, h)
    }

    /// World rect (x0, y0, w, h) the zoom shows around DOS camera `cam`: centred on the DOS view, kept inside the 128x64-cell map.
    fn zoom_view(&self, cam: (i32, i32), wide: bool, scale: jill_core::ZoomScale) -> (i32, i32, i32, i32) {
        let (_, w, h) = Self::zoom_geometry(wide, scale);
        let (w, h) = (w as i32, h as i32);
        let x = (cam.0 - (w - GAME_AREA_W as i32) / 2).clamp(0, (128 * 16 - w).max(0));
        let y = (cam.1 - (h - GAME_AREA_H as i32) / 2).clamp(0, (64 * 16 - h).max(0));
        (x, y, w, h)
    }

    /// Status-bar label for the board in play.
    fn level_label(&self) -> String {
        if self.game.tempboard.is_none() {
            if self.jn_ext.eq_ignore_ascii_case("JN2") { "0".into() } else { "MAP".into() }
        } else {
            self.game.pl.level.to_string()
        }
    }
}

/// Re-indexes last tick's object positions the way `purgeobjs` compacted the objects (`purged`: removed old indices, ascending).
fn drop_purged<T>(prev: &mut Vec<T>, purged: &[usize]) {
    for &i in purged.iter().rev() {
        if i < prev.len() {
            prev.remove(i);
        }
    }
}

/// [`draw_command`] plus, for text with a background colour, the glyph cells' fill (font pixel 3 is `bg`) under it.
fn draw_commands(d: &Draw, cam: (i32, i32), delta: (i32, i32), clip: ClipRect) -> impl Iterator<Item = RenderCommand> {
    let fill = match (d, draw_command(d, cam, delta, clip)) {
        (Draw::Text { text, font, bg, .. }, RenderCommand::DrawText { x, y, .. }) if *bg >= 0 => {
            let cell = if *font == 2 { 6 } else { 8 };
            let (x0, y0) = (x.max(clip.x), y.max(clip.y));
            let x1 = (x + cell * text.len() as i32).min(clip.x + clip.width as i32);
            let y1 = (y + cell).min(clip.y + clip.height as i32);
            (x1 > x0 && y1 > y0).then(|| RenderCommand::FillRect { x: x0, y: y0, width: (x1 - x0) as u32, height: (y1 - y0) as u32, color: *bg as u8 })
        }
        _ => None,
    };
    fill.into_iter().chain(std::iter::once(draw_command(d, cam, delta, clip)))
}

/// One engine draw at camera `cam`, moved by `delta`.
fn draw_command(d: &Draw, cam: (i32, i32), delta: (i32, i32), clip: ClipRect) -> RenderCommand {
    let (x0, y0) = (cam.0 - delta.0, cam.1 - delta.1);
    match d {
        Draw::Shape { sh, x, y } => blit(*sh, i32::from(*x) - x0, i32::from(*y) - y0, clip),
        Draw::Clipped { sh, x, y, bottom } => {
            // Rows from the clip top down to `bottom` (cam may be shifted to place a zoom playfield).
            let h = (GAME_AREA_Y + i32::from(*bottom) - cam.1 - clip.y).clamp(0, clip.height as i32) as u32;
            blit(*sh, i32::from(*x) - x0, i32::from(*y) - y0, ClipRect { height: h, ..clip })
        }
        Draw::Glyph { sh, x, y, fg } => RenderCommand::BlitGlyph {
            tileset: ((sh >> 8) & 0x3f) as u8,
            tile: sh & 0xff,
            x: GAME_AREA_X + i32::from(*x) - x0,
            y: GAME_AREA_Y + i32::from(*y) - y0,
            // fontcolor colour c prints as EGA (|c| & 7) + 8; the renderer adds the 8.
            color_index: (fg.unsigned_abs() & 7) as u8,
            clip: Some(clip),
        },
        Draw::Text { text, x, y, font, fg, .. } => RenderCommand::DrawText {
            text: String::from_utf8_lossy(text).into_owned(),
            x: GAME_AREA_X + i32::from(*x) - x0,
            y: GAME_AREA_Y + i32::from(*y) - y0,
            // DOS fontcolor: colour c prints as EGA (|c| & 7) + 8; the renderer adds the 8.
            color_index: (fg.unsigned_abs() & 7) as u8,
            // wprint font n is SHA tileset n: 1 = 8x8 (TEXT8), 2 = 6x6 (TEXT6).
            font: if *font == 2 { FontSize::Small } else { FontSize::Big },
        },
    }
}

/// One DOS shape word as a clipped blit (tileset = bits 8..13, opaque = 0x4000).
fn blit(sh: u16, gx: i32, gy: i32, clip: ClipRect) -> RenderCommand {
    RenderCommand::Blit {
        tileset: ((sh >> 8) & 0x3f) as u8,
        tile: sh & 0xff,
        x: GAME_AREA_X + gx,
        y: GAME_AREA_Y + gy,
        opaque: sh & 0x4000 != 0,
        clip: Some(clip),
    }
}

impl ScreenHandler for DosPlayScreen {
    fn tick(&mut self, input: &ActiveInput, state: &mut RuntimeState) -> TickResult {
        if self.ending.is_some() {
            self.prev = None;
            return self.tick_ending(input);
        }
        let mut result = TickResult::empty();
        self.prev = None;
        let fresh = |c| input.contains(&c) && !self.previous.contains(&c);
        if let Some(m) = self.level_msg.as_mut() {
            // donelevelmsg: Esc/Enter at once, any key after 2 s (clock / 18 > 1), alone after 4 s (> 3).
            m.ticks += 1;
            let any = input.iter().any(|c| !self.previous.contains(c));
            if fresh(InputCommand::Confirm) || fresh(InputCommand::Pause) || (m.ticks >= 36 && any) || m.ticks >= 72 {
                self.level_msg = None;
                self.hold = true;
            }
            self.previous.clone_from(input);
            self.sync_state(state);
            let mut commands = self.last_world.clone();
            let text = (!self.game.botmsg.is_empty()).then(|| (String::from_utf8_lossy(&self.game.botmsg).into_owned(), self.game.botcol as u8));
            let world = commands.len();
            commands.extend(render_level_status(state, &self.level_label(), text.as_ref()));
            if let Some(m) = &self.level_msg {
                commands.extend(render_level_message(&m.lines));
            }
            self.frame_len = (commands.len(), world);
            result.commands = commands;
            return result;
        }
        if self.demo.is_some() {
            // getmac(key): any key aborts (macabort 0); level messages and hints still show as in play().
            self.demo_key = input.iter().any(|c| !self.previous.contains(c));
            self.game.view_extra = state.view_zoom.then(|| self.zoom_view(self.camera(), state.view_wide, state.view_scale));
            self.step(input, &mut result);
            self.demo_key = false;
        } else if let Some(hint) = self.hint.as_mut() {
            if [InputCommand::Jump, InputCommand::ThrowItem, InputCommand::Confirm, InputCommand::Pause].into_iter().any(fresh) {
                self.hint = None;
                self.hold = true;
            } else if fresh(InputCommand::Duck) || fresh(InputCommand::Up) {
                hint.scroll_by(input.contains(&InputCommand::Duck));
            }
        } else if self.menu.is_some() {
            result.transition = step_control_menu(&mut self.menu, &self.previous, input, &state.text_input, &self.slot_names);
        } else if fresh(InputCommand::Help) {
            // play()'s F1: dotextmsg(1), the help text.
            self.hint = self.texts.iter().find(|(i, _)| *i == 1).and_then(|(_, t)| HintBox::from_vcl_text(t));
        } else if fresh(InputCommand::Save) {
            self.menu = Some(ControlMenu::new(ControlMenuKind::Save, false));
        } else if fresh(InputCommand::Restore) {
            self.menu = Some(ControlMenu::new(ControlMenuKind::Load, false));
        } else if fresh(InputCommand::Pause) || fresh(InputCommand::Quit) {
            self.menu = Some(ControlMenu::new(ControlMenuKind::Exit, input.contains(&InputCommand::Quit)));
        } else {
            if fresh(InputCommand::ToggleNoise) {
                state.noise_enabled = !state.noise_enabled;
            }
            if fresh(InputCommand::ToggleTurtle) {
                state.turtle_enabled = !state.turtle_enabled;
            }
            if fresh(InputCommand::ToggleGodMode) {
                state.invincible = !state.invincible;
            }
            self.game.invincible = state.invincible;
            self.game.cga = state.cga_display;
            self.game.view_extra = state.view_zoom.then(|| self.zoom_view(self.camera(), state.view_wide, state.view_scale));
            let idle = state.turtle_enabled && self.turtle_wait;
            self.turtle_wait = state.turtle_enabled && !idle;
            if !idle {
                self.step(input, &mut result);
            }
        }
        self.previous.clone_from(input);
        self.sync_state(state);
        result.commands = if self.level_msg.is_some() { self.last_world.clone() } else { self.render() };
        let world = result.commands.len();
        self.last_world = result.commands.clone();
        let text = (!self.game.botmsg.is_empty()).then(|| (String::from_utf8_lossy(&self.game.botmsg).into_owned(), self.game.botcol as u8));
        result.commands.extend(render_level_status(state, &self.level_label(), text.as_ref()));
        if let Some(hint) = &self.hint {
            result.commands.extend(render_hint_box(hint, self.font.as_ref()));
        }
        if let Some(menu) = &self.menu {
            result.commands.extend(render_control_menu(menu, &self.slot_names));
        }
        if let Some(m) = &self.level_msg {
            result.commands.extend(render_level_message(&m.lines));
        }
        self.frame_len = (result.commands.len(), world);
        result
    }

    fn intermediate_frame(&self, commands: &[RenderCommand], phase: f64, _run_direction: i32) -> Option<Vec<RenderCommand>> {
        let (cam0, _) = self.prev.as_ref()?;
        let prefix = commands.len().checked_sub(self.frame_len.0)?;
        let cam = motion::position(*cam0, self.camera(), phase);
        let mut out = commands[..prefix].to_vec();
        out.extend(self.compose(cam, GAME_AREA_W, phase));
        out.extend_from_slice(&commands[prefix + self.frame_len.1..]);
        Some(out)
    }

    fn widescreen_frame(&self, commands: &[RenderCommand], phase: f64, _run_direction: i32) -> Option<Vec<RenderCommand>> {
        if self.ending.is_some() {
            return None;
        }
        let prefix = commands.len().checked_sub(self.frame_len.0)?;
        let extra = jill_render::WIDE_FRAMEBUFFER_WIDTH as u32 - jill_core::layout::SCREEN_WIDTH;
        let width = GAME_AREA_W + extra;
        let cur = self.camera();
        let cam = self.prev.as_ref().map_or(cur, |(c, _)| motion::position(*c, cur, phase));
        let x = (cam.0 - extra as i32 / 2).clamp(0, (128 * 16 - width as i32).max(0));
        let mut out = wide_hud(&commands[..prefix], extra);
        out.extend(self.compose((x, cam.1), width, phase));
        out.extend(wide_hud(&commands[prefix + self.frame_len.1..], extra).into_iter().map(|c| widen_message_bar(c, extra)));
        Some(out)
    }

    fn zoom_frame(&self, commands: &[RenderCommand], phase: f64, wide: bool, scale: jill_core::ZoomScale) -> Option<jill_core::ZoomFrame> {
        if self.ending.is_some() {
            return None;
        }
        let prefix = commands.len().checked_sub(self.frame_len.0)?;
        let extra = if wide { jill_render::WIDE_FRAMEBUFFER_WIDTH as u32 - jill_core::layout::SCREEN_WIDTH } else { 0 };
        let cur = self.camera();
        let cam = self.prev.as_ref().map_or(cur, |(c, _)| motion::position(*c, cur, phase));
        let (play_rect, w, h) = Self::zoom_geometry(wide, scale);
        let (x, y, ..) = self.zoom_view(cam, wide, scale);
        let (under, over) = if wide {
            (wide_hud(&commands[..prefix], extra), wide_hud(&commands[prefix + self.frame_len.1..], extra).into_iter().map(|c| widen_message_bar(c, extra)).collect())
        } else {
            (commands[..prefix].to_vec(), commands[prefix + self.frame_len.1..].to_vec())
        };
        Some(jill_core::ZoomFrame { under, playfield: self.compose_at((x, y), (0, 0), w, h, phase), over, base_width: jill_core::layout::SCREEN_WIDTH + extra, play_rect, scale })
    }

    fn set_save_slot_names(&mut self, names: Vec<String>) {
        self.slot_names = names;
    }

    fn music_track(&self) -> Option<&str> {
        self.music.as_deref()
    }

    fn qa_player_position(&self) -> Option<(String, i32, i32)> {
        let board = if self.game.curlevel == TEMPNAME { "map".into() } else { String::from_utf8_lossy(&self.game.curlevel).into_owned() };
        Some((board, self.game.objs[0].x.into(), self.game.objs[0].y.into()))
    }

    fn snapshot_jn_bytes(&self, _state: &RuntimeState) -> Option<Vec<u8>> {
        Some(jn::saveboard(&self.game))
    }

    fn map_jn_bytes(&self) -> Option<Vec<u8>> {
        self.game.tempboard.clone()
    }

    fn is_world_map(&self) -> bool {
        self.game.tempboard.is_none()
    }
}

/// Older builds saved the map half with level -1; DOS always saves it with the stage's door number, so set that back.
fn repair_map_level(map: &mut [u8], level: i16) {
    let w = |m: &[u8], at: usize| m.get(at..at + 2).map(|b| i16::from_le_bytes([b[0], b[1]]));
    let Some(n) = w(map, 0x4000) else { return };
    let at = 0x4002 + n.max(0) as usize * 31;
    let has_door = |m: &[u8], lvl: i16| (0..n.max(0) as usize).any(|i| m.get(0x4002 + i * 31) == Some(&12) && w(m, 0x4002 + i * 31 + 19) == Some(lvl));
    match w(map, at) {
        Some(old) if level > 0 && old != level && !has_door(map, old) && has_door(map, level) => map[at..at + 2].copy_from_slice(&level.to_le_bytes()),
        _ => {}
    }
}

/// Whether `JILL_ENGINE=dos` selects this engine.
pub fn enabled() -> bool {
    std::env::var("JILL_ENGINE").is_ok_and(|v| v.eq_ignore_ascii_case("dos"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TEXT6 prints with wprint font 2, the 6x6 SHA font; TEXT8 with font 1, the 8x8 one.
    #[test]
    fn text6_uses_the_six_pixel_font() {
        let text = |font| Draw::Text { text: b"HI".to_vec(), x: 0, y: 0, font, fg: 15, bg: -1 };
        let size = |font| match draw_command(&text(font), (0, 0), (0, 0), CLIP) {
            RenderCommand::DrawText { font, .. } => font,
            other => panic!("{other:?}"),
        };
        assert_eq!((size(2), size(1)), (FontSize::Small, FontSize::Big));
    }

    /// DOS `fontcolor` prints colour c as (|c| & 7) + 8: 7 is white, 2 light green, 15 white (Ep3 ending's "Will You Marry Me?").
    #[test]
    fn text_colour_follows_dos_fontcolor() {
        let colour = |fg| match draw_command(&Draw::Text { text: b"A".to_vec(), x: 0, y: 0, font: 1, fg, bg: -1 }, (0, 0), (0, 0), CLIP) {
            RenderCommand::DrawText { color_index, .. } => color_index + 8,
            other => panic!("{other:?}"),
        };
        assert_eq!([7, 2, 15, 10, -3].map(colour), [15, 10, 15, 10, 11]);
    }

    /// A sign with background colour 0 (e.g. 3.JN1 objects 103-105) paints its glyph cells black under the letters.
    #[test]
    fn text_background_fills_the_glyph_cells() {
        let sign = |bg| draw_commands(&Draw::Text { text: b"HI".to_vec(), x: 10, y: 20, font: 2, fg: 7, bg }, (0, 0), (0, 0), CLIP).collect::<Vec<_>>();
        assert_eq!(sign(-1).len(), 1);
        let filled = sign(0);
        assert!(matches!(filled[0], RenderCommand::FillRect { width: 12, height: 6, color: 0, .. }), "{filled:?}");
        assert!(matches!(filled[1], RenderCommand::DrawText { .. }));
    }

    /// An opened door purged from the middle: its neighbour keeps its own last position, so in-between frames do not slide it (doors6).
    #[test]
    fn old_map_save_level_is_set_to_the_stage_door() {
        let mut m = vec![0u8; 0x4002 + 2 * 31 + 70];
        m[0x4000] = 2;
        for (i, c) in [0i16, 9].iter().enumerate() {
            m[0x4002 + i * 31] = 12;
            m[0x4002 + i * 31 + 19..][..2].copy_from_slice(&c.to_le_bytes());
        }
        let at = 0x4002 + 2 * 31;
        m[at..at + 2].copy_from_slice(&(-1i16).to_le_bytes());
        super::repair_map_level(&mut m, 9);
        assert_eq!(i16::from_le_bytes([m[at], m[at + 1]]), 9);
        m[at..at + 2].copy_from_slice(&0i16.to_le_bytes());
        super::repair_map_level(&mut m, 9);
        assert_eq!(i16::from_le_bytes([m[at], m[at + 1]]), 0, "a valid map level stays");
    }

    #[test]
    fn purged_objects_do_not_shift_interpolation_pairs() {
        let mut prev = vec![(0, 1264, 536), (24, 1280, 544), (24, 1312, 544), (24, 1344, 544)];
        super::drop_purged(&mut prev, &[1]);
        assert_eq!(prev, vec![(0, 1264, 536), (24, 1312, 544), (24, 1344, 544)]);
        super::drop_purged(&mut prev, &[0, 2, 9]);
        assert_eq!(prev, vec![(24, 1312, 544)]);
    }
}
