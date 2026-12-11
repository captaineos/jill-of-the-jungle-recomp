//! Thrown spinning blade (Episode 1 BLADE weapon, DOS object type 50 while in
//! flight).
//!
//! Measured on the DOS game (`work/obj_probe_dos.py`, probes `blade8` /
//! `blade8f` from a playtester's "8weapon" save on stage 8, `bladeflat` and
//! `bladeleft` on the stage 1 start). Unlike the knife it is not a boomerang:
//!
//! - it appears at Jill's x + 16 (facing right) or x - 8 (facing left), y + 2,
//!   with `x_speed` +-6 and `y_speed` 0;
//! - each tick its life counter (the DOS `substate`) rises by one; once it
//!   passes [`LIFE_MAX`] the blade vanishes;
//! - each tick `y_speed` rises by one (it falls in an arc), then every
//!   `BREAKWALL` cell (map code [`BREAKWALL`], the grey blocks) under the box
//!   it is about to move into is broken (cleared to code 0, a spray of debris,
//!   and ten more on the life counter; a break that would take the counter
//!   past [`LIFE_MAX`] removes the blade instead), then it moves on x, reversing
//!   `x_speed` instead when a solid cell blocks the whole step, then on y as
//!   far as it can, reversing `y_speed` (bouncing) when it cannot move;
//! - it spins: its frame steps by the sign of `x_speed` (before any bounce);
//! - Jill catches it when it overlaps her while flying toward her, and it is
//!   gone; overlapping her while it flies away (at the spawn, or off a wall
//!   at her back, probe `bladerun`) does not count.
//!
//! On stage 8 the blade falls through the grey blocks beside Jill, breaking
//! seven of them, before its life runs out; on flat ground it bounces back
//! to Jill and is caught after 20 ticks.

use jill_core::{
    ActiveInput, BackgroundGrid, DeathKind, MessageDispatcher, MessagePayload, MessageType,
    ObjectEntity, Rect, RenderCommand, RuntimeState,
};
use jill_data::jn::JnObject;

use crate::entities::objects::scatter_particle::SCATTER_PARTICLE_TYPE;

/// Map code of the breakable grey block (`BREAKWALL` in every episode's DMA).
pub(crate) const BREAKWALL: u16 = 167;
/// Map code a broken block becomes (DOS writes 0, the empty cell).
const BROKEN: u16 = 0;
/// Life counter value past which the blade vanishes (probe `blade8f`: it
/// reached 80 after seven breaks and was gone on the next tick).
const LIFE_MAX: i32 = 80;
/// Life cost of each broken block.
const BREAK_COST: i32 = 10;
/// Horizontal throw speed in pixels per tick.
pub(crate) const BLADE_SPEED: i32 = 6;
/// Blade box width and height in pixels.
const SIZE: i32 = 16;
/// Map cell size in pixels.
const CELL: i32 = 16;
/// SHA tileset holding the four spinning-blade frames.
const TILESET: u8 = 45;
/// Frames in [`TILESET`].
const FRAMES: i32 = 4;
/// Debris launched from each broken block: `(x_speed, y_speed)` of the three
/// fragments DOS spawned at the block (probe `blade8`).
const DEBRIS: [(i32, i32); 3] = [(0, 1), (2, -1), (1, -6)];

/// A thrown blade in flight.
pub struct ThrownBladeEntity {
    /// Left edge in world pixels.
    x: i32,
    /// Top edge in world pixels.
    y: i32,
    /// Horizontal speed in pixels per tick.
    xd: i32,
    /// Vertical speed in pixels per tick (positive is down).
    yd: i32,
    /// DOS life counter (`substate`).
    life: i32,
    /// Spin frame, 0..[`FRAMES`].
    frame: i32,
    /// Jill's box, seen each tick before the update.
    player: Rect,
    /// `true` once caught or expired.
    removed: bool,
}

impl ThrownBladeEntity {
    /// A blade thrown from `(x, y)` with horizontal speed `xd`.
    pub fn new(x: i32, y: i32, xd: i32) -> Self {
        Self {
            x,
            y,
            xd,
            yd: 0,
            life: 0,
            frame: 0,
            player: Rect::new(0, 0, 0, 0),
            removed: false,
        }
    }

    /// The spawn position for a throw by Jill at `(jill_x, jill_y)` facing
    /// `dir` (+1 right, -1 left), as DOS places it.
    pub fn spawn_point(jill_x: i32, jill_y: i32, dir: i32) -> (i32, i32) {
        (if dir < 0 { jill_x - 8 } else { jill_x + 16 }, jill_y + 2)
    }

