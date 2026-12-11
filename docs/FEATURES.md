# Feature list

Written by Jeremy:
Hi, everyone. Jill of the Jungle is a much love game for my childhood and over the past year I have been building a recompilation style version of the trilogy so that they run without Dos Box and with enhancements. With the release today, I'm proud to mention that there are so many features I'd like people to experience. 

Starting with the graphics, care has been taken to ensure integer scaling at both a 100 percent and 75 percent view zoom. I came up with the idea of showing more of the game map when adjusting an FOV slider in a modern game.  I also realized that the game was typically played on a smaller CIT monitor and so even just a 27 inch monitor these days, let alone a Television, it means that the game looks too zoomed in or disproportionate, so please enjoy that extra view screen really transformed my enjoyment playing it. 

. Extra effort was applied in the sound and music playback, where I considered the Vogon forum patches, Personal AB comparisons to my original hardware with a sound blaster Pro and then using AI agents to further verify timings, Volume levels, comma, and just overall sound quality.  It sounds awesome to me!

Other quality of life features include a better save system that work like save states but still integrate naturally with the game's own menu system. Just hit F 2 at any time for the settings and I recommend starting in full screen at 60 or 12hz, 16:9 aspect ratio, 75% zoom and VGA scan line effect on.  I do have the PS5 Dualsense controller which was used alongside keyboard for play testing.  Managed to get precice feeling movement with analog sticks (Dpad great also). 

I've tried to make it easy to get your own source game files ready and so you just need to put them in the game folder and then use the launcher provided.  

Full credit is provided where used and I am releasing this work as a thank you to everyone keeping DOS gaming alive.  
Thanks.

Everything Jill of the Jungle Recomp does is listed below. "Original" means it behaves as in the DOS game. "Added" means it's new in this version.

## The game itself (original)

- All three episodes: *Jill of the Jungle*, *Jill Goes Underground* and *Jill Saves the Prince*.
- Game logic ported routine by routine from each episode's own DOS executable (Episode 1 from v1.2(d), Episodes 2 and 3 from v1.0). That covers player movement and physics, every enemy and object, triggers, switches, doors, keys, lifts and bridges, and the frog, firebird and fish transformations.
- Each episode runs at its original tick rate: about 19.4 Hz for Episode 1 and 18.2 Hz for Episodes 2 and 3.
- World map, level-entry messages, in-game help text (F1), story pages, ending pages and the high-score table.
- The main menu's **Demo** plays the recorded attract demos in a loop, as DOS did (one for Episode 1, three each for Episodes 2 and 3). Any key returns to the menu.
- Original keys and toggles: N for noise, T for turtle (half speed), S and R for save and restore, Q to quit, Esc for the menu.
- Original quirks kept on purpose: the knife you can pick up twice, torch damage after the flame has gone, the hovering phoenix in Episode 3 level 3, and the v1.0 demons the spinning blade kills in one hit.
- Episode 2 and 3 music tempo matches the original timer, which plays songs 0.93% slower than the files ask for.

## Display (added)

- **60 or 120 FPS** with smooth in-between frames, or **Classic** mode showing only the original frames (F11).
- **Integer scaling:** every original pixel becomes an exact block of screen pixels.
- **Widescreen 16:9** shows more of the level, with no stretching (F10).
- **75% view zoom:** the play area shows about a third more level in each direction while the HUD keeps its size, and every pixel stays whole.
- **Scanlines** (F9): VGA, which models the monitor's doubled scan lines with soft beams, or a stronger Dark setting.
- **Video modes** (F6): VGA, EGA or CGA, switchable live, using each tileset's original EGA and CGA colours.
- **Fullscreen** (F12 or Alt+Enter).
- The zoom is composed on the GPU, so it stays cheap even at 4K and 120 FPS.

## Controls (added)

- Gamepads work out of the box: Xbox, PlayStation (DualSense, DualSense Edge, DualShock 4, over USB or Bluetooth) and other XInput pads.
- Every pad button can be rebound in Settings, and the bindings can be reset to defaults.
- The Settings panel and the episode menu can be driven entirely with a pad.

## Menus and saves (added)

- **Episode menu** at startup, listing all three episodes (numbered) and Settings. Choosing an episode starts it, and pictures are drawn from your own game files.
- **Settings panel** (F2 or the pad's Menu button): display filter, integer scaling, aspect ratio, view zoom, video mode, frame rate, FM cymbal filter, fullscreen, invincibility, controller bindings, a controls reference, and Resume.
- **Save slots** like the original's, stored in the `saves` folder next to the game (portable), separate from the DOS game's own saves.
- Settings are remembered between sessions. Invincibility deliberately isn't: every launch starts at normal difficulty.

## Audio

- **Original samples** (original), at the exact playback rate the DOS code used: 6,250 Hz for Episode 1 and about 6,088 Hz for Episodes 2 and 3.
- **One digital channel** (original), with the Sound Blaster version's priority rule: a new sound only cuts in if its priority is at least that of the sound playing.
- **Original AdLib soundtrack** through an OPL FM synthesiser (libADLMIDI), level-matched to DOSBox. *Added:* gentle pseudo-stereo, and an optional softer cymbal filter.
- *Added:* audio drops to half volume while the Settings panel is open.

## Fixes for original bugs (added, on by default)

Each was confirmed in DOSBox before it was fixed.

- **Drowning softlock:** dying in water at the very bottom of a map no longer leaves Jill gone with no respawn.
- **Episode 3 level 12 bridge:** the start bridge's one-use triggers are re-armed after a death, so it can't strand you. Epic made the same fix in v1.2 by changing the level.
- **Episode 1 water and lava** animate. The v1.2(d) compiler bug froze them.

## Game file support (added)

- Works with your own files from any of these:
  - separate episode folders (Ep1 v1.2(d), Ep2 v1.0, Ep3 v1.0)
  - the v1.2(c) *Complete Trilogy* floppy, installed into one folder
  - the GOG release, which should work but isn't confirmed yet
- All three episodes can share one `game` folder.
- The game only reads your data files and never changes them.

## Extras for the curious (added)

- With DOSBox Staging installed and `JILL_LAUNCH_DOS=1` set, the episode menu starts the original DOS programs, for side-by-side play.
- The `jill.exe data verify` command checks that a game folder has everything an episode needs.
- Command-line tools that dump the original formats (DMA, SHA, JN, VCL, CFG) for modders.
