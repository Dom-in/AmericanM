# 3. Architecture

## 3.1 Processes

```
americanm.exe (launcher)                     americanm-server.exe (headless)
  detect, layers, updates, browser            tokio: QUIC endpoint, per-connection tasks
  └─ starts larp.exe run --execute …          sim thread: players, resources, Lua
       └─ larp process                                 ▲
            ├─ title (larp-image-<hash>.dll)           │ QUIC (TLS 1.3)
            └─ mods\americanm_client.dll ──────────────┘
```

While the game runs, the launcher only waits on the child process (no polling).
The game process holds only the client DLL, which is inert without `AMERICANM_SESSION=1`.

## 3.2 Workspace

| Crate | Responsibility | Tests |
|---|---|---|
| `am-shared` | Paths under `%LOCALAPPDATA%\AmericanM`, `americanm.toml`, atomic writes | config round trip, recent servers, unknown keys |
| `am-game` | Read-only game detection, build hash (cached by size and mtime), RPF9 and file checks | fake installs, hash cache |
| `am-gpu` | DXGI enumeration in high-performance order, D3D12 caps probe, recommendation | rules plus a probe of this machine |
| `am-translation` | `LayerId`/`LayerSpec` for each layer, selection, update status, install, rollback, compatibility notes, `LaunchPlan` (single player or sandbox session) | channels, assets, sandbox data dir |
| `am-updater` | GitHub releases and head commits, verified downloads (size + SHA-256), zip-slip-safe staged installs, versions, rollback, prune | tampering, zip-slip, failed install, live upstream (ignored test) |
| `am-protocol` | Messages, framing, limits, validation, bounded value codec | round trips, garbage, depth bomb, lying lengths |
| `am-net` | QUIC endpoints, certificate pinning (TOFU), frames, datagrams, Ed25519 identity, known servers | pinned session, wrong pin refused quickly |
| `am-resources` | `resource.toml`, validation, categories, dependency order, client file hashes | escaping paths, cycles, missing dependencies |
| `am-script-lua` | Sandboxed Lua runtime, API, Lua↔Value conversion | sandbox escapes, runaway CPU and memory, isolation |
| `am-client-core` | Client session: query, join, resource sync with a content-addressed cache | through the server's end-to-end tests |
| `apps/am-server` | Dedicated server (lib + `americanm-server`) | 2 end-to-end tests over loopback |
| `apps/americanm` | Launcher CLI | smoke-tested by hand (see the README) |
| `apps/am-client-dll` | In-game client (`americanm_client.dll`) | the real DLL loaded through `LoadLibrary` joins a server |

## 3.3 Translation-layer abstraction

`am-translation` does not wrap the layers' code. It drives what they share: the
CLI, the `LARP_*` folders and the `mods\` folder. Each layer is a `LayerSpec`
(repository, asset pattern) plus compatibility notes. Installs are versioned and
immutable (`layers\<id>\<tag>\`). Saves and the shader cache live outside them
(`layer-data\<id>\{data,cache,sandbox}`), so an update never rebuilds the
10–30 minute shader cache and never touches saves.

Update channels: **validated** (default) installs only releases listed in
`am_translation::VALIDATED` (tag + archive SHA-256); **latest** follows upstream
with the user's consent. Either way the previous version stays for
`layer rollback`. A user's own build (`config custom-larp`) is supported, as the
user works today.

## 3.4 Networking

- QUIC through quinn on one UDP port (default 30120). A reliable control stream carries
  postcard frames; unreliable datagrams carry state; one stream is used per file
  download.
- A walking player's state is 26 bytes on the wire (at most 39; 46 before
  protocol 16): positions in whole centimetres and velocity in cm/s as varints,
  the heading in 2 bytes (1/65536 of a turn), and the action's age instead of its
  time. The server relays up to 26 players' states in one datagram.
- Servers use a stable self-signed certificate. Clients pin its BLAKE3 fingerprint on
  first contact and refuse a change.
- Join: `Hello` (version, name, password, public key) → `Challenge(nonce)` →
  `Auth(signature)` → `Welcome` (player id, info, players, resources).
- Limits: frames ≤1 MiB; event arguments ≤16 KiB with nesting ≤16; 20 control
  messages per second (burst 60), after which the client is disconnected; 120 state
  datagrams per second, after which extras are dropped; a slow client's outbound
  queue (512) overflowing disconnects it.
- Interest: a uniform grid. Each tick a player receives the states of others within
  `stream_radius` (default 400 m), nearest first, at most 128, packed 22 per datagram.
  Player states go every tick, also when the player stands still. Entity states
  (cars, peds, objects) go every tick while they move or change owner, 3 more
  ticks after they stop, then once a second.
- Interpolation and prediction are client-side and come with M3, once remote
  peds exist to move.

## 3.5 Server internals

One simulation thread owns all mutable state and blocks on its inbound channel
until the next tick, so an idle server uses no CPU. Network tasks never touch
state; scripts never call the server directly. They queue `Action`s and read an
immutable `World` snapshot. This removes re-entrancy and lock contention by
construction. `TriggerEvent` chains are cut at 256 deep.

## 3.6 Resources and scripting

```
resources/
  [gamemodes]/            category folder, searched too
    race/
      resource.toml       version, api, dependencies, [server] [client] [shared]
      server.lua
      client.lua          downloaded by clients (content hash verified)
```

- The manifest is data, so reading it runs no code. Paths must stay inside the
  resource. The language comes from the file extension (`.lua` now; `.js` and `.cs` are recognised but
  refused with a clear message until their runtimes exist).
- One Lua state per resource gives isolation. Stopping a resource drops its state.
  `restart` re-reads from disk and restarts dependants.
- Client events reach only handlers registered with `RegisterNetEvent`.
- A language-neutral `Value` (nil, bool, int, float, string, bytes, list, map) is
  what crosses resource, language and network boundaries, so Lua, JavaScript and C#
  will all speak the same events.

API reference: `docs/scripting-api.md`.

## 3.7 Security summary

TLS 1.3 everywhere; pinned server identity; signed player identity; input limits
on every message; sandboxed scripts; resource files verified by hash on
download and again on serve; zip-slip-safe extraction; SHA-256 verification of
layer downloads (unhashed assets refused); validated-only updates by default; the game
directory is only read; secrets are never logged (`GITHUB_TOKEN` is optional and only
sent to the GitHub API, not to download CDNs).

## 3.8 Licence

larp is GPL-3.0-or-later, and AmericanM's client runs inside larp's process.
AmericanM is therefore GPL-3.0-or-later too. Its dependencies are MIT, Apache-2.0 or
BSD, which is compatible.
