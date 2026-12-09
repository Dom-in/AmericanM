---
ns: ENTITY
apiset: shared
---

## GET_ENTITY_COORDS

```lua
-- shared
local x, y, z = GetEntityCoords(id)
```

An entity's position; on a client what its owner last sent.

## Parameters

* **id**: The entity, or `PlayerPedId()`.

## Return value

x, y, z, or nils.
