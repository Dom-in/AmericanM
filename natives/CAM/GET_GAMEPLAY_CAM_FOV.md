---
ns: CAM
apiset: client
---

## GET_GAMEPLAY_CAM_FOV

```lua
-- client
local fov = GetGameplayCamFov()
local same = GetFinalRenderedCamFov()
```

The camera's vertical field of view, in degrees (about 50 behind the
player on foot).

## Return value

Degrees; 0 before the world is drawn.
