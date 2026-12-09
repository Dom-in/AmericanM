# 4. Roadmap and risks

## 4.1 Milestones

| | Goal | Done when | State |
|---|---|---|---|
| **M0** | Foundation | Detection, layers, updater, protocol, server, Lua, launcher CLI, client DLL; 54 tests | **Done** |
| **M0.5** | First real launch | `americanm launch` starts the game through a managed larp-amd install and through the user's own build; `client.log` shows the title mapped; the shader cache is shared across updates | Next: a manual test on this PC |
| **M1** | Read the local player | Per-build pointer chain to the player transform, found with the probe (`docs/m1-probe.md`); the client sends real position, heading and velocity; two PCs see each other's coordinates in the server's `players` | **Done for one client** (2026-12-08): position read in-process from larp's `LOCAL_PLAYER` + matrix at +0x40 with 32 m cells, sent at 20 Hz, seen in the server's `players` during real play; game client and an emulated second player (`americanm bot`) see each other's positions through the server; showing them in-game is M3 |
| **M2** | Sandbox start | Story and mission scripts blocked; an AmericanM bootstrap spawns the player at a server-chosen point with no single-player phone or HUD missions; saves already isolated | **Started** (2026-12-08): hiding the story script archive crashes the game, so it must be done in the script system at runtime (`docs/m2-sandbox-start.md`) |
| **M3** | See other players | Remote players appear as peds, interpolated about 100 ms behind, with basic animation state | Reverse engineering |
| **M4** | Client scripting | Lua in the client DLL with the same sandbox; native bridge for found functions; notifications and text; the first community-style resources (chat UI, spawn manager, phone as a resource) | |
| **M5** | Graphical launcher and server list | Native GUI (egui/eframe, or Slint after a size and idle-CPU measurement); a master list service with heartbeats; favourites and recent servers (CLI done) | **Started** (2026-12-09): master list (`americanm-master`, `docs/master-list.md`) with heartbeats, server checks and the menu's Internet tab; in-game menu (NUI) for favourites, recent and LAN servers; native GUI launcher not started |
| **M6** | Vehicles and entities | Ownership migration (OneSync-like), entity state, state bags, routing buckets | |
| **M7** | JavaScript and C# | QuickJS (`rquickjs`) runtime; C#: trusted server-side through `hostfxr`, untrusted through WebAssembly (`wasmtime`) | **Started** (2026-12-09): server-side JavaScript in QuickJS over the Lua API (FiveM names: `on`, `onNet`, `emitNet`, timers, `exports`; `docs/scripting-api.md`); client JavaScript and C# not started |
| **M8** | Product polish | AmericanM self-update (signed manifest), crash reports, benchmarks (criterion), CPU/RAM/network dashboards, SDK templates | **Started** (2026-12-09): local crash reports (`logs/crash-<time>.txt`: Rust panics in client and server, fatal exceptions in the game process as module+offset with the code addresses on the stack; the launcher names new ones after the game exits; nothing is uploaded) |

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
