---
ns: CONVAR
apiset: shared
---

## GET_CONVAR_FLOAT

```lua
-- shared
local x = GetConvarFloat(name, default?)
```

A ConVar as a number. On a client only replicated ConVars can be read.

## Parameters

* **name**: The ConVar.
* **default**: Returned when it is unset or not a finite number; 0.0 if left out.

## Return value

The number.

## Examples

```lua
local rate = GetConvarFloat("payday_rate", 1.0)
```
