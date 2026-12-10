# 1. Research: the game, the translation layers, FiveM

Investigated 2026-12-08. **Confirmed** means checked on this machine or in the
upstream repository. **Assumption** means inferred and not yet verified.

## 1.1 The game directory (`D:\Games\XboxGame`)

| Item | Finding | Status |
|---|---|---|
| Title | Grand Theft Auto VI, TitleId `7952987A`, package version `1.0.2.1`, Xbox Series ("Scarlett") build | Confirmed (`MicrosoftGame.Config`, `appxmanifest.xml`) |
| Executable | `game_scarlett_master.exe`, 120 MB, plain PE (`MZ`), x64. Executable Id in the config is `GTAO` | Confirmed |
| Build identity | BLAKE3 `b99f876b…39e93`: the one build larp knows (`larp_game::KNOWN_BUILDS`, label "Xbox Series master") | Confirmed (`americanm detect`) |
| RTTI | Stripped. The only class names left are `std::` and Xbox Live services (`xbox::services::*`) | Confirmed |
| Engine strings | `ScriptStore`, `ScriptSaveBlock`, `ScriptTimeoutError`, `NetworkDefStore`, `NET_STATUS`, `NetStatusEvent` | Confirmed present. Meaning is an assumption: a RAGE-style script store and network layer |
| Archives | 15 top-level `.rpf` files (about 137 GB) with magic `RPF9`, a format newer than GTA V's RPF7 and undocumented | Confirmed magic; contents not read |
| Scripts | `script.rpf` (4.3 MB) at the top level, and the story's scripts in a separate pack (`pack\story000\story000_script.rpf`) | Confirmed files. That story scripts are separable is an assumption, and it is the key to sandbox mode (§2.5) |
| Texture database | `data\ttdb\**\*.ttpf` (about 75 GB), which larp streams | Confirmed |
| Other DLLs | Bink2, XCurl, `libHttpClient.GDK`, AMD FidelityFX (Xbox), `XboxBvhBuilder`, MSVC runtime | Confirmed |
| `gameos.xvd` | Console OS image shipped alongside. Not used by AmericanM | Confirmed present |

The executable is the online-capable title. Its online services (Xbox Live, Rockstar
back-ends) are not reachable from a PC and AmericanM never attempts to reach
or impersonate them. AmericanM servers are an independent network.

**Provenance.** An unpacked, decrypted Xbox Series title only exists on a PC if
its console package encryption was removed. AmericanM does not decrypt,
download or ship game content and assumes the user supplies their own copy.
See the legal risk in `04-roadmap-and-risks.md`.

## 1.2 The local AMD translation layer (`D:\larp-amd-main`)

- A Rust workspace (edition 2024, about 223k lines, GPL-3.0-or-later) with these crates:
  `larp-pe` (PE parsing), `larp-loader` (prepares and maps the title), `larp-hle`
  (high-level emulation of the console OS modules), `larp-gpu` and `larp-shader`
  (console GPU work and shaders to D3D12/DXIL), `larp-formats` (BCPack, XMA),
  `larp-pipeline` (pipeline cache), `larp-game` (per-build hooks), `larp-core`, `larp-tracy`.
  The app is `apps/larp`.
- **How the title runs.** `larp_loader::prepare` copies the executable, marks it as a
  DLL, clears its entry point and imports, and `LoadLibraryExW` maps it as
  `cache\images\larp-image-<first 16 hex of BLAKE3>.dll`. The HLE layer supplies the console OS.
  This gives AmericanM a stable way to find the title in memory (§3).
- **How larp hooks the game.** `larp-game/src/hooks.rs` keeps per-build tables of
  function RVAs together with the expected first bytes. A detour is written only if
  the bytes match. AmericanM follows the same rule.
- **Extension point.** `apps/larp/src/mods.rs` loads every `.dll`/`.asi` in
  `<root>\mods`, `<exe dir>\mods` and `%LOCALAPPDATA%\larp\mods`, before the title is
  mapped. Turn it off with `LARP_NO_MODS=1`.
