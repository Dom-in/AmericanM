---
ns: HUD
apiset: client
---

## SET_BLIP_SPRITE

```lua
-- client
SetBlipSprite(blip, style)
```

Changes a blip's icon. In this game an icon comes from a blip style, named by a hash, not FiveM's sprite numbers.

Styles known to draw:

| Style | Icon |
|---|---|
| `0xb10e6543` | A plain dot (the default) |
| `0x3ea0a440` | An arrow |

Other styles of the game may stay invisible: AmericanM hides the game's own map icons, and some styles use those hidden icons.

## Parameters

* **blip**: From [ADD_BLIP_FOR_COORD](ADD_BLIP_FOR_COORD.md).
* **style**: A style hash, or a style name (hashed as `GetHashKey` does).

## Examples

```lua
local blip = AddBlipForCoord(-1820.0, -2070.0, 5.0)
SetBlipSprite(blip, 0x3ea0a440)
```
