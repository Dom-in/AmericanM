---
ns: HUD
apiset: client
---

## GET_BLIP_FROM_ENTITY

```lua
-- client
local blip = GetBlipFromEntity(entity)
```

The map icon this resource made for an entity with [ADD_BLIP_FOR_ENTITY](ADD_BLIP_FOR_ENTITY.md).

## Parameters

* **entity**: The entity.

## Return value

The blip's id, or 0 when there is none.
