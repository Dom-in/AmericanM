---
ns: PED
apiset: client
---

## IS_PED_A_PLAYER

```lua
-- client
local isPlayer = IsPedAPlayer(ped)
```

Whether a ped handle is a player's character: this player's
(`PlayerPedId()`) or another player's in scope
([GET_PLAYER_PED](../PLAYER/GET_PLAYER_PED.md)).

## Parameters

* **ped**: A ped handle.

## Return value

A boolean.
