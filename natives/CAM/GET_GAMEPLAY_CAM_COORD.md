---
ns: CAM
apiset: client
---

## GET_GAMEPLAY_CAM_COORD

```lua
-- client
local at = GetGameplayCamCoord()
local same = GetFinalRenderedCamCoord()
```

Where the camera is: the one the game drew its last frame with.
`GetFinalRenderedCamCoord` is the same function.

## Return value

A `vector3`; (0, 0, 0) before the world is drawn.

## Examples

```lua
local ped = GetEntityCoords(PlayerPedId())
print(("the camera is %.1f m from the player"):format(#(GetGameplayCamCoord() - ped)))
```
