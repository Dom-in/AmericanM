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
$env:LARP_CACHE_DIR = "D:\larp-run\cache"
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
