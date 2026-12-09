---
ns: PLAYER
apiset: server
---

## GET_PLAYER_IDENTIFIER_BY_TYPE

```lua
-- server
local key = GetPlayerIdentifierByType(id, kind)
```

The identifier starting `kind:`. Only `"key"` exists; FiveM's `"license"` or `"steam"` give nil.

## Parameters

* **id**: The player.
* **kind**: The identifier type.

## Return value

The identifier, or nil.
