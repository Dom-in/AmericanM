---
ns: ANM
apiset: client
---

## SET_AUTO_RESPAWN_ENABLED

```lua
-- client
SetAutoRespawnEnabled(enabled)
```

Turns the automatic respawn on or off for this resource.

Sessions keep no game saves, and without a save the game never brings a dead player back by itself. So AmericanM does: five seconds after the player dies, the character is restored at the spawn point, and `americanm:gameRespawned` fires. A resource that handles death itself (a hospital, a downed state, a respawn timer) turns this off and calls [NETWORK_RESURRECT_LOCAL_PLAYER](../NETWORK/NETWORK_RESURRECT_LOCAL_PLAYER.md) when it is time.

It stays off while any running resource has turned it off, and comes back on when that resource stops.

## Parameters

* **enabled**: `false` to keep dead players dead until a script brings them back.

## Examples

```lua
-- Ten seconds on the ground, then back at the hospital.
SetAutoRespawnEnabled(false)
CreateThread(function()
    while true do
        Wait(500)
        if IsPlayerDead() then
            Wait(10000)
            NetworkResurrectLocalPlayer(-1790.0, -2004.5, 6.0, 270.0)
        end
    end
end)
```
