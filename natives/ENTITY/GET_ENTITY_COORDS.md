---
ns: ENTITY
apiset: shared
---

## GET_ENTITY_COORDS

```lua
-- shared
local coords = GetEntityCoords(id)
local x, y, z = table.unpack(coords)
```

An entity's position; on a client what its owner last sent.

## Parameters

* **id**: The entity, or `PlayerPedId()`.

## Return value

A `vector3`: (0, 0, 0) when there is no such entity. In JavaScript an
array `[x, y, z]`.
