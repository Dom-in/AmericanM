---
ns: RESOURCE
apiset: server
---

## STOP_RESOURCE

```lua
-- server
local ok = StopResource(name)
```

Stops a resource after the current call, as `stop name` on the console.

## Parameters

* **name**: The resource.

## Return value

`false` for a name that cannot be a resource, otherwise `true`.
