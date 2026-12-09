---
ns: RESOURCE
apiset: server
---

## GET_RESOURCE_METADATA

```lua
-- server
local value = GetResourceMetadata(name, key, i)
```

One of a resource's `[metadata]` values, as map resources use them for spawn points.

## Parameters

* **name**: The resource.
* **key**: The metadata key.
* **i**: From 0.

## Return value

The value, or nil.