    /// Breaks every `BREAKWALL` cell under the box at `(x, y)`, returning the
    /// broken cells. Each break first costs [`BREAK_COST`] life; a break that
    /// would take the blade past [`LIFE_MAX`] removes it instead, leaving the
    /// cell whole (probe `blade696`: life 71 on tick 11, two grey cells
    /// ahead, none broken and the blade gone).
    fn break_blocks(
        &mut self,
        grid: &BackgroundGrid,
        x: i32,
        y: i32,
        dispatcher: &mut MessageDispatcher,
    ) -> Vec<(i32, i32)> {
        let mut broken = Vec::new();
        for cy in y.div_euclid(CELL)..=(y + SIZE - 1).div_euclid(CELL) {
            for cx in x.div_euclid(CELL)..=(x + SIZE - 1).div_euclid(CELL) {
                if cx < 0 || cy < 0 {
                    continue;
                }
                let Some(cell) = grid.get(cx as usize, cy as usize) else { continue };
                if cell.dma_map_code() != Some(BREAKWALL) {
                    continue;
                }
                self.life += BREAK_COST;
                if self.life > LIFE_MAX {
                    self.removed = true;
                    return broken;
                }
                broken.push((cx, cy));
                dispatcher.send(
                    MessageType::Background,
                    MessagePayload::ReplaceBackground { cell_x: cx, cell_y: cy, map_code: BROKEN },
                );
                for (xd, yd) in DEBRIS {
                    dispatcher.send(
                        MessageType::CreateObject,
                        MessagePayload::SpawnAt {
                            object_type: SCATTER_PARTICLE_TYPE,
                            x: cx * CELL,
                            y: cy * CELL,
                            xd,
                            yd,
                        },
                    );
                }
            }
        }
        broken
    }
}

/// `true` when the box at `(x, y)` leaves the map or overlaps a solid cell,
/// not counting the cells in `broken` (broken this tick: the level clears
/// them before the next tick, and DOS moves the blade through them at once).
fn blocked(grid: &BackgroundGrid, x: i32, y: i32, broken: &[(i32, i32)]) -> bool {
    if x < 0 || y < 0 {
        return true;
    }
    for cy in y.div_euclid(CELL)..=(y + SIZE - 1).div_euclid(CELL) {
        for cx in x.div_euclid(CELL)..=(x + SIZE - 1).div_euclid(CELL) {
            if broken.contains(&(cx, cy)) {
                continue;
            }
            let Some(cell) = grid.get(cx as usize, cy as usize) else { return true };
            if !cell.is_passthrough() {
                return true;
            }
        }
    }
    false
}

impl ObjectEntity for ThrownBladeEntity {
    /// Advances the blade one DOS tick (see the module notes).
    fn update(
        &mut self,
        _input: &ActiveInput,
        _state: &RuntimeState,
        backgrounds: &BackgroundGrid,
        dispatcher: &mut MessageDispatcher,
    ) {
        if self.removed {
            return;
        }
        self.life += 1;
        if self.life > LIFE_MAX {
            self.removed = true;
            return;
        }
        self.yd += 1;
        self.frame = (self.frame + self.xd.signum()).rem_euclid(FRAMES);
        // Blocks broken this tick are cleared before the next tick's grid,
        // so the moves below treat them as already gone.
        let broken = self.break_blocks(backgrounds, self.x + self.xd, self.y + self.yd, dispatcher);
        if self.removed {
            return;
        }
        if blocked(backgrounds, self.x + self.xd, self.y, &broken) {
            self.xd = -self.xd;
        } else {
            self.x += self.xd;
        }
        // Vertically it moves as far as it can (dropping flush onto a floor,
        // probe `bladeflat`: 204 -> 208 with `y_speed` 5) and bounces only
        // when it cannot move at all.
        let step = self.yd.signum();
        let mut moved = 0;
        while moved != self.yd && !blocked(backgrounds, self.x, self.y + moved + step, &broken) {
            moved += step;
        }
        if moved == 0 {
            self.yd = -self.yd;
        } else {
            self.y += moved;
        }
        // Jill catches it only while it flies toward her: DOS leaves a blade
        // overlapping her alone while it moves away (probe `bladeleft`: the
        // spawn overlap; probe `bladerun`: off a wall at her back, life 2-5).
        let box_ = self.bounding_box();
        let toward = ((self.player.x + self.player.w / 2) - (box_.x + box_.w / 2)) * self.xd >= 0;
        if toward && box_.intersects(&self.player) {
            self.removed = true;
        }
    }

    /// Draws the current spin frame.
    fn draw(&self) -> Option<RenderCommand> {
        if self.removed {
            return None;
        }
        Some(RenderCommand::Blit {
            tileset: TILESET,
            tile: self.frame as u16,
            x: self.x,
            y: self.y,
            opaque: false,
            clip: None,
        })
    }

    /// Touching Jill is handled in [`Self::update`] (a catch).
    fn on_touch(&mut self, _state: &RuntimeState, _dispatcher: &mut MessageDispatcher) {}

