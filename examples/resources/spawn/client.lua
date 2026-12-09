-- spawn (client): goes where the server says; once the player stands
-- there, tells this client's resources (`playerSpawned`, as in FiveM) and
-- the server (`spawn:spawned`).

local spawning = 0

local function near(x, y, z)
    local px, py, pz = GetEntityCoords(PlayerPedId())
    if not px then
        return false
    end
    local dx, dy, dz = px - x, py - y, pz - z
    return dx * dx + dy * dy + dz * dz < 3 * 3
end

RegisterNetEvent("spawn:at", function(x, y, z)
    spawning = spawning + 1
    local mine = spawning
    SetPlayerCoords(x, y, z)
    CreateThread(function()
        -- Right after loading, the ground there can take a while to come
        -- in; AmericanM holds the player at the spot (behind a black
        -- screen) until they have stood there for a few seconds, a minute
        -- at most.
        local since, waited = nil, 0
        while waited < 70000 do
            Wait(250)
            waited = waited + 250
            if spawning ~= mine then
                return -- a newer spawn took over
            end
            if near(x, y, z) then
                since = since or GetGameTimer()
                if GetGameTimer() - since >= 5000 then
                    TriggerEvent("playerSpawned", { x = x, y = y, z = z })
                    TriggerServerEvent("spawn:spawned", x, y, z)
                    return
                end
            else
                since = nil
            end
        end
        -- The game kept the player elsewhere (a blocked point, or ground that
        -- never came in): they are in the world all the same, so the rest
        -- (loading screen, game modes) goes on from where they stand.
        local px, py, pz = GetEntityCoords(PlayerPedId())
        print(("spawn: did not reach %.1f,%.1f,%.1f; spawned where the player stands"):format(x, y, z))
        if px then
            TriggerEvent("playerSpawned", { x = px, y = py, z = pz })
            TriggerServerEvent("spawn:spawned", px, py, pz)
        end
    end)
end)

TriggerServerEvent("spawn:request")

-- After a death the game respawns the player at a place of its own:
-- back to one of the server's spawn points instead.
AddEventHandler("americanm:gameRespawned", function()
    TriggerServerEvent("spawn:request")
end)
