---
ns: PLAYER
apiset: server
---

## GET_PLAYER_PING

```lua
-- server
local ms = GetPlayerPing(id)
```

Round-trip time to the player, updated every second.

## Parameters

* **id**: The player.

## Return value

Milliseconds, or 0 for no such player.