    /// The blade cuts through what it kills and flies on.
    fn on_kill(&mut self, _damage: i32, _death_kind: DeathKind) {}

    /// The blade's 16 x 16 box.
    fn bounding_box(&self) -> Rect {
        Rect::new(self.x, self.y, SIZE, SIZE)
    }

    /// The blade damages killable objects it overlaps.
    fn is_projectile(&self) -> bool {
        true
    }

    /// `true` while in the air: Jill may not throw another.
    fn is_thrown_blade(&self) -> bool {
        !self.removed
    }

    /// Keeps flying off screen.
    fn always_active(&self) -> bool {
        true
    }

    /// Records Jill's box for the catch test.
    fn observe_player(&mut self, player_bbox: Rect) {
        self.player = player_bbox;
    }

    /// `true` once caught or expired.
    fn should_remove(&self) -> bool {
        self.removed
    }

    /// Not saved: DOS's in-flight blade shares type 50 with the blade
    /// pickup, so saving it would restore a second blade. The blade never
    /// leaves the inventory, so nothing is lost.
    fn snapshot(&self) -> Option<JnObject> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jill_core::BackgroundEntity;

    /// Test cell: `Solid`, `Air` or a `Break`able grey block.
    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Air,
        Solid,
        Break,
    }
    /// A [`Kind`] as a background entity.
    struct Cell(Kind);
    impl BackgroundEntity for Cell {
        fn draw(&self, _: i32, _: i32) -> Option<RenderCommand> {
            None
        }
        fn update(&mut self, _: i32, _: i32, _: &mut MessageDispatcher) {}
        fn on_player_touch(&mut self, _: &mut dyn ObjectEntity, _: &mut MessageDispatcher) {}
        fn is_passthrough(&self) -> bool {
            self.0 == Kind::Air
        }
        fn is_climbable(&self) -> bool {
            false
        }
        fn is_stair(&self) -> bool {
            false
        }
        fn dma_map_code(&self) -> Option<u16> {
            Some(if self.0 == Kind::Break { BREAKWALL } else { 1 })
        }
    }

    /// A 20 x 20 grid of air with `kind(cx, cy)` cells.
    fn grid(kind: impl Fn(usize, usize) -> Kind) -> BackgroundGrid {
        BackgroundGrid::new(
            (0..20)
                .map(|cy| (0..20).map(|cx| Box::new(Cell(kind(cx, cy))) as Box<dyn BackgroundEntity>).collect())
                .collect(),
        )
    }

    /// Unit under test: [`ThrownBladeEntity`] flight, bounces and catch.
    ///
    /// Invariant asserted: the DOS track of probe `bladeflat` (stage 1 start,
    /// Jill at (120, 192) facing right): an arc to the floor (row 14), a
    /// bounce, a wall at x 208 turning it at 190, a second floor bounce, and
    /// the catch on Jill at tick 20.
    #[test]
    fn blade_arcs_bounces_and_returns_like_dos() {
        let g = grid(|cx, cy| if cy >= 14 || cx >= 13 { Kind::Solid } else { Kind::Air });
        let (x, y) = ThrownBladeEntity::spawn_point(120, 192, 1);
        let mut blade = ThrownBladeEntity::new(x, y, BLADE_SPEED);
        blade.observe_player(Rect::new(120, 192, 16, 32));
        let mut track = vec![(blade.x, blade.y)];
        for _ in 0..25 {
            blade.update(&ActiveInput::new(), &RuntimeState::new(), &g, &mut MessageDispatcher::new());
            if blade.should_remove() {
                break;
            }
            track.push((blade.x, blade.y));
        }
        let xs = [136, 142, 148, 154, 160, 166, 172, 178, 184, 190, 190, 184, 178, 172, 166, 160, 154, 148, 142, 136];
        let ys = [194, 195, 197, 200, 204, 208, 208, 203, 199, 196, 194, 193, 193, 194, 196, 199, 203, 208, 208, 203];
        let dos: Vec<(i32, i32)> = xs.into_iter().zip(ys).collect();
        assert_eq!(track, dos);
        assert_eq!(blade.life, 20, "caught on the 20th tick");
    }

    /// Unit under test: [`ThrownBladeEntity`] catch rule while Jill runs.
    ///
    /// Invariant asserted: the DOS track of probe `bladerun` (stage 1, Jill
    /// running left from x 112 into the wall at x 96 while throwing left):
    /// the blade turns off the wall on tick 2 still overlapping Jill, flies
    /// on to the right (no catch while it moves away from her), turns off the
    /// far wall at 188 and is still in flight on tick 21.
    #[test]
    fn blade_moving_away_from_jill_is_not_caught_like_dos() {
        let g = grid(|cx, cy| if cy >= 14 || cx <= 5 || cx >= 13 { Kind::Solid } else { Kind::Air });
        let (x, y) = ThrownBladeEntity::spawn_point(112, 192, -1);
        let mut blade = ThrownBladeEntity::new(x, y, -BLADE_SPEED);
        let mut track = vec![(blade.x, blade.y)];
        for tick in 1..=21 {
            let jill_x = match tick { 1 => 104, _ => 96 };
            blade.observe_player(Rect::new(jill_x, 192, 16, 32));
            blade.update(&ActiveInput::new(), &RuntimeState::new(), &g, &mut MessageDispatcher::new());
            assert!(!blade.should_remove(), "caught on tick {tick}");
            track.push((blade.x, blade.y));
        }
        let xs = [104, 98, 98, 104, 110, 116, 122, 128, 134, 140, 146, 152, 158, 164, 170, 176, 182, 188, 188, 182, 176, 170];
        let ys = [194, 195, 197, 200, 204, 208, 208, 203, 199, 196, 194, 193, 193, 194, 196, 199, 203, 208, 208, 203, 199, 196];
        let dos: Vec<(i32, i32)> = xs.into_iter().zip(ys).collect();
        assert_eq!(track, dos);
    }

    /// Unit under test: [`ThrownBladeEntity`] breaking grey blocks.
    ///
    /// Invariant asserted: the DOS stage 8 throw (probe `blade8f`, Jill at
    /// (704, 512)) falls through the grey blocks, breaking (46, 34), (47, 34)
    /// on tick 5, (48, 34) on tick 6 while turning off the wall at column 48,
    /// (46, 35), (47, 35) on tick 8, (46, 36), (47, 36) on tick 10, and is
    /// gone on tick 11. The grid here is a 20-cell window shifted by 32
    /// columns and 20 rows, rebuilt each tick from the blocks broken so far.
    #[test]
    fn blade_breaks_the_stage_eight_blocks_like_dos() {
        use std::sync::{Arc, Mutex};
        let broken: Arc<Mutex<Vec<(i32, i32)>>> = Arc::default();
        /// Records `ReplaceBackground` cells.
        struct Rec(Arc<Mutex<Vec<(i32, i32)>>>);
        impl jill_core::MessageHandler for Rec {
            fn handle(&mut self, _: MessageType, payload: &MessagePayload) {
                if let MessagePayload::ReplaceBackground { cell_x, cell_y, .. } = *payload {
                    self.0.lock().unwrap().push((cell_x + 32, cell_y + 20));
                }
            }
        }
        // Stage 8 (a playtester's save) columns 42-51, rows 30-38: `B` grey block,
        // `#` solid, `.` air; air above, solid elsewhere.
        const MAP: [&str; 9] = [
            "#...######",
            ".....#####",
            "......####",
            "......####",
            "B###BBB###",
            "B###BBB###",
            "B###BBB###",
            "#####BBBBB",
            "#####BBBBB",
        ];
        let kind = |done: &[(i32, i32)], cx: usize, cy: usize| {
            let (c, r) = (cx as i32 + 32, cy as i32 + 20);
            if done.contains(&(c, r)) || r < 30 {
                return Kind::Air;
            }
            if !(42..=51).contains(&c) || r > 38 {
                return Kind::Solid;
            }
            match MAP[(r - 30) as usize].as_bytes()[(c - 42) as usize] {
                b'B' => Kind::Break,
                b'#' => Kind::Solid,
                _ => Kind::Air,
            }
        };
        let mut dispatcher = MessageDispatcher::new();
        dispatcher.subscribe(MessageType::Background, Box::new(Rec(Arc::clone(&broken))));
        let (x, y) = ThrownBladeEntity::spawn_point(704 - 512, 512 - 320, 1);
        let mut blade = ThrownBladeEntity::new(x, y, BLADE_SPEED);
        blade.observe_player(Rect::new(704 - 512, 512 - 320, 16, 32));
        let mut by_tick = Vec::new();
        for tick in 1..=12 {
            let done = broken.lock().unwrap().clone();
            let g = grid(|cx, cy| kind(&done, cx, cy));
            let before = done.len();
            blade.update(&ActiveInput::new(), &RuntimeState::new(), &g, &mut dispatcher);
            let now = broken.lock().unwrap().clone();
            if now.len() > before {
                by_tick.push((tick, now[before..].to_vec()));
            }
            if blade.should_remove() {
                by_tick.push((tick, Vec::new()));
                break;
            }
        }
        assert_eq!(
            by_tick,
            vec![
                (5, vec![(46, 34), (47, 34)]),
                (6, vec![(48, 34)]),
                (8, vec![(46, 35), (47, 35)]),
                (10, vec![(46, 36), (47, 36)]),
                (11, vec![]),
            ]
        );
    }
}
