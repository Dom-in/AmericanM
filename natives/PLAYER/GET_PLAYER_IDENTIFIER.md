---
ns: PLAYER
apiset: server
---

## GET_PLAYER_IDENTIFIER

```lua
-- server
local key = GetPlayerIdentifier(id, i?)
```

The player's identifier, `key:` and 16 hex digits, the same across sessions. A player has one identifier.

## Parameters

* **id**: The player.
* **i**: From 0; above 0 gives nil.

## Return value

The identifier, or nil.
