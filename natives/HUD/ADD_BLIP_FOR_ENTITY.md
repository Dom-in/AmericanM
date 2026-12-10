---
ns: HUD
apiset: client
---

## ADD_BLIP_FOR_ENTITY

```lua
-- client
local blip = AddBlipForEntity(entity)
```

Adds a map icon that follows an entity: another player's character (`GetPlayerPed(id)`), the local player's (`PlayerPedId()`), or a car or ped of the server's.

The icon is moved to the entity's place five times a second. When the entity is gone from this client (deleted, or out of this player's scope), the icon goes too, so check [DOES_BLIP_EXIST](DOES_BLIP_EXIST.md) before you use it again.

Everything else works as for [ADD_BLIP_FOR_COORD](ADD_BLIP_FOR_COORD.md): sprite, colour and scale, and the icon goes when the resource stops.

## Parameters

* **entity**: The entity to follow.

## Return value

The blip's id, or 0 when the entity doesn't exist on this client.

## Examples

```lua
-- A blue dot on every other player near enough to be seen.
CreateThread(function()
    while true do
        for _, player in ipairs(GetActivePlayers()) do
            local ped = GetPlayerPed(player)
            if player ~= PlayerId() and GetBlipFromEntity(ped) == 0 then
                SetBlipColour(AddBlipForEntity(ped), 3)
            end
        end
        Wait(1000)
    end
end)
```
