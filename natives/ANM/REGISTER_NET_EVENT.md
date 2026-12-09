---
ns: ANM
aliases: ["RegisterServerEvent"]
apiset: shared
---

## REGISTER_NET_EVENT

```lua
-- shared
RegisterNetEvent(name, fn?)
```

Allows the other side to trigger `name`. Events from the other side that no resource registered are dropped. With `fn` it also adds a handler, like `AddEventHandler`.

## Parameters

* **name**: The event name.
* **fn**: Optional handler.
