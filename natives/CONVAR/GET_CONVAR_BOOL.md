---
ns: CONVAR
apiset: shared
---

## GET_CONVAR_BOOL

```lua
-- shared
local on = GetConvarBool(name, default?)
```

A ConVar as a switch. `true`, `1`, `yes` and `on` read as true; `false`, `0`, `no` and `off` as false, in any case.

## Parameters

* **name**: The ConVar.
* **default**: Returned when it is unset or not one of those words; false if left out.

## Return value

The boolean.

## Examples

```lua
if GetConvarBool("pvp_enabled", true) then print("PvP on") end
```
