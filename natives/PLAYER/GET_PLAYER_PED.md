---
ns: PLAYER
apiset: client
---

## GET_PLAYER_PED

```lua
-- client
local ped = GetPlayerPed(player)
```

A player's character. This player's is `PlayerPedId()`; another player's
handle (their character as this client shows it) is valid while they are
in scope. For now these handles work with
[NETWORK_GET_PLAYER_INDEX_FROM_PED](NETWORK_GET_PLAYER_INDEX_FROM_PED.md),
[IS_PED_A_PLAYER](../PED/IS_PED_A_PLAYER.md) and
[GET_PED_SOURCE_OF_DEATH](../PED/GET_PED_SOURCE_OF_DEATH.md); entity
functions such as `GetEntityCoords` answer only for `PlayerPedId()`.

## Parameters

* **player**: `PlayerId()` (or -1) for this player, otherwise a player index
  from [GET_ACTIVE_PLAYERS](GET_ACTIVE_PLAYERS.md).

## Return value

A ped handle, or 0 when the player is not in scope.
