---
ns: SETTINGS
apiset: client
---

## SET_SETTINGS_VALUE

```lua
-- client
SetSettingsValue(tab, row, value)
```

Changes a row of one of the resource's settings tabs ([ADD_SETTINGS_TAB](ADD_SETTINGS_TAB.md)); the settings screen shows it at once, open or not. It is the resource's own change: it does not raise `americanm:settingChanged` and is not saved (the saved values are the player's picks).

## Parameters

* **tab**: The tab's id.
* **row**: The row's id; a button cannot be set.
* **value**: `true` or `false` for a switch, an option's number (from 1) or text for a list, a number from `min` to `max` for a slider.

## Examples

```lua
-- Speeds show in mph for players in this server's US region.
SetSettingsValue("hud", "units", "mph")
```
