---
ns: ENTITY
apiset: server
---

## SET_ENTITY_DISTANCE_CULLING_RADIUS

```lua
-- server
local exists = SetEntityDistanceCullingRadius(id, radius)
```

Gives one entity its own range. Players in its routing bucket within that many metres have it in scope, and only they may own it. Without it the range is 424 m.

## Parameters

* **id**: The entity.
* **radius**: Metres; 0 goes back to the default. Negative or not finite raises an error.

## Return value

Whether the entity exists.
