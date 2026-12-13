---
ns: HUD
apiset: client
---

## DISPLAY_HUD

```lua
-- client
DisplayHud(toggle)
```

Turns the game's HUD off (`false`) or back on (`true`) for this resource:
the health and stamina bars and the HUD's other parts. The minimap is not
part of it; see [DISPLAY_RADAR](DISPLAY_RADAR.md).

The HUD is off while any started resource has it off, and back on when
the resources that turned it off stop.

## Parameters

* **toggle**: `false` hides the HUD, `true` shows it again.

## Notes

While the map, the pause menu or another full-screen menu is open, the game
decides what shows.
