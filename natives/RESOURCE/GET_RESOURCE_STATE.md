---
ns: RESOURCE
apiset: shared
---

## GET_RESOURCE_STATE

```lua
-- shared
local state = GetResourceState(name)
```

Whether a resource runs.

## Parameters

* **name**: The resource.

## Return value

`"started"`, `"stopped"` or `"missing"` (clients only see started ones).
