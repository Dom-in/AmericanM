---
ns: CFX
aliases: ["Citizen.Trace"]
apiset: shared
---

## PRINT

```lua
-- shared
print(...)
```

Writes its arguments, separated by tabs, to the log, tagged with the resource's name. On a client the line also shows in the F8 console.

## Parameters

* **...**: Any values; each goes through `tostring`.
