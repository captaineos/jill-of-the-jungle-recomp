//! Episode-select launcher shown over the title screen at startup.
//!
//! The original trilogy shipped one program per episode and offered a menu
//! to pick between them. This panel plays that role: the episode whose data
//! is loaded runs at once, and choosing another installed episode restarts
//! this program on that episode's folder, so all three play natively. With
//! `JILL_LAUNCH_DOS` set (and DOSBox found) the other episodes start the
//! original DOS programs instead, for side-by-side comparison.

use std::path::{Path, PathBuf};
use std::process::Command;

use std::sync::Arc;

use jill_core::layout::BLOCK_SIZE_I;
use jill_core::{ActiveInput, FontSize, InputCommand, RenderCommand};
use jill_data::DataDirectory;
use jill_data::dma::DmaFile;
use jill_data::episode::Episode;
use jill_data::jn::JnFile;
use jill_data::sha::ShaFile;

/// Episode titles as the trilogy names them.
const TITLES: [&str; 3] = [
    "JILL OF THE JUNGLE",
    "JILL GOES UNDERGROUND",
    "JILL SAVES THE PRINCE",
];

/// How one launcher row would start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Launch {
    /// The loaded episode, played by this port.
    Native,
    /// Another installed episode, played by this port after a restart on
    /// its folder.
    Switch {
        /// Episode data folder.
        dir: PathBuf,
    },
    /// The original DOS program `exe` inside `dir`, run in DOSBox.
    Dos {
        /// Episode data folder.
        dir: PathBuf,
        /// DOS executable inside `dir` (for example `JILL2.EXE`).
        exe: String,
    },
    /// Episode data was not found.
    Missing,
}

/// One episode row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EpisodeEntry {
    /// Episode number, 1 to 3.
    pub(crate) number: u8,
    /// How it starts.
    pub(crate) launch: Launch,
}

/// DOSBox program and configuration used for DOS episodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Dosbox {
    /// `dosbox.exe` path.
    pub(crate) exe: PathBuf,
    /// Optional `.conf` passed with `--conf`.
    pub(crate) conf: Option<PathBuf>,
}

impl Dosbox {
    /// Finds DOSBox from `JILL_DOSBOX` (and `JILL_DOSBOX_CONF`), or
    /// the default DOSBox Staging install. The launcher script sets both.
    pub(crate) fn locate() -> Option<Self> {
        let exe = std::env::var_os("JILL_DOSBOX")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("ProgramFiles")
                    .map(|dir| PathBuf::from(dir).join("DOSBox Staging").join("dosbox.exe"))
            })
            .filter(|path| path.is_file())?;
        let conf = std::env::var_os("JILL_DOSBOX_CONF")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .filter(|path| path.is_file());
        Some(Self { exe, conf })
    }

    /// Starts `exe` from `dir` in DOSBox, detached from this process.
    pub(crate) fn spawn(&self, dir: &Path, exe: &str) -> std::io::Result<()> {
        let mut command = Command::new(&self.exe);
        command.arg("--noprimaryconf").arg("--nolocalconf");
        if let Some(conf) = &self.conf {
            command.arg("--conf").arg(conf);
            if let Some(conf_dir) = conf.parent() {
                command.current_dir(conf_dir);
            }
        }
        command.arg(dir.join(exe)).spawn().map(drop)
    }
}

/// Request from the launcher to the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LauncherAction {
    /// Close the launcher and play the loaded episode.
    PlayNative,
    /// Restart this program on another episode's folder.
    SwitchEpisode {
        /// Episode data folder.
        dir: PathBuf,
        /// Episode number, needed when one folder holds the whole trilogy.
        number: u8,
    },
    /// Start a DOS episode in DOSBox and close the port.
    RunDos {
        /// Episode data folder.
        dir: PathBuf,
        /// DOS executable inside `dir`.
        exe: String,
    },
    /// Open the settings panel over the loader.
    Settings,
    /// Quit.
    Quit,
}

/// Loader card index of the settings card (after the three episodes).
const SETTINGS_CARD: usize = 3;
/// Thumbnail size in framebuffer pixels.
const THUMB_W: usize = 80;
/// Thumbnail height in framebuffer pixels.
const THUMB_H: usize = 60;
/// Card size and positions (2 x 2 grid on the 320 x 200 screen).
const CARD_W: u32 = 148;
/// Card height.
const CARD_H: u32 = 86;
/// Left edges of the two card columns.
const CARD_X: [i32; 2] = [8, 164];
/// Top edges of the two card rows.
const CARD_Y: [i32; 2] = [24, 112];
/// Loader palette: woven background browns, card interior, frames.
const WEAVE: [u8; 4] = [24, 71, 78, 63];
/// Card interior colour.
const CARD_FILL: u8 = 63;
/// Unselected frame colour.
const FRAME: u8 = 21;
/// Selected frame colour.
const FRAME_SELECTED: u8 = 14;

