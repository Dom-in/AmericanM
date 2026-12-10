---
ns: HUD
apiset: client
---

## GET_BLIP_COORDS

```lua
-- client
local coords = GetBlipCoords(blip)
```

Where a map icon is: the place it was made at or last moved to.

## Parameters

* **blip**: A blip of this resource.

## Return value

A `vector3`: (0, 0, 0) for a blip that doesn't exist.
