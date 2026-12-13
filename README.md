# AmericanM

A multiplayer and modding platform for the Xbox Series build of the game,
running on Windows through a translation layer: **VODKA**
([skuza-oss/vodka](https://github.com/skuza-oss/vodka)), a faster fork of larp,
on NVIDIA RTX cards, and LarpCity's **larp**
([larpcity/larp](https://github.com/larpcity/larp)) AMD build on Radeon cards
(its NVIDIA build is still offered). Written in Rust. GPL-3.0-or-later.

About VODKA:

- `americanm layer install --layer vodka` also fetches the D3D12 Agility
  runtime it needs, with VODKA's own `scripts\get-runtimes.ps1`.
- The first start builds the shader cache, which can take a long time. When
  Windows is short of commit memory (a small pagefile), VODKA slows its
  compiling right down ("low Windows memory headroom" in its log). Make the
  pagefile bigger, or start with `LARP_LAZY_PIPELINES=1`, which builds only
  the pipelines in use.

AmericanM contains no game files, code or assets and never decrypts or downloads
them. Sessions run the game as a **sandbox** (map and players); gameplay comes
from server resources.

## Status

| Works and is tested | Next |
|---|---|
| Game detection and build identification · GPU probe and layer suggestion · AMD/NVIDIA install, update channels, rollback · launch plans with isolated sandbox saves · QUIC server and client with pinning and signed identity · Lua resources with sandbox · events, commands, permissions, bans · resource download · interest-managed state relay · in-game client DLL joins from inside a host process | First real launch on this PC (M0.5) · reading the local player (M1) · sandbox start without story (M2) · remote players (M3) |

Details: [research](docs/01-research.md) · [feasibility](docs/02-feasibility.md) ·
[architecture](docs/03-architecture.md) · [roadmap and risks](docs/04-roadmap-and-risks.md) ·
[scripting API](docs/scripting-api.md) · [C# resources](docs/csharp.md) · [controls](docs/controls.md) · [remote console](docs/rcon.md) · [voice chat](docs/voice.md)

## Build and test

```powershell
cargo build --release
cargo test --workspace                       # 63 tests
cargo test -p am-updater -- --ignored        # also asks GitHub
```

Outputs in `target\release`: `americanm.exe` (launcher), `americanm-server.exe`,
and `americanm_client.dll`. Under some cargo versions the DLL is in
`target\release\build\am-client-dll\<hash>\out\`; copy it next to `americanm.exe`.

## Use

```powershell
americanm detect                                  # game, GPU, suggested layer
americanm config game-dir D:\Games\XboxGame
americanm config layer auto                       # VODKA on NVIDIA, larp on AMD; or amd / nvidia / vodka
americanm layer status                            # installed, newest, validated, upstream heads
americanm layer install --tag v1.3.0              # verified download; keeps the old version
americanm config custom-larp D:\larp\target\release\larp.exe   # or use your own build
americanm config name YourName
americanm launch --connect 127.0.0.1:30120 --dry-run   # what would run
americanm launch --connect 127.0.0.1:30120             # start (sandbox data folder)
americanm launch --language en                    # game language (saved; also `americanm config language en|system --clear`)
americanm update                                  # a newer signed release? `--install` installs it (docs/releases.md)

americanm-server --dir .\myserver --init          # example server.toml and `hello` resource
americanm-server --dir .\myserver                 # console: help, status, players, kick, ban, restart <res>, perf, quit
# [metrics] enabled = true in server.toml: dashboard at http://127.0.0.1:30122/, /metrics for Prometheus (docs/metrics.md)
$env:AMERICANM_RCON_PASSWORD = "..." ; americanm rcon 127.0.0.1 status   # remote console; set [rcon] password first
americanm servers add 127.0.0.1:30120 ; americanm servers list
americanm connect 127.0.0.1:30120                 # join without the game: chat, /hello
americanm bot 127.0.0.1:30120 --around -2755,-2916,12   # emulated 2nd player: walks round you, prints your position
americanm bot 127.0.0.1:30120 --around -2755,-2916,12 --car adder   # the same, driving a networked car at 8 m/s
americanm bot 127.0.0.1:30120 --around -2755,-2916,12 --jump-every 3   # walks and jumps every 3 s, sending jump and landing actions
americanm bot 127.0.0.1:30120 --around -2755,-2916,12 --delay 150 --jitter 50 --loss 5 --reorder 2 --seed 7   # the same over a bad network
americanm load 127.0.0.1:30120 --bots 64 --around 0,0,10 --metrics 127.0.0.1:30122   # load test on your own server (docs/benchmarks.md)
```

`americanm launch` without `--connect` opens the main menu first; the world
only starts loading once you connect, under the server's loading screen
(`AMERICANM_WORLD_AT_START=1` loads it behind the menu as before). The menu
and the built-in loading screen show a random picture from the `backgrounds`
folder in the AmericanM data folder (`.jpg`, `.png`, `.webp`; your own
screenshots — nothing ships there).

The game's text language is the game's own language setting, which by
default follows Windows' regional format (Region settings), not larp's
`LARP_LANGUAGE` (that one is larp's menu and overlay only). `--language`
sets the game's setting for AmericanM sessions; see
[docs/language-and-profile.md](docs/language-and-profile.md).

The pause map is fully open from the start: no fog over unexplored areas and
no story chapter border, no place categories or story tabs
(`AMERICANM_MAP_AS_GAME=1` keeps the game's own map).

The game's own pause menu (Esc or P) shows only the map and the settings; the
story entries (game, store, help, photo studio) are left out
(`AMERICANM_PAUSE_MENU_AS_GAME=1` keeps them). While it is open the mouse
pointer shows: point at an entry to select it, click to open it, right click
to go back. The keys work as before.

The game's story popups (phone messages, "map updated", hints) are off
(`AMERICANM_GAME_POPUPS=1` keeps them).

The minimap is always on: the game's own setting for it starts at dynamic, which
hides it most of the time, so AmericanM sets it to on. Turned off in the game's
settings it stays off (`AMERICANM_MINIMAP_AS_GAME=1` leaves the setting alone).

The health and stamina bars stay on screen; the game would fade them after
about 10 seconds (`AMERICANM_HUD_KEEP=none` lets it). They go while the
map or a menu is open. Resources can turn the HUD and the minimap off with
`DisplayHud` and `DisplayRadar`.
