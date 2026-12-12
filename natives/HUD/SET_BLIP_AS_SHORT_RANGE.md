---
ns: HUD
apiset: client
---

## SET_BLIP_AS_SHORT_RANGE

```lua
-- client
SetBlipAsShortRange(blip, toggle)
```

A short-range blip shows on the minimap only when the player is near it;
it always shows on the pause map.

**Not shown in the game yet:** the setting is kept with the blip until the
minimap can use it.

## Parameters

* **blip**: From [ADD_BLIP_FOR_COORD](ADD_BLIP_FOR_COORD.md), of this resource.
* **toggle**: `true` for short range.
