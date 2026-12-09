---
ns: PLAYER
apiset: server
---

## GET_PLAYERS

```lua
-- server
local ids = GetPlayers()
```

Every connected player.

## Return value

A list of player ids.

## Examples

```lua
for _, id in ipairs(GetPlayers()) do print(id, GetPlayerName(id)) end
```
