---
ns: PED
apiset: client
---

## IS_ENTITY_DEAD

```lua
-- client
local dead = IsEntityDead(ped)
```

Whether this player's character is dead: true from a second after it dies (a
lethal fall, for example) until the game brings it back, about ten seconds
later. Other entities always answer false.

## Parameters

* **ped**: `PlayerPedId()`.

## Return value

A boolean.
