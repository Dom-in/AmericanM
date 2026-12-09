---
ns: RESOURCE
apiset: server
---

## SAVE_RESOURCE_FILE

```lua
-- server
local ok = SaveResourceFile(name, path, data, length?)
```

Writes a file in the calling resource's own folder, replacing it whole (a crash leaves the old or the new file, never half). Folders on the way are made. Refused, with a line in the log: another resource's name, a path that leaves the folder (also through a link), `resource.toml`, or more than 16 MiB. A client file changed this way reaches clients when the resource restarts.

## Parameters

* **name**: The resource: must be `GetCurrentResourceName()`.
* **path**: The file's path inside it, relative.
* **data**: The contents.
* **length**: Optional: write only the first `length` bytes. A negative value means all.

## Return value

`true` when written, otherwise `false`.

## Examples

```lua
local res = GetCurrentResourceName()
SaveResourceFile(res, "data/scores.json", json.encode(scores))
```
