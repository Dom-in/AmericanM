---
ns: PLAYER
apiset: client
---

## GET_PLAYER_SERVER_ID

```lua
-- client
local id = GetPlayerServerId(player?)
```

A player's id on the server. Other players are numbered by their server ids, so it returns them unchanged.

## Parameters

* **player**: A player; this player when left out.

## Return value

The server id (0 before joining).
