---
ns: ANM
apiset: shared
---

## PROMISE_NEW

```lua
-- shared
local p = promise.new()
```

A value that arrives later. `p:resolve(v)` and `p:reject(e)` settle it once; `p:next(onOk, onErr)` returns a new promise for what the callback returns. `promise.resolve(v)`, `promise.reject(e)` and `promise.all(list)` build settled or combined ones.

## Return value

The promise.

## Examples

```lua
local p = promise.new()
SetTimeout(1000, function() p:resolve(42) end)
CreateThread(function() print(Citizen.Await(p)) end)
```
