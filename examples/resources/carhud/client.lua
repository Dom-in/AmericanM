-- carhud (client): sends the HUD what it shows, only when it changes.

local units = "kmh"          -- or "mph", switched by the server's /hudunits
local last = nil

RegisterNetEvent("carhud:units", function(u)
    if u == "kmh" or u == "mph" then
        units = u
        last = nil           -- resend with the new units
    end
end)

local function compass(heading)
    -- heading: radians from north (+y), counter-clockwise; to degrees clockwise.
    local deg = (-math.deg(heading)) % 360
    local names = { "N", "NE", "E", "SE", "S", "SW", "W", "NW" }
    return names[math.floor((deg + 22.5) / 45) % 8 + 1], math.floor(deg + 0.5) % 360
end

CreateThread(function()
    while true do
        local state
        if IsPlayerInVehicle() and not IsPauseMenuActive() then
            local mps = GetPlayerSpeed()
            local speed = units == "mph" and mps * 2.23694 or mps * 3.6
            local dir, deg = compass(GetPlayerHeading())
            state = {
                show = true,
                speed = math.floor(speed + 0.5),
                units = units,
                dir = dir,
                deg = deg,
                seat = GetPlayerVehicleSeat(),
            }
        else
            state = { show = false }
        end
        local key = state.show and table.concat({ state.speed, state.units, state.dir, state.deg, state.seat }, "|") or "hidden"
        if key ~= last then
            SendNUIMessage(state)
            last = key
        end
        Wait(50)
    end
end)

print("carhud ready")
