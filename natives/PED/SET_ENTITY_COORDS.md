---
ns: PED
apiset: shared
---

## SET_ENTITY_COORDS

```lua
-- client
SetEntityCoords(PlayerPedId(), x, y, z)
-- server
SetEntityCoords(GetPlayerPed(source), x, y, z)
```

Moves a player's character.

On a client it moves this player's character, as `SetPlayerCoords`.
Other entities cannot be moved from a client.

On the server it moves the character of the player whose ped from
[GET_PLAYER_PED](../PLAYER/GET_PLAYER_PED.md) it is given: that player's
game puts them there on its next frame. FiveM's extra arguments (`alive`,
`deadFlag`, `ragdollFlag`, `clearArea`) are accepted and ignored.
[GET_ENTITY_COORDS](../ENTITY/GET_ENTITY_COORDS.md) gives the new place
once the player's game has reported it. Entities from `CreateVehicle`,
`CreatePed` and `CreateObject` cannot be moved yet; for them nothing
happens.

## Parameters

* **ped**: On a client, `PlayerPedId()`; on the server, a player's ped.
* **x**: East, or a `vector3` (then `y` and `z` are left out).
* **y**: North.
* **z**: Height.

Numbers that are not finite or off the map raise an error.
