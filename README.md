# Jill of the Jungle Recomp

A native Windows version of Epic MegaGames' **Jill of the Jungle** trilogy (1992). It runs the original game logic, translated from the DOS executables, with modern display, controller and audio support built around it.

![The same moment at 100% and with the 75% view zoom](docs/images/compare-ep2-stone.png)
*Episode 2: the original framing (left) and the 75% view zoom (right), both drawn with whole-pixel scaling.*

This is a personal research project, built with a lot of care over many iterations. It isn't a quick decompile-and-ship job, and it isn't a remake. The aim is that every jump, enemy and sound effect behaves exactly as it did on a 1992 PC, while the game looks, sounds and controls the way you'd expect from a game you play today.

You need your own copy of the game files. None are included.

---

## Contents

- [Think of it like a recompilation](#think-of-it-like-a-recompilation)
- [What you need](#what-you-need)
- [Quick start](#quick-start)
- [Features](#features)
- [The 75% view zoom](#the-75-view-zoom)
- [How accuracy is checked](#how-accuracy-is-checked)
- [Audio](#audio)
- [The Vogons patches, and why this takes a different route](#the-vogons-patches-and-why-this-takes-a-different-route)
- [Original bugs: fixed or kept](#original-bugs-fixed-or-kept)
- [Handhelds](#handhelds)
- [Linux and macOS](#linux-and-macos)
- [Troubleshooting](#troubleshooting)
- [Why play it this way](#why-play-it-this-way)
- [Building from source](#building-from-source)
- [Credits and licence](#credits-and-licence)

---

## Think of it like a recompilation

Console fans will know the idea from the N64 recompilation projects. The game's own code runs natively on a modern PC, and everything around it is rebuilt for today's hardware.

Jill of the Jungle is a 16-bit real-mode DOS program, which an automatic recompiler can't translate, so this port was done by hand, function by function:

1. **Disassemble** each episode's EXE in Ghidra. The EXEs carry their original debugging symbols, so routines keep their real names: `msg_player`, `updbkgnd`, `p_reenter`, `dodemo` and so on.
2. **Translate** each routine into Rust, keeping its arithmetic, its order of operations and its 16-bit quirks.
3. **Check** the translation against the real game running in DOSBox (see [How accuracy is checked](#how-accuracy-is-checked)).

The result is the original game logic running natively. The DOS hardware it relied on (timer chip, VGA card, Sound Blaster, AdLib) is replaced with modern equivalents, rebuilt from how the original behaved.

Each episode is ported from its own EXE, because Epic changed behaviour between releases. Episode 1 follows v1.2(d), and Episodes 2 and 3 follow v1.0.

## What you need

- **Windows 10 or 11, 64-bit**, with a graphics card that supports DirectX 12 or Vulkan. Anything from the last decade is fine.
- **Your own Jill of the Jungle game files.** Any of these work:

| Source | Status |
|---|---|
| Separate episode folders: Ep1 v1.2(d), Ep2 v1.0, Ep3 v1.0 | Tested and played through |
| *The Complete Trilogy* v1.2(c) floppy, installed (one folder) | Tested: every level route, the demos and the board checks |
| [GOG: Jill of the Jungle: The Complete Trilogy](https://www.gog.com/game/jill_of_the_jungle_the_complete_trilogy) (free) | Should work; not yet confirmed |

The game only reads the data files: levels, graphics, sounds and music. The EXE you own doesn't matter, because the game logic comes from this port, so mixed versions are fine.

## Quick start

1. Download the latest release and unzip it anywhere.
2. Copy your Jill game files into the `game` folder. One episode or all three together both work; they don't clash.
3. Double-click **Play Episode 1 - Jill of the Jungle.cmd**, or the Episode 2 or 3 script.

The episode menu opens. Pick an episode, or **Settings**.

| Key | Action |
|---|---|
| Arrows | Move, climb, swim |
| Shift / Alt | Jump / throw |
| F1 | Help (as in DOS) |
| F2 | Settings |
| F6 / F9 / F10 | Video mode (VGA, EGA, CGA) / scanlines / aspect ratio |
| F11 / F12 | Frame rate / fullscreen (Alt+Enter also works) |
| S / R | Save / restore |
| Esc | Menu |

Gamepads work out of the box, Xbox and PlayStation pads included (DualSense over Bluetooth too), and every button can be rebound in Settings.

## Features

The highlights are below; [docs/FEATURES.md](docs/FEATURES.md) has the complete list.

**Faithful underneath**
- Original game logic for all three episodes, including enemy AI, physics, triggers, transformations, saves and the attract-mode demos.
- The original DOS tick rate for each episode: about 19.4 Hz for Episode 1 and 18.2 Hz for Episodes 2 and 3, the speeds the games really ran at under their own timer code.
- The original menus, level-entry messages, help text and ending pages.
- VGA, EGA and CGA graphics, switchable live with F6, using each tileset's original EGA and CGA colours.

**Modern on top**
- **60 or 120 FPS** presentation with smooth in-between frames, while the game itself still runs at its original speed. A "classic" mode shows only the original frames.
- **Integer scaling**: every original pixel becomes an exact block of screen pixels. No shimmer and no uneven rows.
- **Widescreen (16:9)**: more of the level visible left and right, with no stretching.
- **75% view zoom**: see [below](#the-75-view-zoom).
- **Scanlines**: a VGA mode that models the monitor's doubled scan lines with soft beams, plus a stronger "dark" mode.
- **Controller support** with rebinding.
- **Portable save slots** kept in the `saves` folder next to the game, separate from the DOS game's own saves.
- **Episode menu** with all three episodes and Settings.
- **Settings panel (F2)**: audio drops to half volume while it's open.

## The 75% view zoom

Jill was designed for a 320×200 screen, where the play area is a window about 15 tiles wide and 9 tall. On a modern screen that view feels cramped: enemies and pits appear right on top of you.

The zoom keeps the HUD (side panel, title bar, status line) at its normal whole-pixel size, and draws the play area with world pixels three-quarters that size. At 4K, for example:

- HUD pixels are 8×10 screen pixels, the same as without zoom.
- World pixels are 6×8: still exact blocks, never resampled.
- The play area window stays the same size, but shows **about a third more level in each direction**, roughly 78% more area. Widescreen adds more on top of that.

![Episode 1 castle, normal and zoomed](docs/images/compare-ep1-castle.png)
![Episode 1 map, normal and zoomed](docs/images/compare-ep1-map.png)

The details that make it work:
- **No pixel shimmer:** the camera moves in whole world pixels, so the picture stays sharp while scrolling, and scanlines stay locked to the rows.
- **The enlarged view counts as "on screen":** an enemy you can see in the wider view behaves as it would if the original screen showed it. Without zoom, the original rules apply exactly.
- **Composed on the GPU:** the HUD and play area are combined on the graphics card, so the zoom costs next to nothing, even at 4K and 120 FPS.

Why it helps: you see hazards coming in time to react, as you would in a modern platformer, yet every tile is still an original, unfiltered pixel.

## How accuracy is checked

"Feels right" isn't the standard here. The port is checked against the real game.

- **Attract-mode demos:** each episode's recorded demos (7 in total) are played through the port and compared, tick by tick, with traces captured from the original game in DOSBox. Player position, level and health match on every tick. The only differences are a few known one-tick lags in when the trace was sampled.
- **DOSBox scenario harness:** a test rig starts the same level or saved game in both DOSBox and the port, feeds both the same inputs, and compares the game state on every tick. It also compares the play-area pixels and every map tile at checkpoints. Dozens of scenarios across all three episodes run clean.
- **Level routes:** an automated walk checks that every board in every episode loads, and that each episode's winning checkpoint can be reached.
- **Hundreds of unit and integration tests**, many reproducing bugs found in playtesting, each confirmed against DOS before being fixed.
- **Hand playtesting:** the author has played the builds across many iterations, including Episode 3 to the end and most of Episode 2. Each reported bug was reproduced from the player's actual save and compared against DOS from that exact state.

That last step matters. Some reported problems turned out to be bugs in the *original* game: DOSBox, run from the same save, behaves identically. Those are listed under [Original bugs](#original-bugs-fixed-or-kept).

## Audio

**Sound effects:**
- **The original samples:** the effects are the game's own unsigned 8-bit samples, played at the exact rate DOS used. That's 6,250 Hz for Episode 1 and about 6,088 Hz for Episodes 2 and 3, taken from the Sound Blaster timing values in the code, not from the file headers, which differ.
- **One sound channel, like the Sound Blaster:** a new sound only cuts in if its priority is at least that of the one playing. That's why the jump sound doesn't stomp on important effects, the same balance players heard in 1992. Getting the jump sound right wasn't simply a volume tweak; it came from porting this priority rule exactly.
- **Matched to DOSBox recordings:** the port's mixed effects were compared with DOSBox recordings of the same moments. The volume envelopes correlate at 0.97 to 0.997, with the same peaks.
- **Real bugs fixed along the way:** an early build decoded the samples as signed data, which distorted every effect; that was found and fixed against the DOS output.

**Music:**
- **How it's played:** the CMF music runs through an emulated AdLib/OPL FM synthesiser (libADLMIDI), level-matched to DOSBox's output with the same tonal balance. It plays in gentle pseudo-stereo (the DOS game itself is mono) and can be switched to an optional softer cymbal filter.
- **Tempo, exact to the original timer:** Episodes 2 and 3 only step the music on coarse timer checks and throw the remainder away, so DOS plays their songs 0.93% slower than the files ask for. The port reproduces that. The same analysis explained an old puzzle: with digital sound off, DOS plays the music 15.4% slow.

## The Vogons patches, and why this takes a different route

The [Vogons thread "Jill of the Jungle Sound Effects"](https://www.vogons.org/viewtopic.php?t=31501) is the best research on these games. NewRisingSun's JILLUPD and JILLFM patches, with K1n9_Duk3's analysis, fix real problems in the DOS versions. This project took all of it into account. Here's how each issue comes out in this port:

| Issue on real DOS hardware | JILLUPD / JILLFM | This port |
|---|---|---|
| "Growling" effects on SB16 (byte-by-byte DSP writes) | Updates to v1.2(d), which plays effects by DMA | No Sound Blaster at all: samples play directly |
| Effects dropping out (speed-sensitive IRQ detection, SB16 DMA quirk) | Patched timing loops and DMA mode | Not applicable |
| Sample cache overflow corrupting later sounds | Bigger cache slots | Not applicable: sounds aren't cached in 6 KB slots |
| v1.2(d) water and lava stop animating (compiler bug) | Patched | Found independently in the disassembly; animated |
| v1.2(d) switches don't redraw | Patched | Not applicable: the whole screen is drawn every frame |
| v1.2(d) music ignores note velocities | Routes music to SBFMDRV 1.22 | Episodes 2 and 3 are ported from v1.0, which used the SBFMDRV-era player |
| Knife picked up twice, torch hurting after its flame is gone | Fixed, which broke the Episode 1 demo | **Kept**: the demo depends on it, and all 7 demos stay in sync |
| Ep2/Ep3 demons: one-hit with the spinning blade in v1.0, six hits in v1.2 | Left as v1.2 | v1.0 behaviour: our tables match the thread's findings exactly |
| Mixer overwritten, `BLASTER` ignored, Windows 98 issues | Patched | Not applicable |

The patches fix a DOS program so it survives on real 1990s hardware. This port doesn't need that hardware, so most of those problems never arise. The fixes that change *gameplay* are handled with care: anything that would break the original demos stays original, and real softlocks get an explicit fix (next section).

## Original bugs: fixed or kept

Each of these was confirmed in DOSBox before any decision was made.

**Fixed:**
- **Drowning softlock** (all versions): dying in water at the very bottom of a map never ends, so Jill disappears and never respawns. Being held at the map edge now counts as landing.
- **Episode 3 level 12 bridge trap** (v1.0): the start bridge's one-use triggers are gone after a death, which strands you. Epic fixed this in v1.2 by changing the level; the port re-arms the triggers when you respawn.
- **Episode 1 water and lava** (v1.2(d)): they animate, as in v1.0.

**Kept, because they're part of the game:** the knife double pickup, torch damage, the phoenix that hovers in Episode 3 level 3, and the demons' v1.0 weakness.

## Handhelds

Controller support, integer scaling, 120 FPS and an adjustable view make this a natural fit for Windows handhelds such as the **ROG Ally** or **Legion Go**. Plug-and-play pad support with rebinding, sharp pixels on a 1080p panel, and the 75% zoom to see more on a small screen add up to a good way to play Jill on the couch or on the go.

## Linux and macOS

The release is a Windows build. Neither route below has been tested yet; reports are welcome.

**Linux, including Steam Deck**
- **Easiest, through Proton or Wine:** add `Jill of the Jungle Recomp.exe` to Steam as a non-Steam game and force a Proton version, or run it with Wine. Graphics (through Vulkan) and audio should work. Gamepads are the open question: the build reads pads through a Windows-only API (`Windows.Gaming.Input`), which Wine and Proton only partly support. The keyboard always works.
- **Native:** the window, graphics (wgpu) and audio (rodio) libraries are cross-platform, and the music player already looks for `libADLMIDI.so`. `cargo build --release -p jill-cli` on Linux should give a playable keyboard-only game. Native pad support would need a cross-platform controller library.

**macOS**
- **Through CrossOver or Wine:** the Windows build may run, with the same gamepad caveat as on Linux.
- **Native:** wgpu draws through Metal, and the music player looks for `libADLMIDI.dylib`, so a native build from source is plausible, again keyboard-only until pads get a cross-platform path.

## Troubleshooting

**"Jill of the Jungle was not found in ..."**
The `game` folder is missing the episode's files. Check that `JILL1.SHA` (or `JILL2.SHA`, `JILL3.SHA`) and `JILL.DMA` are in it. If you have the GOG version, copy the files from its install folder, not from the DOSBox launcher folder.

**The window opens, then closes straight away, or says no adapter was found**
Update your graphics driver. The game needs DirectX 12 or Vulkan; any GPU from roughly the last decade, including integrated graphics, supports them.

**No music**
The `audio` folder must stay next to the exe; the music player (`libADLMIDI.dll`) lives there.

**Only have the floppy image (`.ima`) of the Complete Trilogy?**
Install it once in [DOSBox Staging](https://www.dosbox-staging.org/) and copy the installed `JILL` folder's contents into `game`. Mount the image as drive A (`imgmount a <file>.ima -t floppy`) and a folder as C (`mount c <folder> -freesize 200`), make a `\jill` directory first, then run `A:\INSTALL`.

**Want to compare with the original?**
Install [DOSBox Staging](https://www.dosbox-staging.org/) and set `JILL_LAUNCH_DOS=1`. The episode menu then starts the original DOS programs for side-by-side play.

**Saves and settings** live in the `saves` folder next to the game, so the whole folder is portable (a USB stick, another PC). Without a `saves` folder they go to `%APPDATA%\Jill of the Jungle Recomp`. The original DOS saves are never touched.

## Why play it this way

Jill of the Jungle came out in 1992. It was one of Epic MegaGames' first big hits, and one of Tim Sweeney's earliest games: a colourful 256-colour VGA platformer, at a time when most PC platformers were EGA. It had digitised Sound Blaster effects, an AdLib soundtrack by Dan Froelich, and transformations into a frog, a firebird and a fish.

Today you can play it in DOSBox, and that's excellent, but you inherit DOS-era friction: emulator speed settings that affect the music, Sound Blaster detection, scaling that's rarely pixel-perfect, and keyboard-only controls. This port keeps the game exactly as it was and removes that friction: sharp scaling at any resolution, a pad in your hands, 120 FPS smoothness, and a wider view when you want it.

## Building from source

You need [Rust](https://rustup.rs/) (stable). Release builds are made with the `x86_64-pc-windows-gnu` toolchain.

```powershell
cargo build --release -p jill-cli
```

The program is `target\release\jill.exe`. Run it with your game folder:

```powershell
target\release\jill.exe run --data-dir <your game folder> --episode 1 --launcher
```

Tests that need the original data read it from `JILL_DATA_DIR` (Episode 1), `JILL_DATA_DIR_EP2` and `JILL_DATA_DIR_EP3`; without them they're skipped. Music playback needs `libADLMIDI.dll` in an `audio` folder next to the exe.

## Credits and licence

- **Jill of the Jungle** © 1992 Epic MegaGames, by Tim Sweeney and team, with music by Dan Froelich. This project includes no game data and isn't affiliated with or endorsed by Epic Games.
- **Research credits:** the Vogons community (NewRisingSun, K1n9_Duk3 and others) and the [ModdingWiki](https://moddingwiki.shikadi.net/wiki/Jill_of_the_Jungle) for file formats. Allen Pilgrim's released Xargon source code, which shares Jill's engine, was used to cross-check translations.
- **Tools:** Ghidra for disassembly, and DOSBox Staging as the reference for every comparison.
- **Music playback:** [libADLMIDI](https://github.com/Wohlstand/libADLMIDI) (LGPL 2.1 / GPL 3).
- **Development:** researched, directed and playtested by the author; code written with Claude (Anthropic).

The source code is under the Mozilla Public License 2.0 (see `LICENSE`). Parts of the application shell started from an earlier open-source Rust project under the same licence.
