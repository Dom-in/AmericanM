---
ns: CFX
aliases: ["Citizen.SetTimeout"]
apiset: shared
---

## SET_TIMEOUT

```lua
-- shared
local id = SetTimeout(ms, fn)
```

Runs `fn` once, `ms` milliseconds from now.

## Parameters

* **ms**: Delay in milliseconds.
* **fn**: The function to run.

## Return value

An id for `ClearTimeout`.

## Examples

```lua
local t = SetTimeout(5000, function() print("five seconds later") end)
```
