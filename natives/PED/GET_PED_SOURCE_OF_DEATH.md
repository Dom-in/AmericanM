---
ns: PED
apiset: client
---

## GET_PED_SOURCE_OF_DEATH

```lua
-- client
local killer = GetPedSourceOfDeath(ped)
```

What killed this player's character, while it is dead:
- `PlayerPedId()` when it was its own doing (a fall, drowning, its health set to 0);
- the killer's character (see [GET_PLAYER_PED](../PLAYER/GET_PLAYER_PED.md)) when another player killed it, on foot or with their car;
- 0 for anything else (a car nobody drives, a character that is not a player), or when nothing is known.

The game keeps the last thing that hurt the character; AmericanM reads it
the moment the character dies. A kill by another player is matched against
the characters and cars of the players in scope.

## Parameters

* **ped**: `PlayerPedId()`; other characters give 0.

## Return value

A ped handle, or 0.

## Example

```lua
local killer = GetPedSourceOfDeath(PlayerPedId())
local player = NetworkGetPlayerIndexFromPed(killer)
if killer ~= PlayerPedId() and player ~= -1 then
    print("killed by", GetPlayerName(player))
end
```
