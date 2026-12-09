---
ns: ENTITY
apiset: server
---

## CREATE_VEHICLE

```lua
-- server
local id = CreateVehicle(model, x, y, z, heading?)
```

Adds a vehicle to the server's entity registry.

## Parameters

* **model**: A model name (hashed) or hash.
* **x**: East.
* **y**: North.
* **z**: Height.
* **heading**: Degrees.

## Return value

The entity id.
