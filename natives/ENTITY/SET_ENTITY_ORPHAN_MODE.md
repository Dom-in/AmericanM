---
ns: ENTITY
apiset: server
---

## SET_ENTITY_ORPHAN_MODE

```lua
-- server
local exists = SetEntityOrphanMode(id, mode)
```

Says what happens to an entity when its owner is gone. Modes:

* **0**: deleted when its owner is gone and no other player in range can take over. An entity that never had an owner waits for its first.
* **1**: deleted as soon as its owner leaves the server, even if other players are near. If the owner only goes out of range, it is kept like mode 2.
* **2**: kept where it is without an owner until a player comes in range. The default for entities made by scripts.

## Parameters

* **id**: The entity.
* **mode**: 0, 1 or 2. Other values raise an error.

## Return value

Whether the entity exists.
