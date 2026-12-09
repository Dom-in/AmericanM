---
ns: ENTITY
apiset: client
---

## GET_ENTITY_HEALTH

```lua
-- client
local health = GetEntityHealth(id)
```

The health of this player's character, as the game keeps it. A fresh character has 130; 0 means dead. Other players' health is not known on this client.

## Parameters

* **id**: `PlayerPedId()`. Any other id gives 0.

## Return value

The health, rounded to a whole number. 0 before the character exists.

## Examples

```lua
RegisterCommand("hp", function()
    print("health", GetEntityHealth(PlayerPedId()))
end)
```
