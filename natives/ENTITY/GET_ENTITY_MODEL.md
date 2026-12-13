---
ns: ENTITY
apiset: shared
---

## GET_ENTITY_MODEL

```lua
-- shared
local hash = GetEntityModel(id)
```

An entity's model.

## Parameters

* **id**: The entity.

## Return value

The model key, signed 32-bit: `GetEntityModel(car) == GetModelKey("sultan")`.
