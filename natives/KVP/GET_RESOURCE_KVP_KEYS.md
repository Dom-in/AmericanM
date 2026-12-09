---
ns: KVP
apiset: server
---

## GET_RESOURCE_KVP_KEYS

```lua
-- server
local keys = GetResourceKvpKeys(prefix?)
```

AmericanM's own: the keys that start with `prefix`, sorted, as a list. The same keys a `StartFindKvp` walk gives, in one call.

## Parameters

* **prefix**: The start of the keys; all keys if left out.

## Return value

A list of keys (empty when none match).

## Examples

```lua
for _, key in ipairs(GetResourceKvpKeys("ban:")) do DeleteResourceKvp(key) end
```
