---
ns: ANM
aliases: ["Citizen.Wait"]
apiset: shared
---

## WAIT

```lua
-- shared
Wait(ms)
```

Suspends the current thread for at least `ms` milliseconds; `Wait(0)` resumes on the next tick. Calling it outside a thread is an error.

## Parameters

* **ms**: Milliseconds to wait (0 or more).
