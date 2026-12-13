---
ns: ENTITY
apiset: server
---

## CREATE_PED

```lua
-- server
local id = CreatePed(pedType, model, x, y, z, heading?)
```

Adds a ped to the server's entity registry. Players within 120 m of it see a character of that model standing there, facing `heading`, held at the position the server has for it; [SET_ENTITY_COORDS](../PED/SET_ENTITY_COORDS.md) moves it. It does not walk or react yet. A model the game does not have is not shown.

## Parameters

* **pedType**: Ignored.
* **model**: A model name, its model key ([GET_MODEL_KEY](../ANM/GET_MODEL_KEY.md)) or a `GetHashKey` hash of its name.
* **x**: East.
* **y**: North.
* **z**: Height.
* **heading**: Degrees.

## Return value

The entity id.
