---
ns: PLAYER
apiset: client
---

## IS_PLAYER_DEAD

```lua
-- client
local dead = IsPlayerDead(PlayerId())
```

Whether this player is dead: true from a second after their character dies until
the game brings it back. Only this player is known; any other player answers
false.

## Parameters

* **player**: `PlayerId()` (or nothing, or -1).

## Return value

A boolean.
