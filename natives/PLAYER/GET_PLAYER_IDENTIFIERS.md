---
ns: PLAYER
apiset: server
---

## GET_PLAYER_IDENTIFIERS

```lua
-- server
local list = GetPlayerIdentifiers(id)
```

All of a player's identifiers.

## Parameters

* **id**: The player.

## Return value

`{ "key:…" }`, or an empty list.
