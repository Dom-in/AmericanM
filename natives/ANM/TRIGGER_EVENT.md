---
ns: ANM
apiset: shared
---

## TRIGGER_EVENT

```lua
-- shared
TriggerEvent(name, ...)
```

Fires an event for every resource on the same side. On the server it runs after the current call; on a client on the next tick.

## Parameters

* **name**: The event name.
* **...**: Arguments, copied as values (tables, strings, numbers, booleans).
