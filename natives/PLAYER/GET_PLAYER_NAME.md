---
ns: PLAYER
apiset: shared
---

## GET_PLAYER_NAME

```lua
-- shared
local name = GetPlayerName(player)
```

A player's name. On a client only players in `GetActivePlayers()` have one; others give `"**Invalid**"`.

## Parameters

* **player**: Server: a player id. Client: a player from `GetActivePlayers()`.

## Return value

The name.
