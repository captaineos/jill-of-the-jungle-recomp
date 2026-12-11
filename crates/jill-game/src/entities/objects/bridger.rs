//! Bridger entity (JN object type 26, DOS name `BRIDGER`).
//!
//! The DOS object name table (in the game executable) names type 26
//! `BRIDGER`; the Java reference treated it as a "toggle wall" that never
//! touched the map. Measured on the DOS game by reading the live object
//! table and background map (`work/obj_probe_dos.py`, Episode 1 board 3
//! probes brg2-brg4, board 9 probes brg5-brg6):
//!
//! - a bridger is invisible and never moves; its `counter` is the link id
//!   that switches (type 32) and buttons (type 52) fire, and its record is
//!   never changed (the map holds the effect);
//! - its build tile depends on its direction: `BRIDGE` (0x1B0) when it walks
//!   sideways, `ELEVBOT` (0x8C, a gate) when it walks up or down; both codes
//!   are the same in all three episodes;
//! - on a matching trigger it looks at its own map cell and walks from it in
//!   the direction (`x_speed`, `y_speed`) over the run of cells equal to
//!   that starting cell, stopping at the first different one:
//!   - if the run is its build tile it removes it: each cell takes the code
//!     of its neighbour at (`x + y_speed`, `y + x_speed`), i.e. the cell
//!     below a rightward bridge, above a leftward one, right of a downward
//!     gate (Episode 1 board 3: `BRIDGE` columns 9..=18 became the empty
//!     cells below; board 6: two `ELEVBOT` gates became `REDHINT2` and empty,
//!     each copying the cell to its right; Episode 2 board 17 likewise);
//!     when that neighbour is itself the build tile the cell becomes empty
//!     instead (Episode 3 board 1, probe sw3-1b: the left column of a
//!     nine-wide gate, whose right neighbour is gate, opened to empty);
//!   - otherwise it builds: the run becomes its build tile (Episode 1 board
//!     9: empty columns 67 down to 59 became `BRIDGE`, stopping at `RGC`;
//!     Episode 2 board 15: `REDHINT2` rows 33..=34 became an `ELEVBOT` gate,
//!     stopping at the `REDB` floor);
//! - a second trigger therefore undoes the first (switch up built the board
//!   9 bridge, switch down removed it again);
//! - DOS applies the edit on the trigger tick; the port applies it on the
//!   bridger's next update, one tick later. DOS also leaves the old tiles on
//!   screen until something repaints them; the port redraws at once.
//!
//! Cells whose map code the port cannot see (special background entities
//! such as spikes or lava) end a walk, as does the map edge.

use jill_core::layout::BLOCK_SIZE_I;
use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload, MessageType,
    ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use jill_data::jn::JnObject;

use crate::asset_cache::AssetCache;

/// Map code of the `BRIDGE` tile a sideways bridger builds.
pub const BRIDGE_MAP_CODE: u16 = 0x1B0;
/// Map code of the `ELEVBOT` gate an upright bridger builds.
pub const GATE_MAP_CODE: u16 = 0x8C;
/// Map code of an empty cell.
const EMPTY_MAP_CODE: u16 = 0;
/// Longest run one bridger edits (the map is 128 cells wide).
const MAX_RUN: i32 = 128;

/// An invisible map editor fired by switches and buttons.
pub struct BridgerEntity {
    /// World x in pixels.
    x: i32,
    /// World y in pixels.
    y: i32,
    /// Walk direction in cells (the signs of the authored speeds).
    step: (i32, i32),
    /// Trigger link id (the JN `counter`).
    link_id: i32,
    /// Triggers received since the last update.
    pending: u32,
    /// Source record, re-emitted unchanged.
    origin: JnObject,
}

impl BridgerEntity {
    /// Builds a bridger from its JN record.
    pub fn new(item: &JnObject, _cache: &AssetCache) -> Self {
        Self {
            x: i32::from(item.x()),
            y: i32::from(item.y()),
            step: (i32::from(item.x_speed().signum()), i32::from(item.y_speed().signum())),
            link_id: i32::from(item.counter()),
            pending: 0,
            origin: item.clone(),
        }
    }

