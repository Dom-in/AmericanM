---
ns: ENTITY
apiset: server
---

## CREATE_PED

```lua
-- server
local id = CreatePed(pedType, model, x, y, z, heading?)
```

Adds a ped to the server's entity registry.

## Parameters

* **pedType**: Ignored.
* **model**: A model name or hash.
* **x**: East.
* **y**: North.
* **z**: Height.
* **heading**: Degrees.

## Return value

The entity id.
