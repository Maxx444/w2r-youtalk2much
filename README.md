# You Talk 2 Much 0.2.2

You Talk 2 Much spaces out unit voices in Warcraft II Remastered. If you give several orders
in a row, you hear the first reply. The plugin skips extra replies until the line ends and
your chosen gap has passed. Only your audio changes. Other players hear the game as usual.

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

## Install

For Warcraft II Remastered 1.0.2.3117, use the
[W2R Mod Loader](https://github.com/hastinbe/w2r-mod-loader-releases) with core 2.310.0 or newer.
The manifest also supports game build 1.0.2.3110.

1. Close the game. Download `w2r-youtalk2much-0.2.2.zip` from the
   [releases page](https://github.com/Maxx444/w2r-youtalk2much/releases) and leave it zipped.
2. In the W2R Mod Loader app, open Settings and turn on **Allow native plugins (DLLs) from files**.
3. On the Installed tab, choose **Install from file...** and select the zip.
4. Approve `game.read` and `hooks.raw`. Turn off **Quiet Unit Voices** if enabled.
   Both plugins skip lines, so running them together can silence extra replies.
5. Start the game. Open the gear next to "N plugins loaded" on the title screen to find the plugin.

You can also install it from the command line.

```
w2r-loader allow-native-files on
w2r-loader install-file w2r-youtalk2much-0.2.2.zip
```

To remove it, use the Installed tab or run `w2r-loader remove w2r-youtalk2much`.

## Where it is on

Pacing is on by default. Open **Options > Sound > You Talk 2 Much** to adjust **Pace Unit Voices**
or change each group's **Pace**, **Scope** and **Gap**. Press **Apply** to save your settings.

The plugin manager card also has the master switch, **Debug Log**, **Clean up match logs...**
and the credits.

## Log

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

## Capabilities

- `game.read`: symbol lookups (`SoundTable`, `UnitTypeFlags` and the six routines) and reading
  `UnitTypeFlags` to tell buildings from units.
- `hooks.raw`: hooks on `SoundAck`, `SoundUnitD`, `SoundTrainedReady`, `SoundUnitReady` (each runs
  the game's routine unchanged, after noting the group and the unit's type) and on `SoundPlayNear` /
  `SoundPlayFar` (the only place a play is skipped). `symbol_address` for `SoundTable`, to read a
  line's length. Reads of game memory in the hooks (the unit's type byte, the sound table entry,
  the sound buffer's format) are fault-safe (`ReadProcessMemory` on the game's own process).
  Nothing is written to game memory.

## Build

```
rustup target add i686-pc-windows-msvc
cargo test
python tools/package.py
```

The script builds the 32-bit DLL, creates `dist/w2r-youtalk2much-0.2.2.zip` and prints
SHA-256 checksums for the DLL and zip.

## Tested and not tested

The unit tests cover pacing, scopes, gaps, defaults, the manifest, log names, retention
and file rollover.

In the game:

- **0.2.2 on 3117** (2026-12-16 to 12-29): dozens of full matches, most of them multiplayer
  with up to 8 players, with every group on and all gaps at 0 s. Order replies, clicks, ready
  and work done lines were all paced, for land units, ships and flyers.
- **0.2.1 on 3110**: the logs show voice lines played and skipped. 0.2.2 has not been checked
  on 3110.
- **0.2.0 on 2818** (2026-11-22, observer / live watch): every group paced, unit clicks paced
  once turned on, settings changes applied, waits matched each line's length plus the gap.
- The launch and match logs work. The voices go through `SoundPlayNear`; `SoundPlayFar` was
  never used.

Not yet checked in the game: scope All Units, gaps of 2 and 3 s, slowest and fastest speed,
same-unit annoyed clicks, Space bar jump, replay view, heroes and the log cleanup button.
Multiplayer matches were played, but not compared between players for a desync; the plugin
only skips sounds and writes nothing to the game.

### Known limits

- A skipped order reply also loses its subtitle line.
- A ready line is keyed by the building that trained the unit (the game passes the building), so
  with Same Unit Kind two barracks of the same type finishing together share one wait, whatever
  they trained. Quiet Unit Voices behaves the same.
- A sound whose buffer cannot be asked for its format is timed as 22050 Hz 16-bit mono.
- The hooks note one line at a time; the game plays its voice lines on one thread, so that holds.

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
