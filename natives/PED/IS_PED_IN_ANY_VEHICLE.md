---
ns: PED
apiset: client
---

## IS_PED_IN_ANY_VEHICLE

```lua
-- client
local inside = IsPedInAnyVehicle(ped, atGetIn)
```

Whether this player's character is in a vehicle. For another player's
character only one case is known: the player who killed this one
([GET_PED_SOURCE_OF_DEATH](GET_PED_SOURCE_OF_DEATH.md)) gives whether
their car hit; others give false.

## Parameters

* **ped**: `PlayerPedId()`, or the killer's character.
* **atGetIn**: Ignored.

## Return value

A boolean.
