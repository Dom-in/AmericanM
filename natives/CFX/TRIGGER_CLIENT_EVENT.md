---
ns: CFX
aliases: ["TriggerLatentClientEvent"]
apiset: server
---

## TRIGGER_CLIENT_EVENT

```lua
-- server
TriggerClientEvent(name, target, ...)
```

Sends an event to one client, or to all. It reaches client scripts that called `RegisterNetEvent(name)`.

## Parameters

* **name**: The event name.
* **target**: A player id, or -1 for everyone.
* **...**: Arguments, copied as values.

## Examples

```lua
TriggerClientEvent("hud:notify", source, "Welcome!")
```
