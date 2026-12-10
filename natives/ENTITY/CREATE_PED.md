---
ns: ENTITY
apiset: server
---

## CREATE_PED

```lua
-- server
local id = CreatePed(pedType, model, x, y, z, heading?)
```

Adds a ped to the server's entity registry. Players within 120 m of it see a character of that model standing there, facing `heading`; when the server moves it (`SetEntityCoords`), it is put at the new place. It does not walk or react yet. A model the game does not have is not shown.

## Parameters

* **pedType**: Ignored.
* **model**: A model name or hash.
* **x**: East.
* **y**: North.
* **z**: Height.
* **heading**: Degrees.

## Return value

The entity id.
