-- spawn (server): picks spawn points for players.
--
-- Spawn points come from the `spawn_points` ConVar ("x,y,z; x,y,z; ...")
-- and from every started resource's `spawnpoint` metadata (a map
-- resource: `[metadata] spawnpoint = ["x,y,z", ...]` in its resource.toml).
-- Without any, players stay where the game put them.
-- Other resources can send a player back with
-- TriggerEvent("spawn:respawn", playerId).

local points = {}
local next_point = 1

local function add_point(text, from)
    local x, y, z = string.match(text, "^%s*(-?[%d.]+)%s*,%s*(-?[%d.]+)%s*,%s*(-?[%d.]+)%s*$")
    if x then
        points[#points + 1] = { tonumber(x), tonumber(y), tonumber(z) }
    else
        print("spawn: ignored spawn point '" .. text .. "' from " .. from .. " (want x,y,z)")
    end
end

-- `leaving`: a resource that is stopping (still listed as started).
local function load_points(leaving)
    points = {}
    for part in string.gmatch(GetConvar("spawn_points", ""), "[^;]+") do
        add_point(part, "spawn_points")
    end
    for i = 0, GetNumResources() - 1 do
        local name = GetResourceByFindIndex(i)
        if name ~= leaving and GetResourceState(name) == "started" then
            for j = 0, GetNumResourceMetadata(name, "spawnpoint") - 1 do
                add_point(GetResourceMetadata(name, "spawnpoint", j), name)
            end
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

-- The player stands at the spawn point: for other server resources.
RegisterNetEvent("spawn:spawned", function(x, y, z)
    TriggerEvent("spawn:playerSpawned", source, x, y, z)
end)

RegisterCommand("respawn", function(source, args)
    local target = tonumber(args[1]) or source
    if target == 0 then
        print("usage: respawn <player id>")
        return
    end
    send_to_spawn(target)
end, true)

-- Map resources coming and going change the spawn points.
AddEventHandler("onResourceStart", function(name)
    if name ~= GetCurrentResourceName() and GetNumResourceMetadata(name, "spawnpoint") > 0 then
        load_points()
    end
end)

AddEventHandler("onResourceStop", function(name)
    if GetNumResourceMetadata(name, "spawnpoint") > 0 then
        load_points(name)
    end
end)
