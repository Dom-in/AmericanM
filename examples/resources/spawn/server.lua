-- spawn (server): picks spawn points for players.
--
-- Spawn points come from the `spawn_points` ConVar: "x,y,z; x,y,z; ...".
-- Without it, players stay where the game put them.
-- Other resources can send a player back with
-- TriggerEvent("spawn:respawn", playerId).

local points = {}
local next_point = 1

local function load_points()
    points = {}
    for part in string.gmatch(GetConvar("spawn_points", ""), "[^;]+") do
        local x, y, z = string.match(part, "^%s*(-?[%d.]+)%s*,%s*(-?[%d.]+)%s*,%s*(-?[%d.]+)%s*$")
        if x then
            points[#points + 1] = { tonumber(x), tonumber(y), tonumber(z) }
        else
            print("spawn: ignored spawn point '" .. part .. "' (want x,y,z)")
        end
    end
    print("spawn: " .. #points .. " spawn point(s)")
end

-- Round robin, so players joining together do not stand in each other.
local function send_to_spawn(player)
    if #points == 0 then
        return
    end
    if next_point > #points then
        next_point = 1
    end
    local p = points[next_point]
    next_point = next_point + 1
    TriggerClientEvent("spawn:at", player, p[1], p[2], p[3])
end

load_points()

-- The client asks once its scripts run (an event sent before that would
-- not reach it).
RegisterNetEvent("spawn:request", function()
    send_to_spawn(source)
end)

AddEventHandler("spawn:respawn", function(player)
    send_to_spawn(player)
end)

RegisterNetEvent("spawn:spawned")

RegisterCommand("respawn", function(source, args)
    local target = tonumber(args[1]) or source
    if target == 0 then
        print("usage: respawn <player id>")
        return
    end
    send_to_spawn(target)
end, true)
