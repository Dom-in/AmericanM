---
ns: NETWORK
apiset: client
---

## NETWORK_RESURRECT_LOCAL_PLAYER

```lua
-- client
NetworkResurrectLocalPlayer(x, y, z, heading)
```

Brings this player back at a place, dead or alive: the character gets its health back and stands there, facing `heading`. Happens at the next game frame. When the player was dead, `americanm:gameRespawned` fires.

FiveM's further arguments (invincibility, game time) are accepted and ignored.

## Parameters

* **x**, **y**, **z**: The place.
* **heading**: Degrees (0 north, counter-clockwise). Optional, 0 by default.

## Examples

```lua
RegisterCommand("revive", function()
    local x, y, z = GetPlayerCoords()
    NetworkResurrectLocalPlayer(x, y, z + 0.5, 0.0)
end)
```