/// A card picture in VGA palette indices.
#[derive(Clone)]
struct Thumb {
    /// Row-major palette indices.
    pixels: Arc<[u8]>,
    /// Width in pixels.
    w: usize,
    /// Height in pixels.
    h: usize,
}

/// Launcher state.
pub(crate) struct EpisodeLauncher {
    /// One card per episode.
    entries: Vec<EpisodeEntry>,
    /// Thumbnail per entry, when its data loads.
    thumbnails: Vec<Option<Thumb>>,
    /// Woven background, built once.
    background: Arc<[u8]>,
    /// Highlighted card; [`SETTINGS_CARD`] is the settings card.
    selected: usize,
    /// Pad commands held in the previous sample, for press edges.
    controller_held: ActiveInput,
}

impl EpisodeLauncher {
    /// Builds the cards for the loaded episode and its installed siblings,
    /// rendering each installed episode's thumbnail from its own data.
    /// `dos` makes the other episodes start their DOS programs in DOSBox
    /// (when present) instead of this port.
    pub(crate) fn discover(data_dir: &Path, loaded: &Episode, dos: bool) -> Self {
        let mut thumbnails = Vec::new();
        let entries = (1..=3)
            .map(|number| {
                let dir = if number == loaded.number {
                    Some(data_dir.to_path_buf())
                } else {
                    episode_dir(data_dir, loaded, number)
                };
                thumbnails.push(dir.as_deref().and_then(|dir| thumbnail(dir, number)));
                let launch = if number == loaded.number {
                    Launch::Native
                } else {
                    match dir {
                        Some(dir) => match dos_executable(&dir, number) {
                            Some(exe) if dos => Launch::Dos { dir, exe },
                            _ => Launch::Switch { dir },
                        },
                        None => Launch::Missing,
                    }
                };
                EpisodeEntry { number, launch }
            })
            .collect();
        let mut launcher = Self::with_entries(entries, loaded.number);
        launcher.thumbnails = thumbnails;
        launcher
    }

    /// Builds a launcher from explicit cards, highlighting episode `loaded`.
    pub(crate) fn with_entries(entries: Vec<EpisodeEntry>, loaded: u8) -> Self {
        let selected = entries
            .iter()
            .position(|entry| entry.number == loaded)
            .unwrap_or(0);
        Self {
            thumbnails: vec![None; entries.len()],
            entries,
            background: woven_background(),
            selected,
            controller_held: ActiveInput::new(),
        }
    }

    /// Handles one keyboard or pad press. Arrows move around the 2 x 2
    /// grid, Enter / Jump starts the card, Esc quits.
    pub(crate) fn input(&mut self, command: InputCommand) -> Option<LauncherAction> {
        match command {
            InputCommand::Up | InputCommand::Duck => self.selected ^= 2,
            InputCommand::MoveLeft | InputCommand::MoveRight => self.selected ^= 1,
            InputCommand::Pause => return Some(LauncherAction::Quit),
            InputCommand::Confirm | InputCommand::Jump => {
                let card = self.entries.get(self.selected).filter(|_| self.selected != SETTINGS_CARD);
                let Some(entry) = card else {
                    return Some(LauncherAction::Settings);
                };
                return match &entry.launch {
                    Launch::Native => Some(LauncherAction::PlayNative),
                    Launch::Switch { dir } => Some(LauncherAction::SwitchEpisode { dir: dir.clone(), number: entry.number }),
                    Launch::Dos { dir, exe } => {
                        Some(LauncherAction::RunDos { dir: dir.clone(), exe: exe.clone() })
                    }
                    Launch::Missing => None,
                };
            }
            _ => {}
        }
        None
    }

    /// Handles a pad sample, acting on newly pressed commands only.
    pub(crate) fn controller_input(&mut self, active: ActiveInput) -> Option<LauncherAction> {
        let press = [
            InputCommand::Pause,
            InputCommand::Confirm,
            InputCommand::Jump,
            InputCommand::Up,
            InputCommand::Duck,
            InputCommand::MoveLeft,
            InputCommand::MoveRight,
        ]
        .into_iter()
        .find(|input| active.contains(input) && !self.controller_held.contains(input));
        self.controller_held = active;
        self.input(press?)
    }

