---
ns: RESOURCE
apiset: server
---

## GET_NUM_RESOURCE_METADATA

```lua
-- server
local n = GetNumResourceMetadata(name, key)
```

How many values a resource's `[metadata]` key has.

## Parameters

* **name**: The resource.
* **key**: The metadata key.

## Return value

The count (0 when absent).
