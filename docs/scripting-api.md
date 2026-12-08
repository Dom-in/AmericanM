# Scripting API (Lua, API version 1)

Server-side Lua. Each resource runs in its own sandboxed Lua 5.4 state.
Available standard libraries: `string` (without `dump`), `table`, `math`, `utf8`, `coroutine`.

| Function | Side | Status | Notes |
|---|---|---|---|
| `print(...)` | server | stable | Goes to the server log, tagged with the resource name |
| `GetCurrentResourceName()` | server | stable | |
| `RegisterCommand(name, fn(source, args, raw), restricted?)` | server | stable | `source` 0 = console. Restricted commands need permission `command.<name>` |
| `AddEventHandler(name, fn(...))` | server | stable | `source` is the sending player, or nil |
| `RegisterNetEvent(name, fn?)` | server | stable | Lets clients trigger `name`; client events nobody registered are dropped |
| `TriggerEvent(name, ...)` | server | stable | To every resource, after the current call |
| `TriggerClientEvent(name, target, ...)` | server | stable | `target` is a player id, or -1 for all. Arguments are limited to 16 KiB |
| `SendChatMessage(target, text)` | server | stable | |
| `DropPlayer(id, reason)` | server | stable | |
| `GetPlayers()` | server | stable | Ids of connected players |
| `GetPlayerName(id)` | server | stable | |
| `GetPlayerIdentifier(id)` | server | stable | `key:<16 hex>`, the same across sessions |
| `GetPlayerPosition(id)` | server | **experimental** | Last position the player's client reported. The game client cannot read it yet (M1), so it returns nil for real players |

Built-in events: `playerJoining`, `playerDropped(reason)`,
`chatMessage(name, text)`, `onResourceStart(name)`, `onResourceStop(name)`.

Values that cross events: nil, booleans, integers, floats, strings, and tables
(lists or maps), nested at most 16 levels deep. Functions cannot be sent.

Not available yet: anything that acts on the game world (vehicles, peds, weather,
time, UI). These arrive as the matching game functions are found
(`02-feasibility.md` §2.3), and never as stubs.