    /// Draws the full 320 x 200 loader screen, modelled on the Epic
    /// MegaGames trilogy loader: woven backdrop, title, and framed cards
    /// with a picture of each episode.
    pub(crate) fn draw(&self) -> Vec<RenderCommand> {
        let mut commands = vec![
            RenderCommand::Pixels {
                x: 0,
                y: 0,
                width: 320,
                height: 200,
                pixels: Arc::clone(&self.background),
            },
            RenderCommand::FillRect { x: 92, y: 4, width: 136, height: 15, color: 0 },
            text("EPIC MEGAGAMES", 104, 8, 3, FontSize::Big),
        ];
        for card in 0..4 {
            let x = CARD_X[card & 1];
            let y = CARD_Y[card >> 1];
            let selected = card == self.selected;
            let frame = if selected { FRAME_SELECTED } else { FRAME };
            commands.push(RenderCommand::FillRect { x: x + 3, y: y + 3, width: CARD_W, height: CARD_H, color: 0 });
            commands.push(RenderCommand::FillRect { x, y, width: CARD_W, height: CARD_H, color: frame });
            commands.push(RenderCommand::FillRect { x: x + 2, y: y + 2, width: CARD_W - 4, height: CARD_H - 4, color: CARD_FILL });
            let thumb = self.entries.get(card).and_then(|_| self.thumbnails.get(card).cloned().flatten());
            let (tw, th) = thumb.as_ref().map_or((THUMB_W, THUMB_H), |t| (t.w, t.h));
            let thumb_x = x + (CARD_W as i32 - tw as i32) / 2;
            let thumb_y = y + 5 - (th as i32 - THUMB_H as i32) / 2;
            commands.push(RenderCommand::FillRect {
                x: thumb_x - 1, y: thumb_y - 1,
                width: tw as u32 + 2, height: th as u32 + 2, color: frame,
            });
            let (name, status, playable) = match self.entries.get(card) {
                Some(entry) => {
                    match thumb {
                        Some(t) => commands.push(RenderCommand::Pixels {
                            x: thumb_x, y: thumb_y,
                            width: t.w as u16, height: t.h as u16, pixels: t.pixels,
                        }),
                        None => commands.push(RenderCommand::FillRect {
                            x: thumb_x, y: thumb_y,
                            width: THUMB_W as u32, height: THUMB_H as u32, color: 0,
                        }),
                    }
                    let status = match entry.launch {
                        Launch::Native | Launch::Switch { .. } => "PLAY",
                        Launch::Dos { .. } => "DOS VERSION",
                        Launch::Missing => "NOT INSTALLED",
                    };
                    (format!("{}. {}", entry.number, title(entry.number)), status, entry.launch.playable())
                }
                None => {
                    commands.push(RenderCommand::FillRect {
                        x: thumb_x, y: thumb_y,
                        width: THUMB_W as u32, height: THUMB_H as u32, color: 0,
                    });
                    commands.push(text("?", thumb_x + 36, thumb_y + 22, 3, FontSize::Big));
                    ("SETTINGS".to_owned(), "F2   ESC QUITS", true)
                }
            };
            let center = |value: &str| x + (CARD_W as i32 - value.len() as i32 * 6) / 2;
            commands.push(text(&name, center(&name), y + 69, if playable { 7 } else { 0 }, FontSize::Small));
            commands.push(text(status, center(status), y + 77, if selected { 6 } else { 3 }, FontSize::Small));
        }
        commands
    }
}

/// Woven brown backdrop in the spirit of the trilogy loader: alternating
/// 4 x 4 over/under blocks with a lit edge, tiled across the screen.
fn woven_background() -> Arc<[u8]> {
    let mut pixels = vec![0u8; 320 * 200];
    for y in 0..200 {
        for x in 0..320 {
            let (cell_x, cell_y) = (x / 4, y / 4);
            let (in_x, in_y) = (x % 4, y % 4);
            let horizontal = (cell_x + cell_y) % 2 == 0;
            let along = if horizontal { in_y } else { in_x };
            pixels[y * 320 + x] = match along {
                0 => WEAVE[2],
                3 => WEAVE[0],
                _ if (x + y) % 7 == 0 => WEAVE[3],
                _ => WEAVE[1],
            };
        }
    }
    pixels.into()
}

