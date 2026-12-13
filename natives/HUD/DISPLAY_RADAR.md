---
ns: HUD
apiset: client
---

## DISPLAY_RADAR

```lua
-- client
DisplayRadar(toggle)
```

Turns the minimap off (`false`) or back on (`true`) for this resource.

The minimap is off while any started resource has it off, and back on when
the resources that turned it off stop. Back on, it follows the player's
minimap setting (on by default).

## Parameters

* **toggle**: `false` hides the minimap, `true` shows it again.
