---
ns: PLAYER
apiset: client
---

## GET_PLAYER_FROM_SERVER_ID

```lua
-- client
local player = GetPlayerFromServerId(id)
```

The player for a server id.

## Parameters

* **id**: A server id.

## Return value

0 for this player, the id for a player in scope, -1 otherwise.
