---
ns: RESOURCE
apiset: server
---

## START_RESOURCE

```lua
-- server
local ok = StartResource(name)
```

Starts a resource (and what it depends on) after the current call, as `ensure name` on the console.

## Parameters

* **name**: The resource.

## Return value

`false` for a name that cannot be a resource, otherwise `true`.
