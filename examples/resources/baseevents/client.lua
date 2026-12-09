-- baseevents (client): vehicle enter and leave, and deaths, as server
-- events.
--
-- A server resource gets them with
--   RegisterNetEvent("baseevents:enteredVehicle", function(seat) ... end)
--   RegisterNetEvent("baseevents:leftVehicle", function(seat) ... end)
--   RegisterNetEvent("baseevents:onPlayerDied", function(killerType, deathCoords) ... end)
--   RegisterNetEvent("baseevents:onPlayerWasted", function(deathCoords) ... end)
-- where `source` is the player, `seat` is "driver", "passenger" or
-- "pilot", and `deathCoords` is { x, y, z } (a list, as in FiveM:
-- deathCoords[1] is x). Client resources hear the two death events too
-- (AddEventHandler, same arguments).
--
-- The game does not tell who or what killed the player, so every death is
-- `onPlayerDied` with killerType -1 (unknown); `onPlayerKilled` is never
-- sent.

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
            local x, y, z = GetEntityCoords(ped)
            local at = { x or 0.0, y or 0.0, z or 0.0 }
            TriggerEvent("baseevents:onPlayerDied", -1, at)
            TriggerServerEvent("baseevents:onPlayerDied", -1, at)
            TriggerEvent("baseevents:onPlayerWasted", at)
            TriggerServerEvent("baseevents:onPlayerWasted", at)
        end
        dead = now
        Wait(100)
    end
end)
