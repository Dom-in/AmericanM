---
ns: HUD
apiset: client
---

## SET_BLIP_ALPHA

```lua
-- client
SetBlipAlpha(blip, alpha)
```

How see-through a blip is: 0 is unseen, 255 fully drawn.

**Not shown in the game yet:** the value is kept with the blip until the
map can use it.

## Parameters

* **blip**: From [ADD_BLIP_FOR_COORD](ADD_BLIP_FOR_COORD.md), of this resource.
* **alpha**: 0 to 255; values outside that are clamped.
