---
ns: ENTITY
apiset: server
---

## GET_ENTITY_VELOCITY

```lua
-- server
local v = GetEntityVelocity(GetPlayerPed(source))
```

How fast an entity moves, in metres per second along each axis. For now
it answers for players' peds from
[GET_PLAYER_PED](../PLAYER/GET_PLAYER_PED.md), from the state each player
last sent.

## Parameters

* **id**: A player's ped.

## Return value

A `vector3`; (0, 0, 0) for anything else.
