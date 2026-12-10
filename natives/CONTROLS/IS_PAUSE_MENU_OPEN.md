---
ns: CONTROLS
apiset: client
---

## IS_PAUSE_MENU_OPEN

```lua
-- client
local open = IsPauseMenuOpen()
local onMap = IsPauseMenuOpen("Map")
```

Whether one of the game's menus is up. With no name, any of them counts: the pause menu, the map or the settings. With a name, only that one:

| Name | Up while |
|---|---|
| `Map` | the map is open (from the pause menu or with M) |
| `Settings` | the settings are open |
| `Pause` | the pause menu's own list (Map, Settings) shows |

Names are not case-sensitive. An AmericanM function; FiveM has only [IS_PAUSE_MENU_ACTIVE](IS_PAUSE_MENU_ACTIVE.md), which is the same as calling this with no name.

## Parameters

* **name** (optional): `Map`, `Settings` or `Pause`.

## Return value

A boolean.

## Examples

```lua
CreateThread(function()
    while true do
        -- Hide this resource's HUD while any menu is up.
        SendNUIMessage({ hud = not IsPauseMenuOpen() })
        Wait(250)
    end
end)
```
