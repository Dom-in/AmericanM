# M1: finding the player's transform (probe session)

The executable has no type information, so where this build keeps the local
player's position has to be observed in the running game. The probe in
`americanm_client.dll` does the scanning; you provide the movement. It takes
about 10 minutes.

## Start

```powershell
cd D:\AmericanM
cargo build --release
# copy the DLL next to the launcher (cargo may put it under build\…\out\)
$dll = Get-ChildItem target\release -Recurse -Filter americanm_client.dll | Sort-Object LastWriteTime | Select-Object -Last 1
Copy-Item $dll.FullName target\release\

# Your existing shader cache, so nothing is compiled again:
$env:LARP_CACHE_DIR = "<your existing larp cache folder>"
.\target\release\americanm.exe config custom-larp D:\larp-amd-main\target\release\larp.exe
.\target\release\americanm.exe launch --probe
```

The session uses its own empty data folder, so the game starts as a new game
and your saves are not touched. Play until you control the character on foot.

## Keys (hold Ctrl+Shift in the game window)

1. Stand still. Press **F1**. A full scan takes a few seconds; listen for the beep.
2. Keep standing. Wait 2 seconds, then press **F2** (drops what moved: NPCs, traffic, clouds).
3. Walk 10–30 m in a straight line, stop, then press **F3** (keeps what moved with you).
4. Repeat F2 and F3 a few times, in different directions.
5. Turn only the camera, all the way round, without walking. Press **F2** (drops camera transforms).
6. Once `logs\probe.log` says 64 candidates or fewer, press **F4**. This writes
   `%LOCALAPPDATA%\AmericanM\probe-report.txt`.

A high beep means the step worked. A low beep means it found nothing; start again with F1.

## Check across a restart

Copy a few `title+…` lines from the report into
`%LOCALAPPDATA%\AmericanM\probe-watch.txt`, restart the game with `--probe`,
walk, and press **F5** now and then. Chains that keep showing your position
after a restart are the answer. Send `probe.log` and `probe-report.txt`; the
winning chain becomes this build's entry in the client's offset table, and
position sync is switched on.

## Result for build b99f876b (2026-12-08)

Found in a real session without the hotkeys. larp's own `LOCAL_PLAYER`
global (title + `0xab56e38`, from `larp-hle/src/mousehook.rs`) holds a
pointer to the local player's entity record, so no pointer-chain search
was needed. `cargo run --release -p am-memscan --example peek -- <pid>
<image base> ab56e38` lists the transforms inside that record.

| What | Where | How it was checked |
|---|---|---|
| Player record | `*(title + 0xab56e38)`; 0 before a player exists | entity type byte `+0x30` = 3 (ped), as larp reads it |
| World matrix | record `+0x40`: four rows of (x, y, z, w): right, forward, up, position | orthonormal rotation; follows the character in cutscenes and play |
| Position | row 4 x, y, z: **local to a 32 m cell** | |
| Cell | row 4 w lane as two i16: x (low half), y (high half) | 12 of 13 boundary crossings of NPC records in the same array (stride 0x100) give a continuous world position only for `world = cell * 32 + local`, e.g. x: cell -39 → -38, local -0.02 → -31.98 (both -1248.0) |

The w lanes hold other packed data, so a NaN there is normal; the
detector in `am-memscan` used to refuse such matrices and now checks only
the rotation and the position. Heading is taken from the forward row
(`atan2(-fx, fy)`, radians from +y).

This is in `apps/am-client-dll/src/player.rs` (`B99F876B`); the client
reads it 20 times a second in-process and sends it as state. Unverified so
far: whether z has its own cell (all samples were between -4 and 21 m),
and the heading convention against the game's own.
