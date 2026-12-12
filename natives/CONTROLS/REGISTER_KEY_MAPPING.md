---
ns: CONTROLS
apiset: client
---

## REGISTER_KEY_MAPPING

```lua
-- client
RegisterKeyMapping(command, description, mapper, key)
```

Binds a key to a console command while the game has the keyboard. For a `+name` command, `-name` runs when the key comes up. The keys go when the resource stops.

## Parameters

* **command**: The command, e.g. `+scoreboard`.
* **description**: Shown to players.
* **mapper**: `"keyboard"`; other mappers are ignored.
* **key**: A `keybinds.txt` key name: `T`, `F5`, `Num4`, `Enter`, `Home`, `PageUp`, …

## Examples

```lua
RegisterCommand("+scoreboard", function() SendNUIMessage({ show = true }) end)
RegisterCommand("-scoreboard", function() SendNUIMessage({ show = false }) end)
RegisterKeyMapping("+scoreboard", "Show the scoreboard", "keyboard", "Home")
```
