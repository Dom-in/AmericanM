---
ns: ENTITY
apiset: shared
---

## NETWORK_GET_ENTITY_OWNER

```lua
-- shared
local player = NetworkGetEntityOwner(id)
```

The player whose game simulates the entity.

## Parameters

* **id**: The entity.

## Return value

The owner's player id, or nil.
