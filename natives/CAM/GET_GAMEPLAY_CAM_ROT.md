---
ns: CAM
apiset: client
---

## GET_GAMEPLAY_CAM_ROT

```lua
-- client
local rot = GetGameplayCamRot(order?)
local same = GetFinalRenderedCamRot(order?)
```

Which way the camera looks, in degrees: `rot.x` is the pitch (up
positive), `rot.y` the roll and `rot.z` the yaw (0 north,
counter-clockwise, as entity headings).

## Parameters

* **order**: FiveM's rotation order; ignored (always as order 2).

## Return value

A `vector3`; (0, 0, 0) before the world is drawn.
