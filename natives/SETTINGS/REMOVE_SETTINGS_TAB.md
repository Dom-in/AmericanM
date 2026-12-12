---
ns: SETTINGS
apiset: client
---

## REMOVE_SETTINGS_TAB

```lua
-- client
RemoveSettingsTab(id)
```

Takes away a tab the resource added with [ADD_SETTINGS_TAB](ADD_SETTINGS_TAB.md). The player's saved picks stay, for when the tab is added again. A resource's tabs also go when it stops.

## Parameters

* **id**: The tab's id. An id the resource has no tab for does nothing.

## Examples

```lua
RemoveSettingsTab("hud")
```
