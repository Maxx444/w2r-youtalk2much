# You Talk 2 Much 0.2.1

A plugin for the [W2R Mod Loader](https://github.com/hastinbe/w2r-mod-loader-releases) (Warcraft II
Remastered 1.0.2.2818 and 1.0.2.3110). It stops unit voice lines from piling up: a new order reply, click, ready
or work done line of a unit kind waits until that kind's last line has finished, plus a gap you
choose. Only what you hear changes; nothing in the simulation does, and other players hear nothing
different.

0.2.x is a plain plugin on the stock mod loader (core 2.0.0 or newer). It merges You Talk 2 Much
0.1 with the design of Beau Hastings' **Quiet Unit Voices**; see Credits.

## What it does

- **Five groups**, each with its own on/off, scope and gap:
  Unit Clicks ('What?'), Order Replies, Building Clicks, Ready Lines (trained units), Work Done Lines.
  Unit clicks are off by default; the others are on.
- **The wait follows the line:** when a line plays, its group is busy for the line's own length
  plus the gap. A new line in that time is skipped, not queued, and does not extend the wait.
- **Scope:** *Same Unit Kind* (default) holds back lines of the same unit type only, so a Footman
  reply does not silence a Peasant. *All Units* holds back every line of the group.
- **Gap:** 0 to 2 s in 0.25 s steps, then 3 s. Default 0.25 s.
- **The game's routines still run.** Only the sound is skipped, so the click counter (and its
  annoyed lines) and the spot the Space bar jumps to keep working. Clicking the same unit again is
  left to the game.
- Real time: game speed does not change the waits. A new match clears them.
- Combat sounds, "we're under attack" and everything else are untouched.

## Settings

**Options > Sound > You Talk 2 Much** (applied when you press Apply):

- **Pace Unit Voices**: the master switch, on by default. Off plays everything as the game does.
- Per group: **Pace ...** (on/off), **Scope**, **Gap**.

The plugin manager card (the gear next to "N plugins loaded" on the title screen) has the master
switch, a **Debug Log** checkbox, a **Clean up match logs...** button and the credits. The
switch is only on the card, not on the game's Options screen.

With Debug Log on, the logs go in the plugin's own folder, `logs\w2r-youtalk2much\` (made if
missing); `w2r.log` gets only a one-line pointer. Off writes no file.

- **Launch log**, a new one each game launch, named by the time: `2026-12-06_00-01.log`.
- **Match log**, one per match, for the voice lines of that match:
  `match_2026-12-06_00-05-12.log`, made on the match's first voice line, so a match quit at once
  leaves no file. The launch log notes which match log each match went to.
- A file past about 10 MB goes on in `..._2.log`, `..._3.log`; nothing is dropped.
- At each launch, launch logs are deleted when they are neither among the last 50 launches nor
  from the last 14 days.
- Match logs are never deleted on their own. **Clean up match logs...** shows how many there are
  and their size, and deletes them only after you press **Delete** (the match being logged right
  now is left alone).

### Watch-only (for comparing)

With **Debug Log** on and **Pace Unit Voices** off (or a group's **Pace ...** off), nothing is
paced but every voice line is still logged as `passed`, with its length and `heard yes/no`:
whether the sound's buffer really started playing. So with another voice plugin on (Quiet Unit
Voices), the match log shows what it let through. `tools\compare-logs.py <match logs>` sums a
log up per group: lines asked for, heard and held back.

## Install

It is not in the plugin index. In the W2R Mod Loader app:

1. Settings: turn on **Allow native plugins (DLLs) from files**.
2. Installed tab: **Install from file...** and pick `w2r-youtalk2much-0.2.1.zip` (or drop it on the
   window). Approve `game.read` and `hooks.raw` (hooks on the game's voice routines).

**Turn Quiet Unit Voices off** while this is on: both skip lines, so with both you hear less than
either alone.

## Capabilities

- `game.read`: symbol lookups (`SoundTable`, `UnitTypeFlags` and the six routines) and reading
  `UnitTypeFlags` to tell buildings from units.
- `hooks.raw`: hooks on `SoundAck`, `SoundUnitD`, `SoundTrainedReady`, `SoundUnitReady` (each runs
  the game's routine unchanged, after noting the group and the unit's type) and on `SoundPlayNear` /
  `SoundPlayFar` (the only place a play is skipped). `symbol_address` for `SoundTable`, to read a
  line's length. Reads of game memory in the hooks (the unit's type byte, the sound table entry,
  the sound buffer's format) are fault-safe (`ReadProcessMemory` on the game's own process).
  Nothing is written to game memory.

## Known limits

- A skipped order reply also loses its subtitle line.
- A ready line is keyed by the building that trained the unit (the game passes the building), so
  with Same Unit Kind two barracks of the same type finishing together share one wait, whatever
  they trained. Quiet Unit Voices behaves the same.
- A sound whose buffer cannot be asked for its format is timed as 22050 Hz 16-bit mono.
- The hooks note one line at a time; the game plays its voice lines on one thread, so that holds.

## Tested and untested

Tested: unit tests (pacing, scopes, gaps, defaults, manifest, log names, which launch logs are
kept, the 10 MB roll-over) and the 32-bit build. Launch and match logs seen in the game
(build 2818, 2026-12-06 to 12-09); the clean-up button not yet.

Build 1.0.2.3110 (0.2.1): the four voice routines moved but are the same code apart from call
addresses, and the routine that reads `SoundTable` is byte-for-byte the same, so the unit type
byte and the sound table layout the plugin reads are unchanged. Not yet run on 3110.

In the game (2026-11-22, observer / live watch): every group paced, unit clicks paced once turned on,
settings changes applied, waits matched each line's length plus the gap. The voices go through
`SoundPlayNear`; `SoundPlayFar` was never used.

Not yet tested in the game: playing a match yourself (order spam with one unit and a mixed
group), scope All Units, gaps 0 / 2 / 3 s, slowest and fastest speed, same-unit annoyed clicks,
Space bar jump, replay view, a multiplayer match (no desync), ships, flyers and heroes.

## Build

```
rustup target add i686-pc-windows-msvc
cargo test --target i686-pc-windows-msvc
cargo build --release --target i686-pc-windows-msvc
powershell -ExecutionPolicy Bypass -File tools\package.ps1
```

The package is `out\w2r-youtalk2much-0.2.1.zip` (`plugin.json`, the DLL, README, LICENSE).

## Credits

- By **Maxx444**, written with AI assistance. Requested by **dannyldd**.
- The idea of pacing unit voices comes from **NGAS** (New Generation Audio System) for War2Combat
  by **dannyldd**, **Ed Gorod** and **Mistral**.
- The per-unit-kind pause and the skip-at-the-play-routine design come from **Quiet Unit Voices**
  by **Beau Hastings** (his port of dannyldd's NGAS to Remastered).
- Built on Beau Hastings' [W2R SDK](https://github.com/hastinbe/w2r-sdk) (MIT) and his mod loader.
- No NGAS or Quiet Unit Voices code is used; the code here is new.

## Licence

MIT, see [LICENSE](LICENSE).
