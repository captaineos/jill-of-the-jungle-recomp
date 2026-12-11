# PORT-FINDINGS

Pattern-level lessons learned from porting Jill of the Jungle to Rust.
Every reviewer-flagged issue that points at a recurring pattern, an
engine invariant, a data-file quirk, or a Java-reference bug lands here
together with its resolution, so the same mistake is not made twice.

This file is **not** a changelog and **not** a per-function todo list.
Entries are about *patterns* (or about the use of a specific function /
trait method that is easy to misuse). If a finding only applies to one
local fix and teaches nothing reusable, do not add it.

## How to use this file

- **Before starting non-trivial gameplay, parser, or engine work**, skim
  the relevant section so any prior finding shapes the new code from the
  start.
- **After a PR review**, fold every reviewer-flagged finding into the
  matching section (or create a new one) with: symptom, root cause,
  resolution, applies-to, reference (PR / commit / file).
- **When a Java reference behaviour turns out to be a bug** (flipped
  coordinates, off-by-one, accidental mutation), record it here so the
  Rust port does not faithfully reproduce it.

Findings are grouped by area, not chronology, and link back to the
`docs/port/*.md` sub-plans where the topic is already covered.

---

## Gameplay engine

### Enemy patrol must skip gap-detection during airborne phases

- **Symptom**: `FrogEntity` jumps straight up instead of arcing forward. Any
  enemy with a jumping mechanic reverses horizontal direction on every airborne
  tick if it applies `floor_under_next` unconditionally.
- **Root cause**: `floor_under_next` probes for a solid cell immediately below
  the entity's *next* horizontal position. When the entity is airborne its feet
  are not adjacent to any floor cell, so `floor_under_next` always returns
  `false`, triggering direction reversal every tick. The result is zero net
  horizontal displacement and a purely vertical arc.
- **Resolution**: gate the gap-detection probe on the grounded state. When
  `y_speed == 0` (grounded), apply the full `blocked_ahead && floor_under_next`
  check. When `y_speed != 0` (airborne), use only `blocked_ahead` for wall
  bouncing. The Java `FrogManager` implicitly encodes this structure by entering
  a separate `stateOnJump` code path that calls only `moveObjectRight` /
  `moveObjectLeft` with no gap check.
- **Applies to**: any `ObjectEntity` that patrols on the floor and has a jump
  or gravity mechanic. Floor-aware probes are only valid when the entity is
  grounded.
- **Reference**: discovered during episode-1 playthrough verification; fixed
  after PR #95.

### Hazard kills must arm `player.on_kill`, not dispatch `DieRestartLevel`

- **Symptom**: a hazard touch starts the level-transition message-box
  overlay on the touch frame and hides the player's die animation.
- **Root cause**: `PlayerEntity::tick_die` already dispatches
  `MessageType::DieRestartLevel` after `STATECOUNT_MAX_TO_RESTART_GAME`
  ticks once the player enters its `Die` sub-state. Any handler that
  sends `DieRestartLevel` directly (in addition to, or instead of,
  arming the player) duplicates the message and triggers the transition
  before the animation runs.
- **Resolution**: hazard touch handlers must only call
  `player.on_kill(damage, DeathKind::...)`. The player drives the
  restart timing; do not send `DieRestartLevel` from a hazard.
- **Applies to**: every `BackgroundEntity::on_player_touch` and every
  `ObjectEntity::on_touch` that represents a lethal hazard. Also applies
  to enemies and projectiles when they kill the player.
- **Reference**: PR #90 review comments
  [r3292585152](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585152),
  [r3292585161](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585161),
  [r3292585165](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585165),
  [r3292585167](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585167);
  fix in commit `e2753c1`.

### Object hazards reach the player via `take_player_kill`, not via the message bus

- **Symptom**: an `ObjectEntity` hazard wants to kill the player but
  `on_touch(&mut self, state, dispatcher)` does not expose a player
  reference. Sending `DieRestartLevel` from `on_touch` (the obvious
  workaround) hits the bug recorded above.
- **Root cause**: the touch dispatch loop in
  `LevelScreen::dispatch_player_touches` calls `obj.on_touch(...)` with
  no `&mut dyn ObjectEntity` for the player; only `BackgroundEntity` has
  the symmetric `on_player_touch(&mut dyn ObjectEntity, ...)` signature.
- **Resolution**: hazards stash a pending `DeathKind` in an internal
  field during `on_touch` and override
  `ObjectEntity::take_player_kill() -> Option<DeathKind>` (default
  `None`) to drain it. `LevelScreen::dispatch_player_touches` collects
  the first pending kill across the touch pass and applies
  `player.on_kill(1, kind)` once, after which the player's `Die`
  sub-state drives the restart per the finding above.
- **Applies to**: every `ObjectEntity` implementation that kills or
  damages the player on contact (hazards, enemies, hostile
  projectiles).
