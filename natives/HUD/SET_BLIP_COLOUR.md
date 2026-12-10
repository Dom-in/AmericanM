---
ns: HUD
apiset: client
---

## SET_BLIP_COLOUR

```lua
-- client
SetBlipColour(blip, colour)
```

Colours a blip's icon. The colours are numbered like FiveM's common ones:

| Number | Colour |
|---|---|
| 0, 4 | White |
| 1 | Red |
| 2 | Green |
| 3 | Blue |
| 5 | Yellow |
| 6 | Light red |
| 7 | Violet |
| 8 | Pink |
| 17 | Orange |
| 25 | Dark green |
| 27 | Purple |
| 29 | Dark blue |
| 40 | Dark grey |

Other numbers are an error.

## Parameters

* **blip**: From [ADD_BLIP_FOR_COORD](ADD_BLIP_FOR_COORD.md).
* **colour**: A number from the table.

## Examples

```lua
local blip = AddBlipForCoord(-1760.0, -2004.0, 5.0)
SetBlipColour(blip, 17)
```
