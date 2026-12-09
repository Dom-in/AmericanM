---
ns: RESOURCE
apiset: shared
---

## LOAD_RESOURCE_FILE

```lua
-- shared
local text = LoadResourceFile(name, path)
```

Reads a file of a resource. On the server: any file in the resource's folder (a relative path that cannot leave it, at most 16 MiB). On a client: one of the client files the server sent.

## Parameters

* **name**: The resource.
* **path**: The file's path inside it.

## Return value

The file's contents as a string, or nil.

## Examples

```lua
local cfg = json.decode(LoadResourceFile(GetCurrentResourceName(), "config.json"))
```
