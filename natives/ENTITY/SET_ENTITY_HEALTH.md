---
ns: ENTITY
apiset: client
---

## SET_ENTITY_HEALTH

```lua
-- client
SetEntityHealth(id, health)
```

Sets the health of this player's character on the next game tick. A fresh character has 130. Setting 0 kills the character. A dead character is not brought back: setting health while dead does nothing, and the game respawns the player by itself.

## Parameters

* **id**: `PlayerPedId()`. Any other id is an error: a client changes only its own character.
* **health**: 0 to 10000.

## Examples

```lua
-- A medkit: back to full health.
RegisterCommand("medkit", function()
    SetEntityHealth(PlayerPedId(), 130)
end)
```