- **Reference**: PR #90 review comments
  [r3292585170](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585170),
  [r3292585178](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585178),
  [r3292585185](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585185),
  [r3292585189](https://github.com/sunsided/openjill-rs/pull/90#discussion_r3292585189);
  fix in commit `e2753c1`.

### Enemy hit must deduct health, not kill the player outright

- **Symptom**: touching any enemy immediately kills the player and restarts
  the level, regardless of remaining health. The health bar never decrements.
- **Root cause**: `dispatch_player_touches` called `player.on_kill(1, kind)`
  directly. `PlayerEntity::on_kill` ignores the `_damage: i32` argument and
  immediately arms the `Die` sub-state. No health deduction occurred anywhere
  in the path.
- **Resolution**: `dispatch_player_touches` now takes `&mut RuntimeState`.
  On a pending kill it decrements `state.health` by 1 and calls
  `player.on_kill(1, kind)` only when `state.health` reaches zero. This
  mirrors Java's `AbstractHitPlayerObjectEntity.hitPlayer()` flow:
  `INVENTORY_LIFE(-1)` reduces the health bar, then `isPlayerDead()` is
  checked before `killPlayer()` is invoked.
- **Applies to**: any future code path that wants to damage the player. Never
  call `player.on_kill` directly from a touch handler; always route through
  `state.health` first.
- **Reference**: bug found during episode-1 playthrough verification; fixed
  after PR #95.

### Inventory and health must be restored from a level-entry snapshot on restart

- **Symptom**: items picked up during a failed run persist across death and
  respawn. After one death the player already has all items from the failed
  attempt; after two deaths duplicates accumulate without limit.
- **Root cause**: `GameOrchestrator::apply_transition(RestartLevel)` recreated
  the `LevelScreen` from the cached JN bytes but never touched `self.state`.
  `RuntimeState` is orthogonal to the level data; pickups are appended to
  `state.inventory` via `StatusUpdate::Item` messages and those changes survive
  any number of level reloads.
- **Resolution**: the orchestrator now stores a `level_entry_state:
  Option<RuntimeState>` snapshot the moment a `Level` transition succeeds
  (i.e. when the player first enters the level). On `RestartLevel` it restores
  `state.health` and `state.inventory` to the snapshot values and decrements
  `state.lives` by 1. `state.score` is intentionally NOT restored: Jill of the
  Jungle retains score across deaths.
- **Applies to**: any future state that should reset on death but not on level
  exit (e.g. a rage-meter, a per-level power-up). Anything that should be
  preserved beyond a death belongs in `RuntimeState`; anything that should
  reset belongs in the snapshot-restore path.
- **Reference**: bug found during episode-1 playthrough verification; fixed
  after PR #95.

---

## Renderer

_No findings yet._

---

## Player physics

### `FLAG_NOT_STAIR` is an opt-out bit - most tiles are stairs by default

- **Symptom**: player on MAP.JN1 is in suspended animation - can run, climb,
  and jump in place but never falls. Decorative shade tiles (BLSHADE1-8, map
  codes 65-72) block all movement despite being marked passthrough.
- **Root cause**: DMA `FLAG_NOT_STAIR = 0x02` is an opt-out flag. Tiles that
  do not set this bit are stairs by default. BLSHADE tiles have `flags=0x0201`
  (`FLAG_PLAYER_THRU | FLAG_STAIR_DEFAULT`), so `is_stair()` returns `true`
  for them. All three collision probes (`has_floor_below`, `collides_vertical`,
  `collides_horizontal`) had `|| cell.is_stair()` which made passthrough stair
  tiles solid, overriding the passthrough flag.
- **Resolution**: remove `|| cell.is_stair()` from all collision probes.
  `cell.blocks_vertical(dy)` already encodes the correct semantics (passthrough
  overrides stair); `is_stair()` must never be used standalone as a collision
  predicate.
- **Applies to**: every collision probe that tests `is_stair()` directly.
  Use `blocks_vertical(dy)` / `is_passthrough()` instead.
- **Reference**: map physics fix, commit after PR #95.

### Vertical movement must snap to floor, not all-or-nothing

- **Symptom**: run-fall-run-fall oscillation. When falling at speed > one
  tile per tick, `try_move_vertical` rejects the whole step on collision and
  leaves the player 1-15 px above the floor. `has_floor_below` probes at the
  current feet position (not at the actual floor), so it returns `false`,
  transitioning to Jumping. Sub-state resets to 0, gravity builds again, the
  same collision fires, repeat.
- **Root cause**: all-or-nothing vertical movement cannot land when the step
  overshoots the floor. Java's `moveObjectDown` (in `UtilityObjectEntity`)
  scans rows from current feet to destination feet and snaps
  `y = blocking_row * BLOCK_SIZE - height` on the first solid row.
- **Resolution**: `try_move_vertical` now uses a row-scan-and-snap approach
  for downward motion (`dy > 0`). Upward motion (`dy < 0`) retains the
  all-or-nothing check (matching Java `moveObjectUp` semantics where the snap
  is to ceiling bottom, which is rarely reached).
- **Applies to**: any physics step that moves an entity downward by more than
  one pixel per tick. The same pattern is needed for enemy entities that use
  gravity.
- **Reference**: run-fall oscillation fix, commit after PR #95.

---

## Data files (DMA, SHA, JN, MAC, CFG, VCL, CMF)

See [`docs/port/00-format-reference.md`](docs/port/00-format-reference.md)
and the `jill-data-formats` skill for the canonical byte-layout
reference; record only deviations / reviewer-flagged surprises here.

### SHA tileset indices in `object_conf.json` are header-table indices, not sequential counts

- **Symptom**: enemy entities render the wrong sprite. Examples before the fix:
  a gator looked like a giant ant, a firebird enemy looked like a blue flag, a
  snake rendered as a different enemy. All shared the same root cause: their
  `TILESET_INDEX` constant was derived from a sequential SHA dump rather than
  from the header table.
- **Root cause**: the SHA file starts with a 128-entry header table (128 x u32
  offsets + 128 x u16 sizes = 768 bytes). Entry 0 is conventionally invalid;
  valid tilesets begin at index 1. A one-off dump script that enumerated only
  valid entries and numbered them 0, 1, 2, ... produced `seq k = header index
  k+1`. Any entity constant derived from that script is off by at least one
  position. `object_conf.json` always stores the true header entry index (e.g.
  `"tileSet": 39` reads from `offsets[39]`).
- **Resolution**: treat `object_conf.json` `"tileSet"` values as the ground
  truth header index; do not derive them from sequential SHA dumps. The
  `jill-data` SHA parser is correct (it uses the header table); the bug was
  in a one-off inspection script. Confirmed corrections for all episode-1
  entities: FirebirdEnemy 5->11, Gator 10->39, GiantAnt 6->10, Crab 9->38,
  Ghost 12->50, Skull 11->47, Bees 8->37, Snake 7->15, Eyes 13->62.
- **Applies to**: every entity that hard-codes a `TILESET_INDEX` constant. When
  porting a new entity, always cross-check the constant against
  `object_conf.json` (not a sequential SHA dump).
- **Reference**: discovered during episode-1 playthrough verification; fixed
  after PR #95.

---

## Java reference bugs

Use this section for behaviours in the Java OpenJill reference that
turn out to be bugs (flipped coordinates, off-by-one, accidental
mutation, etc.) so the Rust port does not faithfully reproduce them.

_No findings yet._

---

## Tooling and CI

_No findings yet._

---

## Reverse-engineered constants

### Tag DOS-EXE-derived constants with `REVERSE-ENGINEERED` for future externalisation

- **Symptom**: gameplay constants (tile-to-entity assignments, jump speeds,
  gravity, point rewards, layout positions) were inlined into Rust source
  with brief origin comments. Some originated from the Java reference's
  `object_conf.json` / `status_bar_vga.json` / `jill_const.properties`,
  some from direct DOS EXE reverse-engineering, and some were Rust-port
  hand-tuned. Distinguishing them later (to swap to a runtime engine
  config file) required re-reading each call site.
- **Root cause**: no uniform marker separating values that *cannot* be
  derived from the loaded game files (SHA / JN / DMA / VCL / CFG) from
  values that *are* in the game files. Tile dimensions and tile counts
  are SHA-derivable at runtime via `AssetCache::tile_dims` /
  `AssetCache::tile_count`; behavior parameters (gravity, jump period,
  point rewards) are not in any data file and originate from the DOS EXE
  via the Java reference's JSON resources or hand-tuning.
- **Resolution**: every DOS-EXE-derived constant carries a doc comment
  beginning with `REVERSE-ENGINEERED:` plus the upstream reference
  (`object_conf.json` field, Java class, or "DOS EXE / hand-tuned").
  Animation-subset constants (`NUMBER_TILE_SET`, `FRAME_COUNT`) are
  bounds-checked at construction by
  `AssetCache::assert_tile_subset(tileset_index, frame_count, label)`
  which skips when the SHA tileset is absent (synthetic test fixtures).
  Future work: surface these constants through a single engine config
  file loaded at startup so episode 2/3 or modder forks can override
  them without recompiling.
- **Applies to**: per-entity `TILESET_INDEX`, `TILE_BASE`,
  `NUMBER_TILE_SET`, `FRAME_COUNT`, behavior tunables (jump period,
  fall speed, score values), and screen-layout offsets that are not
  derivable from the loaded game files.
- **Reference**: `AGENTS.md` "Reverse-engineered constants" section;
  search the codebase for `REVERSE-ENGINEERED:` to enumerate all
  current entries.

---

## Open issues (unresolved - observed during playthrough)

These are observed deviations from original game behaviour that have not
yet been investigated or fixed. Move each entry to the appropriate
resolved section once root cause and resolution are known.

### Firebird: on-touch explosion with gem scatter not implemented

- **Symptom**: touching a firebird deals damage but the firebird does not
  explode and gems do not splatter around on contact.
- **Expected**: firebird explodes on player contact; several gems scatter
  from the explosion position; player loses health.
- **Resolution**: introduced `ScatterParticleEntity` (object_type 49 in
  the runtime spawn factory) — a lightweight ballistic projectile that
  integrates `xd`/`yd` per tick with gravity, cycles through
  tileset 46's 5 distinct frames over its 40-tick lifetime, and
  self-removes on wall contact, map exit, or timeout. `FirebirdEnemy
  Entity::on_touch` now dispatches an 8-direction
  [`MessageType::CreateObject`] spread centred on the firebird's
  bounding-box midpoint, mirroring Java
  `FirebirdManager.touchPlayer`'s `killMe()` plus
  `BulletObjectFactory.explode(this, nbColoredBullet, dispatcher)`.
  Particle physics constants (`GRAVITY_PER_TICK`, `Y_SPEED_MAX`,
  `COUNTER_DIE`) carry `REVERSE-ENGINEERED:` tags against the
  `BulletManager` fields in `object_conf.json`.
- **Applies to**: any enemy whose Java reference extends
  `AbstractFireHitPlayerObject` and calls
  `BulletObjectFactory.explode` on death (firebird directly; flame
  inherits the explode path but currently relies on its frame-cycle
  self-removal).
- **Status**: resolved (scatter visible). Particle-to-gem conversion
  (so the player can pick the burst up as inventory) remains a
  follow-up.

### Gator: repeated contact damage instead of single-hit invincibility window

- **Symptom**: while Jill stands on or touches the gator, damage is applied
  every tick. Touching the gator roughly five times kills Jill before the
  gator is defeated.
- **Expected**: the first contact deals one point of damage; subsequent
  frames while still touching the same enemy must not re-trigger damage
  (invincibility / grace period). The gator should be defeatable without
  Jill dying from repeated contact.
- **Likely applies to**: all enemies - the invincibility window after a
  player hit is probably a global mechanic, not gator-specific.
- **Status**: unresolved.

### Input: SPACE and ALT both jump; SHIFT should jump, ALT should throw knife

- **Symptom**: both SPACE and ALT trigger a jump. SHIFT has no binding.
  Throwing the knife (ALT in original) is unbound or incorrectly mapped.
- **Expected**: SHIFT = jump, ALT = throw knife (original DOS key layout).
  SPACE may remain as an alias or be removed.
- **Resolution**: `INPUT_COMMAND_KEY_MAP` in
  `crates/jill-game/src/lib.rs` now binds `ShiftLeft`/`ShiftRight` to
  `Jump` and `AltLeft`/`AltRight` to `ThrowItem`. `Space` is retained as a
  secondary jump key (matches the Java reference `SimpleGameKeyHandler`
  `VK_SHIFT -> jump` mapping with `VK_SPACE` as an alternative). `Ctrl` is
  retained as a secondary throw key for menu confirmation parity.
- **Follow-up resolution**: `PlayerEntity::update` already routed
  `InputCommand::ThrowItem` into a `CreateObject(object_type = 36)`
  bullet spawn, but `BulletEntity::draw` returned `None` and no
  bullet-vs-enemy collision pass existed, so pressing ALT looked like a
  no-op even after the keybinding fix. `BulletEntity` now renders the
  knife pickup sprite (tileset 14, tile 13) as a temporary stand-in for
  the Java reference's tileset 46 `tileByState` rotating blade, and a
  new `LevelScreen::dispatch_projectile_hits` pass calls `on_kill` on
  every enemy whose bounding box overlaps a projectile (`is_projectile()
  -> true` on the `ObjectEntity` trait), with the projectile itself
  also reaped on the same tick.
- **Status**: resolved (proper tileset 46 rotation deferred — see
  follow-up below).

### Bullet sprite uses knife icon as stand-in for tileset 46 rotation

- **Symptom**: `BulletEntity::draw` renders tileset 14 tile 13 (the
  knife pickup icon) regardless of the bullet's lifetime counter.
- **Expected (Java reference)**: tileset 46 with 15 frames selected by
  `tileByState = "8:12#16:9#24:6#32:3#40:0"` — a counter-driven rotating
  blade.
- **Status**: unresolved; cosmetic only. Gameplay works because
  projectile-vs-enemy collision uses the bounding box, not the sprite.

### Knife flies through walls and off-screen instead of returning

- **Symptom**: a thrown knife either passed through walls or kept
  flying until it left the screen and never returned, despite the
  boomerang state machine being in place. A follow-up report observed
  a landed knife disappearing on floor contact and a knife thrown
  near the map edge vanishing for good.
- **Root cause**: four bugs in `BulletEntity`. (1) `tick_launch`
  self-removed on the first wall contact, so a knife that hit a wall
  during its 14-tick launch phase died instead of staying alive long
  enough for the follow phase to take over (Java
  `KniveManager.moveLeftRight` stops at walls via
  `UtilityObjectEntity.moveObject{Left,Right}` but does not kill the
  entity). (2) `always_active()` defaulted to `false`, so a launched
  knife that flew past the viewport update rectangle had its
  `state_count` frozen and never transitioned into the follow phase
  even when the launch path was clear. (3) `tick_launch` also
  removed on map-edge exit, so a knife thrown near the right/left
  map boundary was lost forever before the follow phase could pull
  it back. (4) `tick_fall` removed on floor contact, which dropped
  the recoverable pickup state Java models via
  `KniveManager.moveDown` setting `stateCount = 0` (`NoMoveNoHit`).
- **Resolution**:
  - `tick_launch` clamps at both walls and map edges without
    removing; only the natural `state_count` advance moves the knife
    into the follow phase.
  - `BulletEntity` overrides `always_active() -> true` so the
    boomerang state machine keeps advancing off-screen.
  - `tick_fall` snaps `state_count` back to `NO_MOVE_NO_HIT` on
    floor contact, leaving the knife alive at rest as a pickup; only
    map-bottom exit removes it permanently.
  - `BulletEntity::update` short-circuits in the `NO_MOVE_NO_HIT`
    pickup state: it sits still, awaiting a player overlap, and
    dispatches `InventoryItem(add Knife)` plus `removed = true` when
    the player walks over it.
- **Applies to**: any always-active projectile whose lifetime depends
  on a per-tick state counter. Reaping is left to the player-catch
  path and the fall-phase map-bottom check.
- **Status**: resolved.

### Knife throw missing inventory gate and boomerang return

- **Symptom**: pressing ALT/Ctrl spawned a projectile even when the
  player carried no knife pickup, and the projectile flew straight
  until it hit a wall — no boomerang return, no homing.
- **Root cause**: `PlayerEntity::update` gated the throw on `can_fire`
  and `fire_cooldown` only; `BulletEntity::update` integrated `xd`/`yd`
  every tick and self-removed on the first wall contact, with no state
  machine.
- **Resolution**:
  - `PlayerEntity::update` now also requires
    `state.inventory.contains(&InventoryObject::Knife)` to spawn the
    projectile, mirroring the Java reference's inventory-conditional
    throw.
  - `BulletEntity` implements the Java `KniveManager` boomerang state
    machine: launch phase (`state_count` 1-14, linear flight,
    self-removes on wall), follow phase (15-64, homes toward the
    player position captured via `ObjectEntity::observe_player`, wall
    contact stops motion but does not remove), fall phase (>64,
    gravity at `moveDown = 1`). Hitting an enemy snaps the projectile
    into the follow phase via `BulletEntity::on_kill` so the knife
    returns to the player after the kill, matching Java's
    `setStateCount(statecountLaunchEnd + 1)` on `msgTouch`. A
    follow-phase overlap with the player is treated as a successful
    catch (projectile removed) inside `observe_player`.
- **Applies to**: any projectile spawned via the player-throw path
  (object type 36 in the Rust port, `BulletObjectFactory` in Java).
  Inventory subtraction on throw and re-addition on catch is not yet
  implemented — the knife stays in the inventory regardless. The
  cosmetic tileset 46 rotation remains an open item above.
- **Status**: resolved for the inventory gate and boomerang motion;
  inventory book-keeping and rotation sprite remain open.

### Player <-> enemy contact damage regressed to one-sided lethal hit

- **Symptom**: touching a firebird (and likely other enemies) used to
  damage both Jill and the enemy on contact. After a recent change, the
  mutual hit is gone: touching the firebird from behind has no effect,
  touching it from the front kills Jill outright.
- **Root cause (firebird)**: `FirebirdEnemyEntity::on_touch` only armed a
  player kill (`pending_kill = Some(Enemy)`) and never set `self.dead =
  true`. The Java reference's `FirebirdManager.touchPlayer` extends
  `AbstractFireHitPlayerObject.msgTouch`, which calls `killMe()` on the
  firebird after damaging the player; without that the firebird stays
  alive and re-triggers `on_touch` on every subsequent overlap tick,
  draining the player's full 6-point health bar in a few frames whenever
  the bounding boxes happen to overlap.
- **Resolution (firebird only)**: `on_touch` now sets `self.dead = true`
  after arming the player kill so the firebird vanishes on contact,
  matching the Java mutual outcome. The "behind = no hit" half of the
  symptom is the absence of a player invincibility window combined with
  bounding-box geometry: front-facing approaches overlap multiple ticks
  before separation, back-facing approaches separate fast enough that
  only one or zero ticks register.
- **Expected (full fix, pending)**: a per-enemy player-invincibility
  window so a single contact deals exactly one point of damage even when
  the bounding boxes overlap for multiple ticks; this is the same
  underlying gap as the gator finding above. The gem-scatter explosion
  (`BulletObjectFactory.explode`) on firebird contact remains
  unimplemented (`Firebird: on-touch explosion with gem scatter not
  implemented` above).
- **Applies to**: enemies whose Java reference extends
  `AbstractFireHitPlayerObject` (firebird, flame). Flame already
  self-removes via its frame-cycle counter so the player-touch
  self-removal is less load-bearing there.
- **Status**: partially resolved (firebird self-kill on touch); full
  invincibility-window fix still open.

### Frog: does not chase player

- **Symptom**: the frog enemy patrols without reacting to player proximity.
- **Expected**: frog detects the player and hops toward them (chasing
  behaviour as in the original game).
- **Status**: unresolved.

### Collected spinning blade never thrown (ALT kept throwing knives)

- **Symptom**: after collecting the blade its icon showed in the inventory,
  but ALT still threw knives and the control panel still read "ALT KNIFE".
- **DOS reference** (Stage 7 save holding blade + knives, restored in the
  DOS game, `work/blade_audit_dos.py`): the panel reads "ALT BLADE"; ALT
  throws a spinning blade (SHA tileset 45, four 16x16 frames, pixel-exact
  match) on the same out-and-back flight as the knife; one blade at a time;
  the blade and the knives stay in the inventory throughout.
- **Fix**: `PlayerEntity` throws a blade (`SpawnAt` type 50, DOS `SPINBLAD`)
  when the blade is held and none is in flight (`RuntimeState::blade_in_flight`,
  recomputed each level tick from `ObjectEntity::is_thrown_blade`).
  `BulletEntity` carries a `blade` flag (saved as `info1 = 1`); a caught
  blade returns nothing and a missed return vanishes instead of landing.
  The control panel relabels ALT to "blade" while the blade is held.
- **Status**: resolved. Not yet measured against DOS: blade damage versus
  knife, and exact spawn height (native uses the knife's +2 px).

## Inventory grid (DOS capture, 2026-12-02)

- The DOS status bar never draws the JILL form token (inventory word 0) that
  leads every saved inventory.
- Items fill the grid column by column, three rows deep: first 12 x 12 icon
  at screen (9, 133), 14 px pitch both ways. Template-matched on a DOS frame
  of a Stage 7 save holding (JILL, high jump, blade, 4 knives, high jump,
  knife). The Java `inventory_conf.json` had (10, 134), 16 px, row-major.

## Episodes 2 and 3 (2026-12-02)

- Stage messages: JILL2.EXE is LZEXE 0.91-packed (`work/claude-art/unlzexe.py`
  unpacks it); JILL3.EXE is not. Both carry a 32-entry far-pointer table of
  stage messages like JILL.EXE's, now in `level_messagebox_vga.json` as JN2
  and JN3. Episode 2's table starts with an empty entry (the 0.JN2 hub), so
  stage 11 = "JILL SWIMS TO THE WATERWORLD", stage 20 = the ending.
- Episode 2 has no MAP.JN2; `Episode::map_jn` returns 0.JN2 (saved as stage
  0, and the DOS status bar reads LEVEL 0 there).
- DOS colours: episodes 2/3 draw CONTROLS, INVENTORY and the title in white;
  episode 2's open board cells are black (index 0), not episode 1's blue.
- The object type names table is identical in all three executables
  (0 PLAYER ... 68 ROMAN).

## Objects measured with the DOS probe (2026-12-03)

`work/obj_probe_dos.py` builds a save placing Jill anywhere on a board,
restores it in DOS and logs the live object table every frame (read from a
DOSBox Pure savestate). Findings, each implemented and unit-tested:

- CLOUD (19): tileset 14 tile 10; counter = (counter + 1) & 15 per tick;
  steps x_speed on odd counters, reverses instead of stepping at a wall; not
  solid, harmless.
- FLAG (66): counter cycles 0..5; draws tileset 5 tile counter / 2 + 1.
- BOBSLUG (11): walks x_speed per tick; at a wall or gap turns over ten ticks
  (state 1..5, sub_state 0/1), tiles 5..1 turning right, 1..5 turning left,
  walking tiles 6 (left) / 0 (right) of tileset 52; contact costs health;
  thrown knives pass through it.
- BADFISH (60): 4 px/tick horizontal, 2 px/tick bob within ~16 px of its
  authored y, turns where water ends; tileset 51 tiles 15..17 (left) and
  18..20 (right); contact costs health. Sometimes pauses (rule unknown).
- JELLYFISH (59): speeds drift by 1-2 px a tick in -5..+6, counter cycles
  0..9, tileset 51 tiles 9..14. Port: seeded random walk kept in water.
- Water: only the surface tiles WATERTL/WATERTR kill. Jill placed fully in
  WATERMR stood, walked and jumped for 300+ ticks; any overlap with a
  WATERT* row killed her on the first tick (probes surfA/B/C, swim1). The
  Java reference's "all water kills" rule was wrong for these boards.
- KNIGHT (44): never moves; JN counter is a switch link (board 6: 200-207);
  switch on <-> knight state 0, switch off <-> state 1. State 1 draws
  tileset 36 tile 4 (halberd out) and walking into it killed a full-health
  Jill outright. Transition animation and state-0 contact not yet measured.
- SWITCH (32): solid-looking lever box, SHA tileset 60 (tile 0 up = state 0,
  tile 1 down = state 1). Touching shows "PRESS UP/DOWN TO TOGGLE SWITCH";
  Down sets state 1, Up sets state 0; only a change affects linked objects.
- KNIGHT switch response (probe sw5): switch down -> state_count 7, 8, 9, 0
  (tiles 3, 2, 1, 0; first step immediately, then every 2 ticks), state 0;
  switch up -> state_count 1..6 (tiles 0, 1, 2, 3, 4, 4) every 2 ticks,
  state 1 at 6. Jill overlapping an upright (state 0) knight is unharmed.
- HUD: with no knife or blade the DOS control panel shows ALT with no action
  text; it reads "knife" once the knife is held and "blade" with the blade.
- INCHWORM (9, Ep2/3; probes worm1-5, 1.JN2): counter 0..3 per tick; on the
  wrap state_count toggles and x += x_speed (+-2), or x_speed reverses if a
  wall is ahead / floor ends (no move that inch). SHA tileset 22: heading
  right tile = state_count, left tile = 3 + state_count. Contact costs one
  health step. Standing knives fly over it; no throw while ducking.
- DOS probe on Ep2/3: RESTORE only lists named slots; the shipped JILL2.CFG
  has none, so the probe copies slot names into its CFG copy.
- BUNNY (8, Ep2; probe bunny1, hub 0.JN2): in the air yd += 1 then
  (x, y) += (xd, yd) with xd +-4; landing snaps to the floor top, sets
  state 0, counter 0 and xd = +-1 toward Jill; on counter 17 it jumps with
  xd +-4, yd -10 (no move that tick). SHA tileset 58: right 0 sit, 1 rise,
  2 fall; left 3, 4, 5. Contact costs health.
- DEMON (7, Ep2/3; probe demon1, 9.JN2 lava pits): flies with x/y speeds in
  -2..2 that change at irregular ticks; solid cells stop each axis,
  passthrough cells (lava, bridge) do not. Counter 0..11; SHA tileset 43
  frame [0,1,2,3,2,1][counter/2], tiles 4..7 when x_speed < 0. Contact
  costs health. The port's speed changes are seeded, not DOS-identical.
- BOLL (41, Ep2, probes boll1/boll2 on board 11): authored 14 x 14 records
  run as 12 x 12 balls 14 px higher (counter 4 = SHA 31 tile 4, green ball).
  Each tick y_speed += 1, then move; if the move hits a solid cell the ball
  stays and y_speed flips sign, so it bounces forever to its start height
  (34 -> 100, y_speed 11 then -12). No sideways motion. Each bounce through
  Jill costs one health step. Knives unmeasured.
- BAT (43, Ep2, probes bat1/bat2 on board 17): authored hanging (state 0).
  Wakes at random (31, 78, 13 ticks seen) with y_speed +2, keeping its
  heading (-4 if none). Flying: move x unless a solid cell is ahead (then
  flip x_speed); move y unless solid (then flip x_speed too, and either
  flip y_speed at a floor or hang at a ceiling). Random turns after moving.
  Counter 0..7 in both states; SHA 35 tiles 1-3 right / 4-6 left by
  [0,0,1,1,2,2,1,1][counter]; hanging tile 0 drawn at (+6, +2). Contact
  hurts. Wake/turn odds approximate (DOS RNG not reproduced).
- BRIDGER (26; DOS object name table in the game EXE: ...DOOR, FALLDOOR,
  BRIDGER, SCORE, TOKEN...). Not a toggle wall. Probes brg2-brg6 with live
  map dumps: a matching trigger makes it walk from its own cell along
  (sign xd, sign yd). If that cell is empty (code 0) every empty cell
  becomes BRIDGE (0x1B0, same code in all episodes) up to the first
  non-empty cell; otherwise every cell equal to the start code is emptied
  up to the first different cell. Applied on the trigger tick; the record
  never changes (the save's map holds the result). DOS leaves stale tiles
  on screen until repainted (runtime map bits 0xC000 are redraw flags).
  Examples: Ep1 b3 rows 39/43/47 cols 9-18 cleared; Ep1 b9 row 11 cols
  67..59 built and removed again; Ep1 b6 clears vertical ELEVBOT gates.
- BRIDGER correction (probes btn2, brg7): the build tile depends on the walk
  direction - BRIDGE 0x1B0 sideways, ELEVBOT 0x8C (gate) up/down. The walk
  covers the run of cells equal to the start cell. A run of the build tile
  is removed, each cell copying its neighbour at (x + yd, y + xd) (Ep1 b6:
  gates became REDHINT2 / empty = the cell to their right); any other run
  becomes the build tile (Ep2 b15: REDHINT2 rows 33-34 became a gate).
- BUTTON (52, Ep2, probes btn1/btn2): wall lamp, not solid. Walking into it
  flips state (1 lit / 0 pushed) and fires its counter link at once.
  sub_state = 3 while touched, then counts down per tick; a new press needs
  it at 0. SHA 49: tiles 0/1 facing left (xd -1) lit/pushed, 2/3 right.
- BIGANT (4, Ep2, probe bigant1 on board 13): 24 x 16, x += xd (+-2) per
  tick with counter 0..4. Wall ahead or no floor under the next step: xd
  flips, state = 5 (counter still steps that tick); then it stands while
  state counts 4..0 with the counter frozen and walks on the tick after.
  SHA 59: left = counter, right = 10 + counter, turning left 4 + state,
  turning right 10 - state (front view = 7). Contact hurts.
- FATSO (17, Ep3, probe fatso1 on board 7): 20 x 28; counter 0..15 every
  tick; on even counters it steps xd (authored 2), so 1 px/tick average.
  It turns (no move) when the leading column of the next box hits a wall or
  has no floor. Rarely turns round or switches pace 2 <-> 4 at random (DOS
  RNG not reproduced). SHA 44: tile [0,1,2,1][counter/4], +3 heading right.
  The shared floor_under_next() ignores speed, so it is not used here.
- PAUL (13, Ep3, probes paul1 b2 / paul2 b14): a still prince figure; no
  field changes. Draws SHA 57 tile = state at the record position; states
  past 10 (12-14 on board 2) draw nothing.
- TINY (23, Ep3, probe tiny1 on MAP.JN3, restored as stage -1): the Episode
  3 overworld player; MAP.JN3 has no type 0. 4 x 10 box, 2 px per tick in
  the held arrow direction, xd/yd = heading (+-1), solid cells block (it
  stopped against the forest). Its count (JN counter) steps 0..3 per tick
  only while an arrow is held. SHA 16 (4 x 8 frames): right 0-2, down 3-5,
  up 6-8, left 9-11; standing shows the middle frame. Map checkpoints
  (type 12, counter = level) take it into the level on touch. The DOS
  probe touching the counter-0 checkpoint at (192, 240) sent TINY to (0, 0)
  and garbled the screen; that checkpoint's purpose is unknown.
- Episode 1-3 boards: every object type now has a port entity.
- Knives (probes knant3/4, knfat1): a standing knife flies 10 x 10 at Jill's
  y + 2, 8 px a tick, then arcs back. It passes over the 16-px BIGANT, so
  DOS knives cannot hit it from the same floor (Down does not duck there).
  FATSO dies to one knife: KILLME, removed next tick, a SCORE (27) popup
  with state 12 at its spot, score +12 (state = points shown).
- Knives vs BAT and BOLL (Ep2, probes knbat1 on board 17, knboll1 on board
  11): one knife kills a flying bat for 4 points (two debris objects fall);
  knives pass straight through bouncing balls. A hanging bat was not shot.
- Double-image cells (all episodes): REDPLATL/M/R show the tile of the cell
  above through their clear pixels, PILT/PILM/PILB the tile of the cell to
  the right (DOS Ep2 board 17, Ep3 board 8; Java DoubleImageCopyTop/Right).
- Empty cells (map code 0) are black in DOS in every episode; Episode 1 was
  filled dark blue before 2026-12-03. Blue skies are the BLUE tile.
- Manual lifts show "PRESS UP/DOWN TO USE ELEVATOR" when Jill steps on.
- Ep1 MAP.JN1 object type 67 draws the "MAP" sign (SHA tileset 3 tiles
  20-22) pinned at camera + (16, 4); not ported yet.


## Touch triggers (type 15) — 2026-12-03
- DOS: a trigger with `state` 0 fires on its first touch and is removed from the object list (Ep3 board 1, probe trg4). A trigger authored with a non-zero state never fires and stays (Ep2 board 3, probe trg2; Ep2 board 11 has four). The Java/old port re-fired every touched tick, toggling the Ep3 board 1 corridor gates around Jill (a playtester's report: stuck mid-air, flashing).
- Bridger gate removal: right neighbour unless it is itself the build tile, then empty (Ep3 board 1, probe sw3-1b).
- Draw order: Jill is drawn after every other object (DOS probes sw3-1, zdoor).
- Release packaging: music needs `<exe dir>\audio\libADLMIDI.dll`.

## Enemy movement checked against DOS — 2026-12-03
Found with `work/claude-behaviour-diff.py` (DOS object track vs native, per level-file slot).
- Spark (65): takes one more 2 px step past each vine bound before turning (Ep3 board 9: y 74..110).
- Giant ant (29): the wall and floor tests look at the leading edge of the whole step's destination; a speed-3 ant turns one step short of a gap instead of hanging over it.
- Firebird (30): when its full step is blocked it turns where it stands (no slide flush to the wall).
- Frog (22): launch tick stores yd = -10 and does not move; gravity is added before each move; past 12 the fall speed drops back to 10; it lands on the tick a fall is cut short (yd is not reset).
- Checkpoint music markers (`*song`, `#song`) are stage entry points: touching one does nothing and it stays in the object list (and in saves).
- Jellyfish (59) still uses a seeded random walk; the DOS rule looks random and is not matched.

## Thrown weapons checked against DOS — 2026-12-03

- A thrown knife or blade only hits objects it can kill. Pickups, checkpoints,
  text, sparks, bolls and slugs let it fly past (DOS probe `sparkknife`). The
  port used to bounce it off anything, so a blade thrown beside the stage 8
  checkpoint was caught on the next tick and seemed to vanish.
- The knife moves its whole step or holds (no flush slide), and switches from
  launch to homing one tick after count 13 in the port's pre-increment terms
  (Java's 14). Probe `knife1` matches tick for tick.
- Open: whether DOS can kill bunnies, demons, big ants, fish, jellyfish and
  knights with a knife.
- Knives pass through knights (probes kh-kn11 / kh-kn13). Bunnies and big ants
  are below a standing throw's height.

## The blade, and opened doors, checked against DOS — 2026-12-03

- The blade is not a boomerang. It leaves Jill at x + 16 (right) or x - 8
  (left), y + 2, at 6 px a tick, falls in an arc (y speed +1 a tick), bounces
  off floors and walls, and breaks the grey `BREAKWALL` blocks (map code 167)
  it moves into: code 0, a spray of debris, and 10 on its life counter. It
  dies past life 80, and a break that would pass 80 kills it with the block
  left whole. Probes `blade8f` (Jill at 704) and `blade696` (a playtester's
  "8weapon" save as restored, Jill at 696) break 7 and 6 blocks; the port
  matches both.
- Jill catches the blade only while it flies toward her. Overlapping her as
  it moves away does not count: at the left spawn (`bladeleft`), or turned
  off a wall at her back (`bladerun`). Thrown straight into an adjacent wall
  it turns back into her and is gone after one tick, in DOS too
  (`bladewall`).
- An opened door's cells take the background code on their left (probes
  `reddoor2`: left 319, right vine 337 -> 319; `reddoor3`: left 0, right 319
  -> 0). The port used to blank the cells (nothing drawn there) and kept the
  door codes in saves, so a save made after opening a door restored it shut
  with its object and key already gone.

## Frog air moves past corners — 2026-12-03

- In the air the DOS frog first tries its whole step (x + xd, y + yd): when
  that box is clear it moves there at once. Only when it is blocked do the
  axes move separately. So a frog leaving a stair corner moves sideways a
  tick earlier than per-axis moves allow (Ep3 board 14, `bd3-14-64-768`),
  and one falling past a floor edge keeps falling in its new column (Ep3
  board 11, `bd3-11-560-544`). Neither "vertical first" nor "check only the
  top row" fits both boards; the diagonal rule fits both and every other
  cached DOS start (62 re-diffed, no new differences).


## Locked door triggers — 2026-12-03

- A locked door's touch trigger is not used up when Jill arrives without
  the key; DOS keeps it (probe `lockdoor8`), so she can come back with the
  key. The port used it up on the first touch, leaving the door shut for
  good. Saves made that way get the trigger back on restore.

## Collapsing ceiling (type 25) arms only on its trigger

DOS probes `ceil4` and `ceil4t` (board 4; ceiling at (800, 272), pad at (880, 304)):
- Jill standing directly under the block for 80 frames leaves it hanging.
- Jill on the linked type-15 pad sets the block's state to 1, and it drops.

Every type-25 object in Episode 1 has such a pad. The port used to drop the block when anyone walked under it. That killed Jill on the world map right after leaving stage 8: she reappears at the gate, under the block at (912, 928).

The port now arms the block on its own trigger link, and saves store state 1 once it is armed. Tests:
- `collapsing_ceiling_falls_only_on_its_trigger`
- `leaving_stage_eight_does_not_drop_the_map_block_on_jill`

## Firebird token (type 28, counter 5) turns Jill into the bird

DOS probes `bird9`, `bird9b` and `bird9c` (board 6):
- The player object becomes type 56, 16x16, bottom-aligned, and 10 sparkles appear.
- The token stays on the board, and nothing is added to the inventory.
- Each new SHIFT or ALT press sets yd to -6. Gravity adds 1 per tick up to 8.
- Walking moves 4, 4, then 8 px per tick and stops dead on release.
- The control panel reads "SHIFT FLAP / ALT FIRE".
- The Jill token (counter 0) turns the bird back.

Saves keep type 56. Restoring a save that lost the token puts it back.

Not done yet: ALT fire (type 62).

## Hint apples (type 1 with a non-zero state)

DOS probes `fish1` and `fish2` (9.JN1, apple state 7 at (1072, 984)):
- Eating the apple opens VCL text 7 ("Fish") in a box and adds no score.
- The game is frozen while the box is up. Arrow keys leave it open; SHIFT closes it.
- The box measured from the DOS frame:
  - stone frame: x 96..288, y 32..156;
  - blue area: x 104..280, y 48..144;
  - title (first VCL line): centred in the top band;
  - body lines: centred.

The port opens the box only when the state names a non-empty VCL text. Apples whose state names an empty text (for example state 22 in 2.JN1) are left as plain apples. That last rule is a choice made in the port and has not been checked against DOS.

UP and DOWN scroll texts that are too long for the box, such as the 81-line help on the Ep3 3.JN3 apple. DOS's own handling of long texts has not been probed.

## BLINK platforms, High Jump stacking, boxed boulder — 2026-12-04

- **BLINK** (DMA code 0x81, tileset 41 tile 8, flags 0x21). All BLINK cells follow one clock that restarts when the level loads. One cycle is 128 ticks:
  - 32 ticks bright;
  - tiles 9 to 12, 8 ticks each;
  - 40 ticks gone;
  - tiles 11, 10 and 9 as it fades back in.

  The cells are solid whenever they are drawn (DOS `a2-blink1`: Jill falls about 64 ticks in). Solid during the fade-in is an inference, not a measurement.
- **High Jump**: the starting yd is -(16 + 4N) for N items (DOS `a2-hj0..6`).
- **Rolling rock (type 35)**:
  - A rock blocked sideways while airborne stops its x motion instead of reversing.
  - Its fall speed caps at 12.
  - On board 10 (Episode 2), switch #21 drops the boulder straight into the pit at column 70, where it rolls between x 1072 and 1120 (DOS `a2-boulder1`).
  - A rock that rolls freely off a ledge keeps its x speed (stage 5).

## Episode endings (state-3 checkpoints, `&*.mac` macros, closing pages) — 2026-12-04

- **Ending boards.**
  - Episode 1 board 50 is entered from 2.JN1 c15.
  - Episode 2 board 20.
  - Episode 3 board 14. There is also a hidden stone on board 2 (c199).

  Each has:
  - a checkpoint with JN **state 3**, the ending stone;
  - a page chain that starts at checkpoint counter **200**. Each page's `xd` names the next page's counter, and 0 ends the chain.
- **The pages.** Touching the stone shows the pages full-screen. Each page is the 320 x 200 view whose top-left world pixel is the checkpoint's position. DOS `a2-endk`: Episode 2 page 1 is c200 at (0,256), with the title text at screen y 36.
  - A key turns the page.
  - After the last page DOS returns to the start menu.
- **Macros.** On a board whose checkpoint string is `&name.mac`, DOS plays that macro from board load and ignores the keyboard (`a1-end1`: Jill moved without touching the stone).
  - MAC records: `flags`, values, then the time of the *next* record. The first record applies at tick 0.
  - Inputs: B1 is jump, B2 is fire, X is left/right, Y is up/down.
  - `END2.MAC` carries Jill onto c0 at tick about 221, and the port reaches it at tick 224.
  - The Episode 1 replay drifts, in DOS (`a1-end1`) and in the port. The port therefore starts the pages 36 ticks after the macro ends if the stone was not reached. This fallback is a port choice.
- **Extra Jill objects.** Ending boards place extra type-0 objects as figures on their pages. Only the first type-0 object is the player; the others are kept as inert records. As players they took the keyboard, and on Episode 2 board 20 one fell off the map and restarted the ending.
- **Limit.** Sprites placed on the pages are not drawn; only tiles and text are. DOS draws the Jill figure and the skull, for example. The DOS end screens also appear to fade in; the port cuts straight to them.
