---
ns: SETTINGS
apiset: client
---

## GET_SETTINGS_VALUE

```lua
-- client
local value = GetSettingsValue(tab, row)
```

Reads a row of one of the resource's settings tabs ([ADD_SETTINGS_TAB](ADD_SETTINGS_TAB.md)): what the player picked, or what the resource set.

## Parameters

* **tab**: The tab's id.
* **row**: The row's id.

## Return value

A switch's `true` or `false`, a list's option number (from 1), a slider's number; nil for a button, or for a tab or row the resource does not have.

## Examples

```lua
if GetSettingsValue("hud", "show") then
    SendNUIMessage({ show = true, units = GetSettingsValue("hud", "units") })
end
```
