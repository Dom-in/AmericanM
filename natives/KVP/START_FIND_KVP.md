---
ns: KVP
apiset: server
---

## START_FIND_KVP

```lua
-- server
local handle = StartFindKvp(prefix)
```

Begins a walk over the keys that start with `prefix`, in sorted order. The keys are taken when it begins: changes after that do not show in the walk.

## Parameters

* **prefix**: The start of the keys; `""` for all.

## Return value

A handle for `FindKvp` and `EndFindKvp`.

## Examples

```lua
local h = StartFindKvp("cash:")
repeat
    local key = FindKvp(h)
    if key then print(key, GetResourceKvpInt(key)) end
until not key
EndFindKvp(h)
```
