# 2. Technical feasibility

Each statement is marked **Confirmed** (tested), **Built** (implemented and
tested in AmericanM), **Assumption**, or **Unknown**.

## 2.1 Running the game

- **Confirmed.** larp (both variants) runs the title on Windows. The user plays it
  today with a source build of larp-amd.
- **Built.** AmericanM detects the game, identifies the build by hash, checks the
  archives and expected files, probes the GPU through D3D12 (mesh shaders,
  raytracing, shader model), suggests a layer, installs and rolls back layers,
  and builds the exact larp command line. It has not yet started the game itself
  on this machine; that is the first manual test (see the README).

## 2.2 Getting AmericanM into the game process

- **Built and tested.** `americanm_client.dll` is loaded by larp's `mods\`
  folder loader. The integration test loads the real compiled DLL with
  `LoadLibrary`, as larp does. The DLL waits for `larp-image-<hash>.dll`
  (larp's mapped title), joins a server and downloads resources.
- **Confirmed.** Neither layer needs a patch for this: both have the same `mods\` contract.

## 2.3 Reading and changing the game: what has to be reverse-engineered

RTTI is stripped, so every engine structure must be found by hand in a disassembler
(Ghidra or IDA), per build, and recorded as RVA + expected bytes (larp's method).
In order of need:

| Need | What to find | Status |
|---|---|---|
| Local player position, heading, velocity | The player/ped object and its transform; a per-frame hook point (larp already hooks the camera selector, `larp-hle/src/firstperson.rs`, so camera code is reachable) | **Unknown.** Milestone M1 |
| Sandbox start (§2.5) | How scripts are loaded and started; the startup script; the story pack's scripts | **Unknown.** Milestone M2 |
| Showing remote players | Creating a ped with a model, moving it, animation state | **Unknown.** Milestone M3 |
| Native calls for scripts | The script VM's native registration table, if the RAGE design still holds (`ScriptStore` strings suggest so) | **Assumption.** Milestone M4 |
| Vehicles, objects | Entity creation and pools | **Unknown.** Milestone M6 |
| HUD, notifications | The game's UI, or an overlay of our own | **Unknown.** An overlay is possible with no game knowledge, but larp owns the swap chain |

Until a row is done, the matching script API is absent or marked experimental.
Nothing in AmericanM pretends to reach into the game.

## 2.4 Multiplayer

- **Built.** A server with clients, authentication, chat, events, commands,
  permissions, resource download, state relay with interest management, kick and ban.
  Tested end to end over loopback QUIC.
- **Possible, but it needs §2.3.** Synchronising what players see depends on reading
  the local player (M1) and creating remote peds (M3). The game's own network
  layer (GTA Online) is not used. Its protocol, encryption and back-end are
  Rockstar's, and bypassing them is out of scope.

## 2.5 Sandbox mode: map and players only

Requirement: sessions have no single-player saves, no story, no missions and
no single-player phone. Gameplay comes from server resources.

- **Built.** Saves are isolated. Every session runs with
  `LARP_DATA_DIR=<AmericanM>\layer-data\<layer>\sandbox`, which is set even when the
  user's environment names another folder. The game cannot load or overwrite the
  player's real saves (tested in `am-translation`).
- **Required: story, missions and the built-in phone off.** Game files are read-only, so this
  must happen at runtime: hook script start so that only an AmericanM bootstrap
  runs (as FiveM does with GTA V's single-player scripts), then put the player in
  the world. **Unknown until M2.** It may also be possible to hide the story
  packs (`pack\story000*`) through larp's virtual file system; whether the game
  boots without them is untested.
- Phones, jobs, HUD elements and so on are then **resources** written by server
  authors on the AmericanM API, which gains the needed functions as §2.3 progresses.

## 2.6 Dedicated server

- **Built.** A headless server: no game, no GPU. It holds player state reported by
  clients plus what scripts decide, and relays it. Idle cost measured at
  about 1 µs per tick at 20 Hz.
- **Limit.** The server cannot simulate physics or check game state it does not
  run. "Server-authoritative" therefore means: the server owns membership,
  permissions, resource state and script logic, and it validates client reports
  (finite values, world bounds, maximum speed, sequence order, rate limits).
  Impossible movement is counted and logged. Full authority over physics would need
  the game on the server, which is not planned.

## 2.7 Scripting

- **Built.** Lua 5.4 resources in a per-resource sandbox (no `io`, `os`, `package`,
  `debug`, `load`, `dofile`, `string.dump`), with a 64 MiB memory cap and a 250 ms
  instruction budget per call. Events, net events, commands, chat, players and
  drop are covered.
- **Planned.** JavaScript through QuickJS (`rquickjs`) behind the same Action/World
  interface, which is cheap. C# needs a decision: hosting CoreCLR (`hostfxr`) gives the
  full language but no sandbox (.NET Core has no code-access security), so it
  is safe only for server-side resources the operator trusts. For untrusted code
  (client side), compiling C# to WebAssembly and running it in `wasmtime` is the
  sandboxable path. See the roadmap.

## 2.8 What cannot be done (now)

- Anything that requires decrypting game packages, Xbox Live / Rockstar
  authentication, or connecting to Rockstar services.
- GTA V native databases, offsets or FiveM code do not apply to this game.
- Running more than one game build: hooks are per build. A game update needs new
  offset tables (as it does for larp).
