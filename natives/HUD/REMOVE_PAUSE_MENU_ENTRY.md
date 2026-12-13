---
ns: HUD
apiset: client
---

## REMOVE_PAUSE_MENU_ENTRY

```lua
-- client
RemovePauseMenuEntry(id)
```

Takes away an entry the resource added with [ADD_PAUSE_MENU_ENTRY](ADD_PAUSE_MENU_ENTRY.md); its place is free for another. If the menu is open, the entry goes the next time it opens. A resource's entries also go when it stops.

## Parameters

* **id**: The entry's id. An id the resource has no entry for does nothing.

## Examples

```lua
RemovePauseMenuEntry("garage")
```
