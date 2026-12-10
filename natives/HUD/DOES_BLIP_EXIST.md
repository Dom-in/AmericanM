---
ns: HUD
apiset: client
---

## DOES_BLIP_EXIST

```lua
-- client
local exists = DoesBlipExist(blip)
```

Whether this resource has a blip with this id that it has not removed.

## Parameters

* **blip**: From [ADD_BLIP_FOR_COORD](ADD_BLIP_FOR_COORD.md).

## Return value

`true` while the blip is on the map.
