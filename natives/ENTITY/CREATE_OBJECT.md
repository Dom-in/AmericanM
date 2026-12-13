---
ns: ENTITY
apiset: server
---

## CREATE_OBJECT

```lua
-- server
local id = CreateObject(model, x, y, z)
```

Adds an object to the server's entity registry.

## Parameters

* **model**: A model name, its model key ([GET_MODEL_KEY](../ANM/GET_MODEL_KEY.md)) or a `GetHashKey` hash of its name.
* **x**: East.
* **y**: North.
* **z**: Height.

## Return value

The entity id.
