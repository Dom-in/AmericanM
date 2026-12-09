---
ns: ANM
aliases: ["Await"]
apiset: shared
---

## CITIZEN_AWAIT

```lua
-- shared
local value = Citizen.Await(p)
```

Inside a thread: waits until `p` settles, then returns its value or raises its error. Outside a thread only a settled promise can be awaited.

## Parameters

* **p**: A promise (other values are returned as they are).

## Return value

The promise's value.