/// World-pixel origin of each episode's thumbnail on its INTRO board: the
/// title-screen scene (jungle tree, lava cave, castle at sunset), sampled
/// at half size from a 160 x 120 window.
const THUMB_ORIGIN: [(usize, usize); 3] = [(1824, 880), (1888, 880), (1880, 876)];

/// Renders episode `number`'s thumbnail from its own SHA, DMA and INTRO
/// board, or `None` when any of them is missing or unreadable.
fn thumbnail(dir: &Path, number: u8) -> Option<Thumb> {
    let episode = Episode::from_number(number)?;
    let data = DataDirectory::new(dir.to_path_buf());
    let read = |name: &str| -> Option<Vec<u8>> {
        std::fs::read(data.resolve_path_case_insensitive(name).ok()?).ok()
    };
    let sha = ShaFile::from_bytes(read(episode.sha)?).ok()?;
    let dma = DmaFile::from_bytes(read("JILL.DMA")?).ok()?;
    let jn = JnFile::from_bytes(read(&episode.intro_jn())?).ok()?;
    let (origin_x, origin_y) = THUMB_ORIGIN[usize::from(number - 1)];
    let (full_w, full_h) = (THUMB_W * 2, THUMB_H * 2);
    let mut full = vec![0u8; full_w * full_h];
    let block = BLOCK_SIZE_I as usize;
    for cell_x in origin_x / block..=(origin_x + full_w) / block {
        for cell_y in origin_y / block..=(origin_y + full_h) / block {
            let Some(code) = jn.background().map_code(cell_x, cell_y) else { continue };
            let Some(entry) = dma.get_by_map_code(code) else { continue };
            let Some(tile) = sha
                .tilesets()
                .iter()
                .find(|set| set.entry_index() == usize::from(entry.tileset()))
                .and_then(|set| set.tiles().get(usize::from(entry.tile())))
            else {
                continue;
            };
            let (w, h) = (usize::from(tile.width()), usize::from(tile.height()));
            for ty in 0..h {
                for tx in 0..w {
                    let px = (cell_x * block + tx) as isize - origin_x as isize;
                    let py = (cell_y * block + ty) as isize - origin_y as isize;
                    if px < 0 || py < 0 || px >= full_w as isize || py >= full_h as isize {
                        continue;
                    }
                    if let Some(&color) = tile.indexed_pixels().get(ty * w + tx) {
                        full[py as usize * full_w + px as usize] = color;
                    }
                }
            }
        }
    }
    let mut small = vec![0u8; THUMB_W * THUMB_H];
    for y in 0..THUMB_H {
        for x in 0..THUMB_W {
            small[y * THUMB_W + x] = full[(y * 2) * full_w + x * 2];
        }
    }
    Some(Thumb { pixels: small.into(), w: THUMB_W, h: THUMB_H })
}

impl Launch {
    /// Whether choosing this row starts something.
    fn playable(&self) -> bool {
        matches!(self, Self::Native | Self::Dos { .. })
    }
}

/// Trilogy title of episode `number`.
fn title(number: u8) -> &'static str {
    TITLES[usize::from(number.clamp(1, 3) - 1)]
}

/// Finds episode `number`'s folder: `JILL_EPISODE<n>_DIR`, or a sibling of
/// the loaded folder named like it with the episode digit (`D:\Jill` beside
/// `D:\Jill2` and `D:\Jill3`). The folder must hold that episode's SHA.
fn episode_dir(data_dir: &Path, loaded: &Episode, number: u8) -> Option<PathBuf> {
    let wanted = Episode::from_number(number)?;
    let candidate = std::env::var_os(format!("JILL_EPISODE{number}_DIR"))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| has_file(data_dir, wanted.sha).then(|| data_dir.to_path_buf()))
        .or_else(|| sibling_dir(data_dir, loaded.number, number))?;
    has_file(&candidate, wanted.sha).then_some(candidate)
}

/// `D:\Jill` (episode 1) to `D:\Jill2`; `D:\Jill2` to `D:\Jill` or `D:\Jill3`.
fn sibling_dir(data_dir: &Path, loaded: u8, number: u8) -> Option<PathBuf> {
    let name = data_dir.file_name()?.to_string_lossy().into_owned();
    let stem = name
        .strip_suffix(char::from(b'0' + loaded))
        .filter(|_| loaded > 1)
        .unwrap_or(&name);
    let sibling = if number == 1 { stem.to_owned() } else { format!("{stem}{number}") };
    Some(data_dir.with_file_name(sibling))
}

