---
ns: CFX
apiset: shared
---

## EXPORTS

```lua
-- shared
exports(name, fn)
local result = exports.resource:name(...)
```

Shares functions between resources on the same side. Arguments and results are copied as values. The callee runs with its own resource's time limit; calls can nest 16 deep. Errors, a missing resource or a missing export raise a Lua error in the caller.

## Parameters

* **name**: The export's name.
* **fn**: The function to share.

## Return value

What the export returns.

## Examples

```lua
-- resource "bank"
exports("deposit", function(player, amount) return 100 + amount end)

-- another resource
local ok, total = pcall(function() return exports.bank:deposit(source, 25) end)
```