- **Launch contract.** `larp.exe run --execute --console series-x|series-s <exe>`, with
  `LARP_GAME_DIR`, `LARP_DATA_DIR` (saves, settings) and `LARP_CACHE_DIR` (shader
  and pipeline caches). Confirmed in `larp-core/src/config.rs` and in the user's
  run script (`play.ps1`).
- **Git state.** Branch `master`, origin `Dom-in/larp-amd-dom` (a fork of
  `iceboerg00/larp-amd`). Compared with upstream `main` it is **48 commits behind
  and 3 commits ahead** (`94f163b`, `975b578`, `70fa73e`: AMD compiler fixes,
  upscaler mode names, direct mouse camera). The README is the
  `gamingwithhomie/larp` fork's README, so the docs come from another lineage.
  **Recommendation:** rebase the three local commits onto upstream `main`, and
  offer them upstream as pull requests. AmericanM did not touch this repository.

## 1.3 AMD: `iceboerg00/larp-amd`

- Forked from `larpcity/larp`, GPL-3.0, very active (several releases a day around
  2026-12-06/07). The latest release when checked was `amd-4.6`.
- Ships one zip, `larp-amd-<ver>.zip` (127 MB, SHA-256 published by GitHub). Its
  root contains `bin\larp.exe`, `launcher.cmd/ps1`, `series-x.cmd`,
  `series-s.cmd`, `options.ini` and `bindings.ini`; `bin\` holds `dlss\`, `fsr\`,
  `shader-replace\`, `D3D12\` (Agility SDK) and `SDL3.dll`. Confirmed by
  AmericanM's installer.
- Targets RX 6000/7000/9000 and works on NVIDIA and Intel. It needs mesh shaders. AMD
  work includes `LARP_NO_LIVE_QUADS` (device-removed fixes), `LARP_AMD_LEAVE_OUT`
  (skips one mesh program on RX 9000, PCI id `0x75xx`), compiler crash journals,
  XeSS/FSR frame generation and Anti-Lag 2.

## 1.4 NVIDIA: `larpcity/larp`

- The parent of larp-amd (description: "commit 1c2a608", GPL-3.0). Most active on
  `main`; most releases are pre-releases (`v1.2.6-rc.1` was the newest; `v1.2.4`
  the newest non-pre-release).
- Ships `larp-vX-windows-FULL.zip` (134 MB), `-UPDATE.zip` and `sha256.txt`.
  AmericanM installs the FULL package.
- NVIDIA work: `nv-profile` (driver shader heap), DLSS / multi-frame generation
  with a built-in unlocker, and Streamline. Its `apps/larp/src` adds `host_name.rs` and
  `hud_virtual.rs`. It has **the same `mods.rs` contract** (same three folders,
  `LARP_NO_MODS`).

## 1.5 Comparison of the two layers

| | larp-amd | larp (larpcity) |
|---|---|---|
| Lineage | fork of larpcity/larp | VIctory → larp `1c2a608` |
| Language / licence | Rust / GPL-3.0 | Rust / GPL-3.0 |
| Package | one zip | FULL + UPDATE zips, `sha256.txt` |
| Release style | stable releases | mostly pre-releases |
| GPU focus | RDNA 2–4 workarounds, FSR / XeSS | NVIDIA heap profile, DLSS / MFG |
| Hardware floor | mesh shaders: RX 6000 / RTX 2000 or newer | same |
| CLI, env vars, mods folder | shared contract | shared contract |

The two are independent codebases that diverge quickly, so AmericanM keeps them
apart and relies only on the contract they share (`am-translation`).

## 1.6 FiveM / CitizenFX (`citizenfx/fivem`)

What FiveM does, and what carries over to AmericanM:

| FiveM | How it works | For AmericanM |
|---|---|---|
| Game integration | Hooks the GTA V PC executable through pattern scans; scripts call game "natives" by hash through the game's own native registration table | **Idea carries over, code does not.** GTA VI's native table, hashes and functions must be found by hand. GTA V native databases do not apply |
| Script runtimes | Lua 5.4 (CfxLua), V8 (client JS), Node (server JS), Mono (C#), behind a common "ScRT" interface | Done for Lua (`am-script-lua`). JavaScript and C# are planned behind the same Action/World interface |
| Resources | `fxmanifest.lua` (an executable manifest) with client, server and shared scripts, files and dependencies; `ensure` in `server.cfg` | Same model, with a **data-only** `resource.toml`. `ensure`, start, stop, restart, categories (`[folder]`) and dependency order are done |
| Events | `TriggerEvent`, `TriggerServerEvent`, `TriggerClientEvent`, msgpack arguments, `source`; network events must be registered (`RegisterNetEvent`) | Same names and the same `RegisterNetEvent` rule (done); own bounded value codec |
| Networking | UDP (ENet). OneSync: server-side entity state parsed from the game's clone-sync trees, distance culling, routing buckets, state bags | QUIC (quinn). Server-side state and grid culling are done. Parsing the game's sync trees is not possible until GTA VI's network objects are understood |
| Permissions | ACE: principals, groups, `add_ace`, `IsPlayerAceAllowed` | Same idea (`am-server/src/perms.rs`) |
| Identity | Cfx.re and Rockstar tickets, identifiers (license, steam, discord) | Ed25519 key per player; challenge-response; no central service |
| Server list | Master list with heartbeats, join codes | Direct query done; a master list is milestone M5 |
| Tools | txAdmin, resmon, profiler | Server console `perf` (tick time, events, network, script memory) and `resmon` (time and memory per resource) done; more planned |
| Licence and ownership | Custom licence (GitHub reports "Other"); Cfx.re has been part of Rockstar Games since 2023 | **No FiveM code is used**, only architectural ideas |

## The game's own online code (checked 2026-12-08, build b99f876b)

Question: does the exe carry multiplayer code AmericanM could reuse, the way
FiveM reuses GTA V's network object sync and replaces only its transport
and sessions?

| Evidence | Finding |
|---|---|
| Readable type names (168 RTTI entries) | All from Microsoft's Xbox services library (`xbox::services`: `MultiplayerManager`, `MultiplayerService`, `MatchmakingService`, `MultiplayerActivityService`) and the C++ standard library. The game's own classes have none. These talk to Xbox Live session and matchmaking services, which are unreachable offline under larp and which AmericanM must not impersonate or bypass. |
| Platform strings | `AllowMultiplayer`, `PlayMultiplayer`, etc. are Xbox privilege names. `NET_STATUS` is UI text, `NetworkDefStore` an animation asset store. |
| Imports | `WS2_32.dll` (25, by ordinal: socket, bind, listen, accept, connect, send/recv, **sendto/recvfrom**, select, socket options, getaddrinfo), `WINHTTP.dll` (15), `libHttpClient.GDK.dll` (38). |
| Call sites (`am-memscan` example `calls`) | One ~100 KB region, RVA `0x41d3000`–`0x41e8100`, makes most socket calls including UDP `sendto`/`recvfrom`: an engine-level transport. Smaller users: a second UDP user at `0x2158800`, a TCP listener at `0x28c6400` (likely a development service), a TCP client at `0x58aaf00`. |
| Runtime | During boot and the story prologue the title opened no sockets at all (only AmericanM's own client socket was open). Packs on disk: `core_*`, `story000*`, `shared_minigame000`; no online content pack. The build calls itself `930.048.020-vb_sub_story`. |

Assessment: an engine network transport is present but dormant, and
whether the higher layers (network object manager, sync trees for peds
and vehicles) are present is **unknown**: their names are obfuscated and
RTTI is gone. Reusing them would be the FiveM route for M3 (other players
as real, game-synced entities) but needs disassembly of the transport
region upward to find its users. Until then, AmericanM keeps its own sync
(working since M1) and M3 spawns remote players as plain local peds.
