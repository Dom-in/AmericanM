---
ns: PLAYER
apiset: client
---

## GET_ACTIVE_PLAYERS

```lua
-- client
local players = GetActivePlayers()
```

This player and the players in its scope: the same routing bucket, and near enough that the server sends their positions.

## Return value

A list of players.
