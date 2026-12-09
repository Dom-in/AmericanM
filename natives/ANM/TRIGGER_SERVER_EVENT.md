---
ns: ANM
aliases: ["TriggerLatentServerEvent"]
apiset: client
---

## TRIGGER_SERVER_EVENT

```lua
-- client
TriggerServerEvent(name, ...)
```

Sends an event to the server. It is delivered only if a server resource called `RegisterNetEvent(name)`; the handler sees this player as `source`.

## Parameters

* **name**: The event name.
* **...**: Arguments, copied as values.
