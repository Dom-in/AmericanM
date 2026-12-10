---
ns: HUD
apiset: client
---

## SET_BLIP_SCALE

```lua
-- client
SetBlipScale(blip, scale)
```

Sizes a blip's icon on the map: 1.0 is the size the game draws it at.

## Parameters

* **blip**: From [ADD_BLIP_FOR_COORD](ADD_BLIP_FOR_COORD.md).
* **scale**: 0.1 to 10.

## Examples

```lua
local blip = AddBlipForCoord(-1820.0, -2070.0, 5.0)
SetBlipScale(blip, 1.8)
```
