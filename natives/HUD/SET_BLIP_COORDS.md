---
ns: HUD
apiset: client
---

## SET_BLIP_COORDS

```lua
-- client
SetBlipCoords(blip, x, y, z)
SetBlipCoords(blip, vector3(x, y, z))
```

Moves a map icon to another place. It moves on the pause map and the minimap without being made again.

## Parameters

* **blip**: A blip of this resource.
* **x**, **y**, **z**: The new place, or one `vector3`.

## Examples

```lua
local taxi = AddBlipForCoord(-1760.0, -2004.0, 5.0)
SetBlipCoords(taxi, GetEntityCoords(PlayerPedId()))
```
