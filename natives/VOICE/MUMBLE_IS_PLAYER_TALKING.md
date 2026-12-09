---
ns: VOICE
apiset: client
---

## MUMBLE_IS_PLAYER_TALKING

```lua
-- client
local talking = MumbleIsPlayerTalking(player)
```

The same as [NETWORK_IS_PLAYER_TALKING](NETWORK_IS_PLAYER_TALKING.md).

## Parameters

* **player**: The player: `PlayerId()` (0) for this player, another by server id.

## Return value

A boolean.
