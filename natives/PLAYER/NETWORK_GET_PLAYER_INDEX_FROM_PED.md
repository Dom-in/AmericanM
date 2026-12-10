---
ns: PLAYER
apiset: client
---

## NETWORK_GET_PLAYER_INDEX_FROM_PED

```lua
-- client
local player = NetworkGetPlayerIndexFromPed(ped)
```

The player whose character a ped handle is: `PlayerId()` for
`PlayerPedId()`, another player's index for their character
([GET_PLAYER_PED](GET_PLAYER_PED.md)).

## Parameters

* **ped**: A ped handle.

## Return value

A player index, or -1 when the ped is not a player in scope.
