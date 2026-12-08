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

## Next steps

1. Find the script thread list at runtime: during the prologue, threads
   are running and named programs are loaded; scan for the thread array
   (count changes as missions start and end) with the `am-memscan` tools.
2. Find where a thread is started (the function that takes a program and
   creates a thread). Hooking it lets AmericanM allow only an allow-list,
   the way FiveM handles GTA V's single-player scripts.
3. Find which program the game starts first on a new game, and replace its
   effect with ours: player model, spawn point from the server, no HUD
   missions.
4. First-run screens (legal notice) only appear in a fresh data folder:
   keeping a prepared sandbox profile (settings only, no story save) may
   remove them without any hook.

Rollback is easy throughout: all of this is runtime-only and keyed to the
exact build.
