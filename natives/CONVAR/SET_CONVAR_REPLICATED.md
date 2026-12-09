---
ns: CONVAR
apiset: server
---

## SET_CONVAR_REPLICATED

```lua
-- server
SetConvarReplicated(name, value)
```

Sets a ConVar and sends it to every client, now and when they join.

## Parameters

* **name**: The ConVar.
* **value**: The text value.
