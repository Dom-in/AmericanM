---
ns: PLAYER
apiset: shared
---

## GET_PLAYER_PED

```lua
-- client
local ped = GetPlayerPed(player)
-- server
local ped = GetPlayerPed(source)
```

A player's character.

On a client, this player's is `PlayerPedId()`; another player's handle
(their character as this client shows it) is valid while they are in
scope. For now these handles work with
[NETWORK_GET_PLAYER_INDEX_FROM_PED](NETWORK_GET_PLAYER_INDEX_FROM_PED.md),
[IS_PED_A_PLAYER](../PED/IS_PED_A_PLAYER.md) and
[GET_PED_SOURCE_OF_DEATH](../PED/GET_PED_SOURCE_OF_DEATH.md); entity
functions such as `GetEntityCoords` answer only for `PlayerPedId()`.

On the server, the handle works with the entity functions
[SET_ENTITY_COORDS](../PED/SET_ENTITY_COORDS.md) (moves the player),
[DOES_ENTITY_EXIST](../ENTITY/DOES_ENTITY_EXIST.md),
[GET_ENTITY_COORDS](../ENTITY/GET_ENTITY_COORDS.md),
[GET_ENTITY_HEADING](../ENTITY/GET_ENTITY_HEADING.md),
[GET_ENTITY_VELOCITY](../ENTITY/GET_ENTITY_VELOCITY.md),
[GET_ENTITY_TYPE](../ENTITY/GET_ENTITY_TYPE.md) (1),
[NETWORK_GET_ENTITY_OWNER](../ENTITY/NETWORK_GET_ENTITY_OWNER.md) (the
player) and
[GET_ENTITY_ROUTING_BUCKET](../ENTITY/GET_ENTITY_ROUTING_BUCKET.md), using
the position the player last sent. It stays valid while the player is
connected and has joined.

## Parameters

* **player**: On a client, `PlayerId()` (or -1) for this player, otherwise
  a player index from [GET_ACTIVE_PLAYERS](GET_ACTIVE_PLAYERS.md). On the
  server, a player id (a number or a string such as `source`).

## Return value

A ped handle, or 0 when there is no such player (not in scope, on a
client).
