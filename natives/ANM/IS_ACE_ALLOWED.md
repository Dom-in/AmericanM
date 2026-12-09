---
ns: ANM
apiset: server
---

## IS_ACE_ALLOWED

```lua
-- server
local ok = IsAceAllowed(permission)
```

Whether this resource holds a permission. A resource is the principal `resource.<name>`; grant it with `add_ace resource.<name> <permission> allow` on the console or in `server.toml`. A grant covers the names below it.

## Parameters

* **permission**: A dotted name, such as `command.kick`.

## Return value

`true` or `false`.

## Examples

```lua
if not IsAceAllowed("bank.pay") then print("add_ace resource." .. GetCurrentResourceName() .. " bank.pay allow") end
```
