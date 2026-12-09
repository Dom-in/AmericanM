---
ns: VOICE
apiset: client
---

## NETWORK_IS_PLAYER_TALKING

```lua
-- client
local talking = NetworkIsPlayerTalking(player)
```

Whether a player is talking: this player while its voice goes out (push-to-talk held, or open mic and the gate open), another while its voice arrives (until 300 ms after the last frame). Players out of hearing range never count as talking.

## Parameters

* **player**: The player: `PlayerId()` (0) for this player, another by server id.

## Return value

A boolean.
