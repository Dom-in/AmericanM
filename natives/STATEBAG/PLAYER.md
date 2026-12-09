---
ns: STATEBAG
aliases: ["LocalPlayer"]
apiset: shared
---

## PLAYER

```lua
-- shared
local bag = Player(id).state
```

A player's state bag. The server writes (`bag.key = value` or `bag:set(key, value)`); everyone reads. It goes when the player leaves. On a client, `LocalPlayer.state` is this player's bag.

## Parameters

* **id**: The player's server id.

## Return value

An object whose `state` is the bag.
