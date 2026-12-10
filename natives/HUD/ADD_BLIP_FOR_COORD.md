---
ns: HUD
apiset: client
---

## ADD_BLIP_FOR_COORD

```lua
-- client
local blip = AddBlipForCoord(x, y, z)
```

Adds a map icon (a blip) at a place. The game draws it on the pause map and the minimap like its own icons. It starts as a plain dot; [SET_BLIP_SPRITE](SET_BLIP_SPRITE.md) changes it.

The blip belongs to the resource that made it and goes away when that resource stops.

## Parameters

* **x**, **y**, **z**: The place.

## Return value

The blip's id, for the other blip functions.

## Examples

```lua
local shop = AddBlipForCoord(-1760.0, -2004.0, 5.0)
```
