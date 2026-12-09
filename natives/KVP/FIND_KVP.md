---
ns: KVP
apiset: server
---

## FIND_KVP

```lua
-- server
local key = FindKvp(handle)
```

The next key of a walk begun with `StartFindKvp`.

## Parameters

* **handle**: From `StartFindKvp`.

## Return value

The key, or nil at the end (or for an ended handle).
