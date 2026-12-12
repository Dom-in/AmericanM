# 4. Roadmap and risks

## 4.1 Milestones

| | Goal | Done when | State |
|---|---|---|---|
| **M0** | Foundation | Detection, layers, updater, protocol, server, Lua, launcher CLI, client DLL; 54 tests | **Done** |
| **M0.5** | First real launch | `americanm launch` starts the game through a managed larp-amd install and through the user's own build; `client.log` shows the title mapped; the shader cache is shared across updates | **Done** (2026-12-08): the game starts through larp with one shared shader cache, the client loads in it, and sessions run daily |
| **M1** | Read the local player | Per-build pointer chain to the player transform, found with the probe (`docs/m1-probe.md`); the client sends real position, heading and velocity; two PCs see each other's coordinates in the server's `players` | **Done for one client** (2026-12-08): position read in-process from larp's `LOCAL_PLAYER` + matrix at +0x40 with 32 m cells, sent at 20 Hz, seen in the server's `players` during real play; game client and an emulated second player (`americanm bot`) see each other's positions through the server; showing them in-game is M3 |
| **M2** | Sandbox start | Story and mission scripts blocked; an AmericanM bootstrap spawns the player at a server-chosen point with no single-player phone or HUD missions; saves already isolated | **Mostly done** (2026-12-09): no story saves in sessions, spawn point from the server's `spawn` resource, game phone off, whole map revealed; open: first-run screens and language of a fresh profile (#8), hint popups (#55), pause menu entries (#18) |
| **M3** | See other players | Remote players appear as peds, interpolated about 100 ms behind, with basic animation state | **Done** for walking and running (2026-12-09): other players are drawn in both games, interpolated, dressed, with walk animation; open: jumps, climbs and poses (#16) |
| **M4** | Client scripting | Lua in the client DLL with the same sandbox; native bridge for found functions; notifications and text; the first community-style resources (chat UI, spawn manager, phone as a resource) | **Done** (2026-12-09): Lua in the game with threads, events, exports, NUI pages and focus, controls and key mappings, voice; resources for chat, spawn, scoreboard, freeroam and more in `examples/resources` |
| **M5** | Server list | The in-game menu lists favourites, recent, LAN and public servers; a master list service with heartbeats. `americanm.exe` and the in-game menu are the only launcher: no separate window | **Done** (2026-12-09): menu in the game, `americanm servers` on the command line, master list (`americanm-master`, `docs/master-list.md`) with heartbeats and server checks; the menu's Internet tab is not tested in game yet |
| **M6** | Vehicles and entities | Ownership migration (OneSync-like), entity state, state bags, routing buckets | **Mostly done** (2026-12-10): server entity registry with owners, scope, routing buckets and state bags; players' cars as networked entities, shown with their drivers seated; `CreateVehicle` cars appear in the game and can be entered and driven (#107, #109); `CreatePed` peds are shown standing (#106); open: objects (#93), a live physics body for other players' cars (#17) |
| **M7** | JavaScript and C# | QuickJS (`rquickjs`) runtime; C#: trusted server-side through `hostfxr`, untrusted through WebAssembly (`wasmtime`) | **Started** (2026-12-09): JavaScript on both sides in QuickJS over the Lua API (FiveM names: `on`, `onNet`, `emitNet`, timers, `exports`; `docs/scripting-api.md`); C# trusted server-side resources through `hostfxr` (`docs/csharp.md`); untrusted C# through WebAssembly not started |
| **M8** | Product polish | AmericanM self-update (signed manifest), crash reports, benchmarks (criterion), CPU/RAM/network dashboards, SDK templates | **Started** (2026-12-09): resource templates (`americanm-server --new-resource`, Lua, JavaScript or C#, with a page); server console `perf` (tick time, events, network in and out, script memory, slowest time of each tick phase; slow ticks logged with their phases at most every 10 s); movement checks (`[movement]`: off, log, event or kick; `docs/movement-checks.md`) and `resmon` (script time and memory per resource); criterion benchmarks for the message codec and the interest grid (`docs/benchmarks.md`); local crash reports (`logs/crash-<time>.txt`: Rust panics in client and server, fatal exceptions in the game process as module+offset with the code addresses on the stack; the launcher names new ones after the game exits; nothing is uploaded); self-update (2026-12-12): `americanm update [--install]` from releases with an Ed25519-signed manifest, a `v*` tag release workflow, all-or-nothing swap of the files (`docs/releases.md`); metrics (2026-12-12): `[metrics]` serves a built-in dashboard, Prometheus `/metrics` and `/metrics.json` (tick time, CPU, memory, network, per-resource script time and memory; `docs/metrics.md`) |

## 4.2 Validating a layer release

Before a tag goes into `am_translation::VALIDATED`:
1. `americanm layer install --tag <tag>` (verifies SHA-256), on an AMD card for
   larp-amd and an NVIDIA card for larp.
2. First start: the shader compile finishes; the world loads; a 15-minute session with
   no crash; `client.log` shows the title mapped and, from M1 on, every hook's
   expected bytes matched.
3. Join a test server; resources download; chat and events work.
4. Record `(layer, tag, sha256)` and ship it in an AmericanM update. Users on the
   validated channel then get it; everyone else can roll back.

## 4.3 Biggest challenges and risks

| Risk | Why it matters | Mitigation |
|---|---|---|
| **Legal.** Rockstar / Take-Two | The game is console-only, and the files come from a decrypted console package. Take-Two enforces actively, and owns Cfx.re (FiveM) | Ship no game content, keys or decryption; never touch Rockstar or Xbox services; keep the repository private until legal advice; GPL compliance |
| **Reverse engineering effort** | RTTI is stripped, the RPF9 format is unknown, and every feature past M0 needs found functions | Start with M1 (smallest); reuse larp's per-build, signature-checked method; document every offset with its reasoning |
| **Game and layer churn** | A game update invalidates every offset; both layers change several times a day | Per-build tables keyed by BLAKE3 (hooks turn off on unknown builds); validated channel; rollback |
| **Sandbox start (M2)** | It may need deep changes to script startup | Investigate the story-pack separation first; fall back to blocking script threads by name or hash |
| **Cheating** | No game on the server means client reports can't be fully verified | Validation, rate limits and logging now; server-side scripts as the authority over gameplay rules; later, cross-checks between nearby clients |
| **C# sandboxing** | .NET has no in-process sandbox | Trusted server-side only, or WebAssembly |
| **Performance inside the game** | The client shares the process with a demanding renderer | A single-threaded tokio runtime in the client; no per-frame allocation in hooks; measure with larp's Tracy build |