/// The DOS program for episode `number` in `dir`, if present: `JILL<n>.EXE`, or the trilogy's `JJFILE<n>.EXE`.
fn dos_executable(dir: &Path, number: u8) -> Option<String> {
    let name = if number == 1 { String::from("JILL.EXE") } else { format!("JILL{number}.EXE") };
    [name, format!("JJFILE{number}.EXE")].into_iter().find(|n| has_file(dir, n))
}

/// Case-insensitive file presence check.
fn has_file(dir: &Path, name: &str) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().eq_ignore_ascii_case(name))
    })
}

/// Builds a text command.
fn text(value: &str, x: i32, y: i32, color_index: u8, font: FontSize) -> RenderCommand {
    RenderCommand::DrawText { text: value.to_owned(), x, y, color_index, font }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jill_data::episode;

    /// Temporary folder removed on drop.
    struct Temp(PathBuf);

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Siblings are found by name and validated by their SHA; the loaded
    /// episode plays at once, the others by a restart on their folder, or
    /// in DOSBox when DOS rows are asked for.
    #[test]
    fn discovers_sibling_episode_folders() {
        let root = std::env::temp_dir().join(format!("jill-launcher-{}", std::process::id()));
        let _guard = Temp(root.clone());
        for (dir, files) in [("Jill", ["JILL1.SHA", "JILL.EXE"]), ("Jill2", ["JILL2.SHA", "JILL2.EXE"])] {
            std::fs::create_dir_all(root.join(dir)).expect("dir");
            for file in files {
                std::fs::write(root.join(dir).join(file), b"x").expect("file");
            }
        }
        let launcher = EpisodeLauncher::discover(&root.join("Jill"), &episode::JILL1, false);
        assert_eq!(launcher.entries[0].launch, Launch::Native);
        assert_eq!(launcher.entries[1].launch, Launch::Switch { dir: root.join("Jill2") });
        assert_eq!(launcher.entries[2].launch, Launch::Missing);
        let dos = EpisodeLauncher::discover(&root.join("Jill"), &episode::JILL1, true);
        assert_eq!(
            dos.entries[1].launch,
            Launch::Dos { dir: root.join("Jill2"), exe: String::from("JILL2.EXE") }
        );
        assert_eq!(
            sibling_dir(&root.join("Jill2"), 2, 1),
            Some(root.join("Jill"))
        );
    }

    /// The 2 x 2 grid moves with the arrows; only playable cards act and
    /// the fourth card opens settings.
    #[test]
    fn navigation_and_actions() {
        let mut launcher = EpisodeLauncher::with_entries(
            vec![
                EpisodeEntry { number: 1, launch: Launch::Native },
                EpisodeEntry { number: 2, launch: Launch::Missing },
                EpisodeEntry { number: 3, launch: Launch::Switch { dir: PathBuf::from("J3") } },
            ],
            1,
        );
        assert_eq!(launcher.input(InputCommand::Confirm), Some(LauncherAction::PlayNative));
        launcher.input(InputCommand::MoveRight);
        assert_eq!(launcher.input(InputCommand::Jump), None);
        launcher.input(InputCommand::Duck);
        assert_eq!(launcher.input(InputCommand::Confirm), Some(LauncherAction::Settings));
        launcher.input(InputCommand::MoveLeft);
        assert_eq!(
            launcher.input(InputCommand::Confirm),
            Some(LauncherAction::SwitchEpisode { dir: PathBuf::from("J3"), number: 3 })
        );
        launcher.input(InputCommand::Up);
        assert_eq!(launcher.selected, 0);
        assert_eq!(launcher.input(InputCommand::Pause), Some(LauncherAction::Quit));
        assert!(launcher.draw().len() > 10);
    }

    /// Pad presses act on edges only.
    #[test]
    fn pad_presses_act_on_edges() {
        let mut launcher = EpisodeLauncher::with_entries(
            vec![EpisodeEntry { number: 1, launch: Launch::Native }],
            1,
        );
        let mut held = ActiveInput::new();
        held.insert(InputCommand::Jump);
        assert_eq!(launcher.controller_input(held.clone()), Some(LauncherAction::PlayNative));
        assert_eq!(launcher.controller_input(held.clone()), None);
        assert_eq!(launcher.controller_input(ActiveInput::new()), None);
        assert_eq!(launcher.controller_input(held), Some(LauncherAction::PlayNative));
    }
}