    /// The map edits one trigger makes on `backgrounds`: `(column, row, new
    /// map code)` for each cell, in walk order.
    fn edits(&self, backgrounds: &BackgroundGrid) -> Vec<(i32, i32, u16)> {
        let code_at = |c: i32, r: i32| -> Option<u16> {
            if c < 0 || r < 0 {
                return None;
            }
            backgrounds.get(c as usize, r as usize)?.dma_map_code()
        };
        let (mut c, mut r) = (self.x.div_euclid(BLOCK_SIZE_I), self.y.div_euclid(BLOCK_SIZE_I));
        let Some(start) = code_at(c, r) else {
            return Vec::new();
        };
        let (dx, dy) = self.step;
        let build = if dy != 0 { GATE_MAP_CODE } else { BRIDGE_MAP_CODE };
        let mut out = Vec::new();
        for _ in 0..MAX_RUN {
            if code_at(c, r) != Some(start) {
                break;
            }
            let new_code = if start == build {
                // A neighbour that is itself the build tile leaves the cell
                // empty (Episode 3 board 1, probe sw3-1b).
                match code_at(c + dy, r + dx) {
                    Some(code) if code != build => code,
                    _ => EMPTY_MAP_CODE,
                }
            } else {
                build
            };
            out.push((c, r, new_code));
            if self.step == (0, 0) {
                break;
            }
            c += dx;
            r += dy;
        }
        out
    }
}

