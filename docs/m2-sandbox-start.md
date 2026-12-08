# M2: starting a story-free sandbox (findings so far)

Goal: a session boots straight into the open world with the player standing
there: no legal/intro flow, no prologue, no missions, no single-player phone.
Game files stay read-only, so this has to happen at runtime.

## What a fresh session does today (build b99f876b, 2026-12-08)

With the empty sandbox data folder AmericanM uses, the title runs its
first-run flow: account prompt, legal notices ("Dalej"/Next), the intro
cinematic with credits, then the story prologue (a prison section, then a
store robbery mission). Skipping is possible only in places. The language
followed the console's system language (Polish) even with `LARP_LANGUAGE=en`.

## Experiment 1: leave out the story scripts (result: game crashes)

The story's scripts are a separate archive, `pack\story000\story000_script.rpf`
(78 MB, against 4.3 MB for the base `script.rpf`). To test whether the game
runs without it, the game folder was presented through a *view*: a folder of
directory junctions and hard links to the original files, with that one file
left out, given to larp as the game folder (larp mounts the exe's folder as
the title's `G:` drive and passes the title's own file access through).
Nothing in `D:\Games\XboxGame` was written.

| Run | View | Result |
|---|---|---|
| Test | everything except `story000_script.rpf` | Fatal error about 30 s after boot, exit `0x80000003`; crash context shows game state "running", 0 script threads, no player |
| Control | everything (same method) | Normal boot, player in the world after 70 s |

So the view method works, and **the game needs the story script archive to
start**. Hiding story files is not a way to M2. (The title's crash handler
tried to upload a minidump to its crash service; larp lets titles reach
loopback only, so nothing left the PC.)

## What the crash context shows

The title keeps, and prints on a crash, its current script program, the
number of running script threads, the current mission name and stage (as
hashes), the current "SRL", anim scene, and pool counts. So the RAGE-style
script machinery (threads running programs, a mission tracker) is there,
and that state is in memory somewhere. The report's strings are obfuscated
in the exe (only `DEBUG INFO` and `ScriptStore` appear as plain text), so
they cannot be used to find the code statically by a simple string search.

## Experiment 2: no boot screens (result: straight into the world)

All addresses are RVAs in build b99f876b and were read with the tools in
`crates/am-memscan/examples` (`disasm`, `refs`, `switches`, `dump`,
`slots`, `sample`) in larp's prepared image and in running games.

**How the title boots.** A session state machine (state word `0x98f828c`)
runs blocking states: 3 waits for the first UI screen and then signs the
local user in (larp's offline user), 6 loads the profile settings, 13 waits
while the boot UI flow is active, runs the title's own checks, applies the
game mode and goes idle. The boot UI flow (hash `0xBAAB6434`) is every
screen before the game: account choice, legal pages, intro movies, menus.
It is started by one call (`0x21b8e70`). After state 13 the title starts the
world session by itself (run state `0x71275b8` becomes 2); the menu's
"start" would restart it (state 7). The title has one mode, 1, named
"Americas World".

**What AmericanM changes** (`apps/am-client-dll/src/boot.rs`, at run time
only, keyed to this build, off with `AMERICANM_BOOT_SCREENS=1`):

1. The flow-start call is pointed at a function that does nothing.
2. The blocking states call a reduced update each pass (five call sites);
   those calls also run a tick of ours on the main thread. In state 3 the
   tick restarts and completes the "UI screen shown" signal (`0x78ac9c8`)
   the way a UI node does on entering and leaving, which is all state 3
   waits for before its sign-in step.
3. Nothing else: sign-in, profile, the title's checks and the session start
   all run as before.

Redirects go through a 14-byte jump near the image and only replace a
`call rel32` that still holds the expected target (`hook.rs`).

| Run | Result |
|---|---|
| Flow off only | Black screen: state 3 waited for the UI signal forever |
| + UI signal | States 3 → 6 → 13 → idle in 15 s, world session running at 26 s |
| + our own "start game" (mode 1) | Crash: restarting the running session freed a manager (`0x92d8270`, watched with `AMERICANM_BOOT_WATCH`) that the next frame used |
| Without our start | **No screens: the world loads and the game runs**, about 30 s after launch instead of about 200 s through the screens |

What still runs: the story. The world session starts the story's scripts,
so the prologue's prison plays. That is the next step.

## Next steps

1. Script threads: during a no-screens boot the crash context showed 0
   threads at 26 s, so the story scripts start after the session. The
   script store (`0x9dd7bc8`, a pool of 1100 `.zscript` slots, 368 loaded
   during the prologue) holds programs by hash; find where a program gets a
   thread and allow only a list (none of the story's).
2. Without the story nothing ends the loading screen or places the player
   (the session put the player at (0, 0, 1)): the `spawn` resource (#12)
   and an end-of-loading call do that instead.
3. Custom loading screens: the overlay (am-nui) can show a server's
   loading page from launch until the player is placed.
