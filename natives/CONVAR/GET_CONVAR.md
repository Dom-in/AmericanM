---
ns: CONVAR
apiset: shared
---

## GET_CONVAR

```lua
-- shared
local value = GetConvar(name, default?)
```

A ConVar as text. Clients see replicated ConVars only.

## Parameters

* **name**: The ConVar.
* **default**: Returned when it is not set; `""` if left out.

## Return value

The value.
