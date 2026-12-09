---
ns: ANM
apiset: shared
---

## GET_INVOKING_RESOURCE

```lua
-- shared
local caller = GetInvokingResource()
```

Inside a function another resource called through `exports`: the name of that resource. Useful to check who may call an export. Anywhere else (an event handler, a command, a thread) it is nil: events do not carry the resource that sent them.

## Return value

The calling resource's name, or nil.

## Examples

```lua
exports("addMoney", function(player, amount)
    if GetInvokingResource() ~= "jobs" then return false end
    -- ...
    return true
end)
```
