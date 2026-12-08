-- baseevents (client): vehicle enter and leave, as server events.
--
-- A server resource gets them with
--   RegisterNetEvent("baseevents:enteredVehicle", function(seat) ... end)
--   RegisterNetEvent("baseevents:leftVehicle", function(seat) ... end)
-- where `source` is the player and `seat` is "driver", "passenger" or
-- "pilot".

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