impl ObjectEntity for BridgerEntity {
    /// Applies a pending trigger by sending the map edits.
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        // Two triggers in one tick cancel out; edits land after this update.
        let fire = self.pending % 2 == 1;
        self.pending = 0;
        if !fire {
            return;
        }
        for (cell_x, cell_y, map_code) in self.edits(backgrounds) {
            dispatcher.send(
                MessageType::Background,
                MessagePayload::ReplaceBackground {
                    cell_x,
                    cell_y,
                    map_code,
                },
            );
        }
    }

    /// Bridgers are invisible.
    fn draw(&self) -> Option<RenderCommand> {
        None
    }

    /// Bridgers ignore Jill.
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// Bridgers cannot be destroyed.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// An empty box at the bridger's cell.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, 0, 0)
    }

    /// Kept out of the projectile pass.
    fn is_decorative(&self) -> bool {
        true
    }

    /// Answers triggers anywhere on the board, as in DOS.
    fn always_active(&self) -> bool {
        true
    }

    /// The record is never changed (the map carries the effect).
    fn snapshot(&self) -> Option<JnObject> {
        Some(self.origin.clone())
    }

    /// Arms the bridger when the link id matches.
    fn receive_trigger(&mut self, link_id: i32) {
        if link_id == self.link_id {
            self.pending += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jill_core::{BackgroundEntity, MessageHandler};
    use std::sync::{Arc, Mutex};

    /// A background cell reporting a map code (`None` = unknown).
    struct Cell(Option<u16>);
    impl BackgroundEntity for Cell {
        fn draw(&self, _: i32, _: i32) -> Option<RenderCommand> {
            None
        }
        fn update(&mut self, _: i32, _: i32, _: &mut MessageDispatcher) {}
        fn on_player_touch(&mut self, _: &mut dyn ObjectEntity, _: &mut MessageDispatcher) {}
        fn is_passthrough(&self) -> bool {
            true
        }
        fn is_climbable(&self) -> bool {
            false
        }
        fn is_stair(&self) -> bool {
            false
        }
        fn dma_map_code(&self) -> Option<u16> {
            self.0
        }
    }

    /// Records sent background edits.
    struct Recorder(Arc<Mutex<Vec<(i32, i32, u16)>>>);
    impl MessageHandler for Recorder {
        fn handle(&mut self, _: MessageType, payload: &MessagePayload) {
            if let MessagePayload::ReplaceBackground { cell_x, cell_y, map_code } = *payload {
                self.0.lock().unwrap().push((cell_x, cell_y, map_code));
            }
        }
    }

    /// A 128 x 64 grid of empty cells with `set` overrides.
    fn grid(set: &[(i32, i32, Option<u16>)]) -> BackgroundGrid {
        let rows = (0..64)
            .map(|r| {
                (0..128)
                    .map(|c| {
                        let code = set
                            .iter()
                            .find(|&&(x, y, _)| x == c && y == r)
                            .map_or(Some(EMPTY_MAP_CODE), |&(_, _, code)| code);
                        Box::new(Cell(code)) as Box<dyn BackgroundEntity>
                    })
                    .collect()
            })
            .collect();
        BackgroundGrid::new(rows)
    }

    /// Runs one update after `triggers` and returns the edits it sent.
    fn fire(bridger: &mut BridgerEntity, grid: &BackgroundGrid, triggers: &[i32]) -> Vec<(i32, i32, u16)> {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let mut dispatcher = MessageDispatcher::new();
        dispatcher.subscribe(MessageType::Background, Box::new(Recorder(Arc::clone(&buf))));
        for &t in triggers {
            bridger.receive_trigger(t);
        }
        bridger.update(&ActiveInput::default(), &RuntimeState::new(), grid, &mut dispatcher);
        let out = buf.lock().unwrap().clone();
        out
    }

    /// Reproduces DOS probe brg5 (Episode 1 board 9): from empty column 67
    /// heading left it builds BRIDGE over columns 67..=59 and stops at the
    /// `RGC` tile in column 58.
    #[test]
    fn bridger_builds_over_empty_cells_like_dos() {
        let g = grid(&[(58, 11, Some(0x12E)), (68, 11, Some(0x12C))]);
        let mut origin = JnObject::spawned(26, 1072, 184, 0, 0);
        origin.set_speed(-1, 0);
        origin.set_counter(20);
        let mut bridger = BridgerEntity::new(&origin, &AssetCache::synthetic());
        assert!(fire(&mut bridger, &g, &[21]).is_empty());
        let built = fire(&mut bridger, &g, &[20]);
        let expected: Vec<_> = (59..=67).rev().map(|c| (c, 11, BRIDGE_MAP_CODE)).collect();
        assert_eq!(built, expected);
        assert_eq!(bridger.snapshot(), Some(origin));
    }

    /// Reproduces DOS probe brg3 (Episode 1 board 3): from a BRIDGE cell at
    /// column 9 heading right it empties columns 9..=18 and stops at the
    /// `BRICKNORM` in column 19; an unknown cell stops a walk; two triggers
    /// in one tick cancel.
    #[test]
    fn bridger_removes_the_run_it_starts_on_like_dos() {
        let mut set: Vec<_> = (9..=18).map(|c| (c, 39, Some(BRIDGE_MAP_CODE))).collect();
        set.push((19, 39, Some(0x15A)));
        set.push((20, 39, Some(BRIDGE_MAP_CODE)));
        let g = grid(&set);
        let mut origin = JnObject::spawned(26, 144, 624, 0, 0);
        origin.set_speed(1, 0);
        origin.set_counter(234);
        let mut bridger = BridgerEntity::new(&origin, &AssetCache::synthetic());
        assert!(fire(&mut bridger, &g, &[234, 234]).is_empty());
        let removed = fire(&mut bridger, &g, &[234]);
        let expected: Vec<_> = (9..=18).map(|c| (c, 39, EMPTY_MAP_CODE)).collect();
        assert_eq!(removed, expected);

        let g = grid(&[(9, 39, Some(BRIDGE_MAP_CODE)), (10, 39, None)]);
        assert_eq!(fire(&mut bridger, &g, &[234]), [(9, 39, EMPTY_MAP_CODE)]);
        assert!(bridger.always_active());
    }

    /// Reproduces DOS probes btn2 (Episode 2 board 15) and brg7 (Episode 1
    /// board 6): a downward bridger turns a `REDHINT2` run into an `ELEVBOT`
    /// gate down to the floor, and removes a gate by copying the cell to
    /// the right of each gate cell.
    #[test]
    fn upright_bridger_builds_and_removes_gates_like_dos() {
        const REDHINT2: u16 = 0x7E;
        const REDB: u16 = 0x79;
        let mut set = vec![(35, 33, Some(REDHINT2)), (35, 34, Some(REDHINT2)), (35, 35, Some(REDB))];
        set.extend([(37, 33, Some(GATE_MAP_CODE)), (37, 34, Some(GATE_MAP_CODE)), (37, 35, Some(REDB))]);
        set.extend([(38, 33, Some(REDHINT2)), (38, 34, Some(REDHINT2))]);
        let g = grid(&set);
        let bridger_at = |x: u16, link: i16| {
            let mut origin = JnObject::spawned(26, x, 528, 0, 0);
            origin.set_speed(0, 1);
            origin.set_counter(link);
            BridgerEntity::new(&origin, &AssetCache::synthetic())
        };
        let mut build = bridger_at(560, 10);
        assert_eq!(fire(&mut build, &g, &[10]), [(35, 33, GATE_MAP_CODE), (35, 34, GATE_MAP_CODE)]);
        let mut open = bridger_at(592, 11);
        assert_eq!(fire(&mut open, &g, &[11]), [(37, 33, REDHINT2), (37, 34, REDHINT2)]);
    }
}
