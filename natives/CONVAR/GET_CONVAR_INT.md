---
ns: CONVAR
apiset: shared
---

## GET_CONVAR_INT

```lua
-- shared
local n = GetConvarInt(name, default?)
```

A ConVar as an integer.

## Parameters

* **name**: The ConVar.
* **default**: Returned when it is unset or not a number; 0 if left out.

## Return value

The integer.
