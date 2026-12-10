-- baseevents (client): vehicle enter and leave, and deaths, as server
-- events.
--
-- A server resource gets them with
--   RegisterNetEvent("baseevents:enteredVehicle", function(seat) ... end)
--   RegisterNetEvent("baseevents:leftVehicle", function(seat) ... end)
--   RegisterNetEvent("baseevents:onPlayerDied", function(killerType, deathCoords) ... end)
--   RegisterNetEvent("baseevents:onPlayerKilled", function(killerId, data) ... end)
--   RegisterNetEvent("baseevents:onPlayerWasted", function(deathCoords) ... end)
-- where `source` is the player, `seat` is "driver", "passenger" or
-- "pilot", and `deathCoords` is { x, y, z } (a list, as in FiveM:
-- deathCoords[1] is x). Client resources hear the death events too
-- (AddEventHandler, same arguments).
--
-- A death caused by another player is `onPlayerKilled`, with the killer's
-- server id and data = { killerinveh = whether their car hit,
-- deathCoords = ... }. Any other death (a fall, drowning, something that
-- is not a player) is `onPlayerDied` with killerType -1. `onPlayerWasted`
-- comes with every death.

CreateThread(function()
    local seat = nil
    while true do
        local now = GetPlayerVehicleSeat()
        if now ~= seat then
            if seat ~= nil then
                TriggerServerEvent("baseevents:leftVehicle", seat)
            end
            if now ~= nil then
                TriggerServerEvent("baseevents:enteredVehicle", now)
            end
            seat = now
        end
        Wait(250)
    end
end)

-- The local player's death: once per death, a second after it happens.
CreateThread(function()
    local dead = false
    while true do
        local ped = PlayerPedId()
        local now = IsPedDeadOrDying(ped, true)
        if now and not dead then
            local at = { table.unpack(GetEntityCoords(ped)) }
            local killer = GetPedSourceOfDeath(ped)
            local player = NetworkGetPlayerIndexFromPed(killer)
            if killer ~= ped and player ~= -1 then
                local id = GetPlayerServerId(player)
                local data = { killerinveh = IsPedInAnyVehicle(killer, false), deathCoords = at }
                TriggerEvent("baseevents:onPlayerKilled", id, data)
                TriggerServerEvent("baseevents:onPlayerKilled", id, data)
            else
                TriggerEvent("baseevents:onPlayerDied", -1, at)
                TriggerServerEvent("baseevents:onPlayerDied", -1, at)
            end
            TriggerEvent("baseevents:onPlayerWasted", at)
            TriggerServerEvent("baseevents:onPlayerWasted", at)
        end
        dead = now
        Wait(100)
    end
end)
