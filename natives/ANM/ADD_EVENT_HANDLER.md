---
ns: ANM
apiset: shared
---

## ADD_EVENT_HANDLER

```lua
-- shared
AddEventHandler(name, fn)
```

Calls `fn` with the event's arguments whenever the event fires in this script's side. On the server, the global `source` holds the player who sent a network event during the call (nil for local events).

## Parameters

* **name**: The event name.
* **fn**: The handler.

## Examples

```lua
AddEventHandler("playerDropped", function(reason)
    print(GetPlayerName(source) .. " left: " .. reason)
end)
```
