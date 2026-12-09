---
ns: ANM
apiset: server
---

## SET_GAME_TYPE

```lua
-- server
SetGameType(name)
```

Names the kind of game the server runs, for server lists: the in-game server browser shows it next to the server's description and as "Mode" when the server is picked. The example `freeroam` resource sets `"Freeroam"`.

The text is kept on one line (control characters become spaces), trimmed, and cut to 64 characters. An empty string clears it. The value lasts until a script sets another one; nothing resets it when the resource that set it stops, so a resource that sets it should clear it in its own `onResourceStop`.

## Parameters

* **name**: The game type, for example `"Freeroam"` or `"Racing"`.

## Return value

None.

## Examples

```lua
SetGameType("Freeroam")

AddEventHandler("onResourceStop", function(name)
    if name == GetCurrentResourceName() then
        SetGameType("")
    end
end)
```
