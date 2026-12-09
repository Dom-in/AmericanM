---
ns: ANM
apiset: server
---

## GET_GAME_NAME

```lua
-- server
local game = GetGameName()
```

The game the server runs. AmericanM runs one game, so this is always `"gta6"`; scripts written for several games can branch on it.

## Return value

`"gta6"`.
