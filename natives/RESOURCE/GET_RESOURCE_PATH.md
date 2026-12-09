---
ns: RESOURCE
apiset: server
---

## GET_RESOURCE_PATH

```lua
-- server
local dir = GetResourcePath(name)
```

The folder of a resource on the server's disk, as a full path.

## Parameters

* **name**: The resource.

## Return value

The path, or nil when there is no such resource.

## Examples

```lua
print(GetResourcePath(GetCurrentResourceName()))
```
