---
ns: ENTITY
apiset: shared
---

## GET_ENTITY_TYPE

```lua
-- shared
local kind = GetEntityType(id)
```

What an entity is.

## Parameters

* **id**: The entity, or `PlayerPedId()`.

## Return value

0 none, 1 ped, 2 vehicle, 3 object.
