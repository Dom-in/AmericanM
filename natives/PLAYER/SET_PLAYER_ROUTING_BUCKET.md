---
ns: PLAYER
apiset: server
---

## SET_PLAYER_ROUTING_BUCKET

```lua
-- server
SetPlayerRoutingBucket(id, bucket)
```

Moves a player into a routing bucket. Players and entities only see others in the same bucket (0 by default).

## Parameters

* **id**: The player.
* **bucket**: The bucket number.
