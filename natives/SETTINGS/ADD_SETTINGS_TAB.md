---
ns: SETTINGS
apiset: client
---

## ADD_SETTINGS_TAB

```lua
-- client
AddSettingsTab(id, label, sections)
```

Adds a tab of the resource's own to the game's settings screen, after AmericanM's Voice and Controls tabs. Its rows are switches, lists, sliders and buttons, drawn and edited as the game's own. Adding a tab with an id the resource already used replaces that tab.

What the player picks is saved for the server they are on and comes back the next time the resource adds the tab, so [GET_SETTINGS_VALUE](GET_SETTINGS_VALUE.md) reads it straight away. The player's changes arrive as the client event `americanm:settingChanged(tab, row, value)`. The tabs go when the resource stops.

The game builds the tab bar each time the screen opens and keeps it until the screen closes. While it is open, a tab added shows the next time it opens, and a tab added again with other rows shows them within about half a second (its new label the next time).

Labels, titles and options are cut to 40 characters and descriptions to 300, on one line, without the game's `~...~` text codes. All resources together have at most 12 tabs and 512 rows; a tab over that is not shown, and the client's log says so.

## Parameters

* **id**: 1-32 of `A-Z a-z 0-9 _ -`, unique among the resource's tabs. At most 4 tabs a resource.
* **label**: The tab's name on the tab bar.
* **sections**: Up to 8 sections, each `{ title = "...", rows = { ... } }` with up to 32 rows. A row has an `id` (unique in the tab), a `type`, a `label`, an optional `description` (shown while the player is on the row), and:
  * `switch`: `value` `true` or `false` (default `false`); `off` and `on`, the words shown (the game language's Off and On if left out).
  * `list`: `options`, 1-16 texts; `value` an option's number from 1, or its text (default 1).
  * `slider`: `min` (default 0) and `max`, whole numbers from 0 to 1000; `value` from `min` to `max` (default `min`).
  * `button`: no value; the player picks it.

## Examples

```lua
AddSettingsTab("hud", "HUD", {
    { title = "Speedometer", rows = {
        { id = "show", type = "switch", label = "Show", value = true },
        { id = "units", type = "list", label = "Units", options = { "km/h", "mph" } },
        { id = "size", type = "slider", label = "Size", min = 1, max = 10, value = 5 },
        { id = "reset", type = "button", label = "Reset position" },
    } },
})

AddEventHandler("americanm:settingChanged", function(tab, row, value)
    if tab == "hud" then
        SendNUIMessage({ setting = row, value = value })
    end
end)
```
