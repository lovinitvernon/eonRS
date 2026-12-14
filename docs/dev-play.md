# Dev play: play the game and record it

You can record dev sessions either **from the launcher** (**Settings → Developer Tools** → **Dev Tools** tab / **Dev Launch (REC)** button) or by running `dev-play.bat` in the repo root. Both open the game in a window and record what you do, so
the session can be played back later exactly as you played it. Developers use these
recordings ("replays") to check that the game still gets as far after a code change.

This is a developer tool. Player builds of eonRS do not contain it.

## Starting it

1. Double-click `dev-play.bat` (or run it from a terminal in the repo folder).
2. The first time, it asks for your **game folder**. That is the prepared folder the
   eonRS launcher made from your game (it holds `exefs\code.bin`), not the `.3ds` or
   `.cia` file. Paste its path and press Enter, or just press Enter to use the folder
   this build was made from. Your answer is saved in `dev-play.local.ini`, which stays on
   your computer (git ignores it). Delete that file to choose again.
3. It builds the developer version of eonRS if needed. The first build takes a long
   time; later starts only take a few seconds.
4. The game window opens. Its title shows **REC** and the name of the replay file, for
   example `REC 2026-12-10_183005Z.txt`, followed by the speed.

You need Rust installed (https://rustup.rs) and the game lifted once (`cargo lift`, see
the README).

## While playing

| Key | 3DS button |
|---|---|
| A / S / Z / X | A / B / X / Y |
| Q / W | L / R |
| M or Enter | Start |
| N or Backspace | Select |
| T / F / G / H | D-pad up / left / down / right |
| Arrow keys | Circle pad |
| Mouse (left button) on the bottom screen | Touch |
| **F5** | **Mark a checkpoint** (recording only) |

A gamepad works too.

**Checkpoints.** Press F5 when the screen shows something you want the replay to
reproduce, such as a dialogue box or arriving in a new place. eonRS notes the moment
(the VBlank, a count of screen refreshes) and a fingerprint of the picture on screen.
When the replay is checked later, the picture at that moment must have the same
fingerprint.

## When you are done

Close the window. The console prints where the replay was saved, for example:

```text
dev-record: replay saved to <repo>\replays\auto\2026-12-10_183005Z.txt (3 checkpoints)
```

Every session gets its own file in `replays/auto/`, named after the time it started
(in UTC, hence the `Z`). Nothing is overwritten. These files hold only button presses and
timings, never game data. Git ignores `replays/auto/`; to keep a replay as a regression
test, copy it into `replays/` and add a line for it to `replays/manifest.txt`.

## Checking a replay

To check that a recording still plays back to the same pictures, run (it plays the
replay without a window, as fast as it can, up to the last checkpoint):

```powershell
cargo run --release -p eonrs-boot --features dev -- --verify-checkpoints replays\auto\2026-12-10_183005Z.txt
```

It prints one line per checkpoint (`same frame`, `DIFFERENT frame`, or `not reached`) and
fails if any checkpoint does not match. Checking renders every frame, so it takes about
as long as the session did.

## Good to know

- Recording is only on in the developer build (cargo feature `dev`) and only with the
  `--dev-record` flag, which `dev-play.bat` passes. A normal `--window` run records
  nothing.
- Extra words after `dev-play.bat` go to `eonrs-boot`, for example
  `dev-play.bat --input-script replays\01-house.txt` plays a saved replay first and lets
  you take over. What you press is added on top of the script, and the recording holds
  both.
- If the game stops on its own (an error), the replay is still saved. If the program is
  killed (Task Manager, a crash of the whole program), the replay is lost.
- `--render-threads N` sets how many CPU threads draw the picture (default: all).
