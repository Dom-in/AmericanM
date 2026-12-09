---
ns: STATEBAG
apiset: shared
---

## ENTITY

```lua
-- shared
local bag = Entity(id).state
```

A networked entity's state bag; emptied for everyone when the entity is deleted. The server writes; everyone reads.

## Parameters

* **id**: The entity id.

## Return value

An object whose `state` is the bag.
