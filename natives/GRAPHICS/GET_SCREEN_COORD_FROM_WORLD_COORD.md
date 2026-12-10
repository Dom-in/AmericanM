---
ns: GRAPHICS
apiset: client
---

## GET_SCREEN_COORD_FROM_WORLD_COORD

```lua
-- client
local onScreen, x, y = GetScreenCoordFromWorldCoord(worldX, worldY, worldZ)
local onScreen, x, y = World3dToScreen2d(coords)
```

Where a point in the world shows on the screen, from the camera the game
drew its last frame with. `World3dToScreen2d` is the same function. Use
it to place a NUI label over a place or an entity.

## Parameters

* **worldX**, **worldY**, **worldZ**: The point; or one `vector3`.

## Return value

`true` and x, y from 0 to 1 across the game window (0, 0 is the top left)
when the point is in view; otherwise `false`, -1, -1.

## Examples

```lua
CreateThread(function()
    local shop = vector3(-1830.0, -1990.0, 5.5)
    while true do
        local on, x, y = World3dToScreen2d(shop)
        SendNUIMessage({ label = "Shop", show = on, x = x, y = y })
        Wait(0)
    end
end)
```
