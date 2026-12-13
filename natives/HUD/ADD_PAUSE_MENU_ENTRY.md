---
ns: HUD
apiset: client
---

## ADD_PAUSE_MENU_ENTRY

```lua
-- client
AddPauseMenuEntry(id, label)
```

Adds an entry of the resource's own to the game's pause menu, between Map and Settings. When the player picks it, the menu closes and the resource hears the client event `americanm:pauseMenuEntry(id)`. The game's screen behind that place does not open.

Adding an entry with an id the resource already used gives it the new label. The menu builds its list when it opens: an entry added (or relabelled) while it is open shows the next time it opens. A resource's entries go when it stops.

The menu has room for 4 entries, all resources together, given out first come, first served. When it is full, the entry is left out and the client log says so.

## Parameters

* **id**: 1-32 of `A-Z a-z 0-9 _ -`, unique among the resource's entries. At most 4 entries a resource.
* **label**: The entry's text, one line of up to 40 characters.

## Examples

```lua
AddPauseMenuEntry("garage", "Garage")

AddEventHandler("americanm:pauseMenuEntry", function(id)
    if id == "garage" then
        SendNUIMessage({ open = "garage" })
        SetNuiFocus(true, true)
    end
end)
```
