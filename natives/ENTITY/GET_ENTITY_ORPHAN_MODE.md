---
ns: ENTITY
apiset: server
---

## GET_ENTITY_ORPHAN_MODE

```lua
-- server
local mode = GetEntityOrphanMode(id)
```

An entity's orphan mode (see [SET_ENTITY_ORPHAN_MODE](SET_ENTITY_ORPHAN_MODE.md)).

## Parameters

* **id**: The entity.

## Return value

0, 1 or 2, or nil if there is no such entity.
