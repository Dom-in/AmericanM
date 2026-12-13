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

* **model**: A model name, its model key ([GET_MODEL_KEY](../ANM/GET_MODEL_KEY.md)) or a `GetHashKey` hash of its name.
* **x**: East.
* **y**: North.
* **z**: Height.
* **heading**: Degrees.

## Return value

The entity id.

## Notes

The car appears for players within 250 m. One player's game simulates it:
the car falls onto the ground there and stays until someone gets in and
drives it. A model the game does not have is shown as another car.
