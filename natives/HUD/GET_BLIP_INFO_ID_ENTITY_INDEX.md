---
ns: HUD
apiset: client
---

## GET_BLIP_INFO_ID_ENTITY_INDEX

```lua
-- client
local entity = GetBlipInfoIdEntityIndex(blip)
```

The entity a map icon follows ([ADD_BLIP_FOR_ENTITY](ADD_BLIP_FOR_ENTITY.md)).

## Parameters

* **blip**: A blip of this resource.

## Return value

The entity, or 0 for a blip made for a place.
