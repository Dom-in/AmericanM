---
ns: PED
apiset: client
---

## IS_PED_DEAD_OR_DYING

```lua
-- client
local dead = IsPedDeadOrDying(ped, p1)
```

Whether this player's character is dead, as [IS_ENTITY_DEAD](IS_ENTITY_DEAD.md).
The game shows no separate "dying" state, so both answer the same.

## Parameters

* **ped**: `PlayerPedId()`.
* **p1**: Ignored.

## Return value

A boolean.
