---
ns: PED
apiset: client
---

## GET_PED_CAUSE_OF_DEATH

```lua
-- client
local weapon = GetPedCauseOfDeath(ped)
```

What killed this player's character, while it is dead: the hash the game
keeps with what last hurt it (see
[GET_PED_SOURCE_OF_DEATH](GET_PED_SOURCE_OF_DEATH.md)). `baseevents` passes it
on as `weaponhash`.

The game keeps the hash of the weapon's spec (its variant), not of the
weapon's name, so `GetHashKey("weapon_fall")` does not match. The hashes are
signed, as `GetHashKey` gives them. Known causes from the game's weapon data
(only the fall checked in a game so far):

| Cause | Hash | As scripts see it |
|---|---|---:|
| `weapon_fall` | `0x4c9ef866` | 1285486694 |
| `weapon_drowning` | `0xa4360175` | -1539964555 |
| `weapon_drowning_in_vehicle` | `0xf9f74865` | -101234587 |
| `weapon_run_over_by_car` | `0x2335d2e1` | 590729953 |
| `weapon_rammed_by_car` | `0xcef2385b` | -822986661 |
| `weapon_explosion` | `0x27f25c0e` | 670194702 |
| `weapon_fire` | `0x402a95e0` | 1076532704 |
| `weapon_bleeding` | `0xa7c6fe59` | -1480130983 |
| `weapon_electric_fence` | `0x25ae43ee` | 632177646 |
| `weapon_machinery` | `0x2a840bc3` | 713296835 |
| `weapon_poison` | `0xaced139b` | -1393749093 |
| `weapon_rotors` | `0x2f98fef7` | 798555895 |
| `weapon_smoke` | `0x5909133f` | 1493766975 |
| `weapon_script` | `0xbc06b800` | -1140410368 |

A death by `SetEntityHealth(ped, 0)` has no cause (0).

## Parameters

* **ped**: `PlayerPedId()`; other characters give 0.

## Return value

A signed hash, or 0 when not known.

## Example

```lua
AddEventHandler("baseevents:onPlayerDied", function(killerType, coords, weapon)
    if weapon == 1285486694 then print("fell to death") end
end)
```
