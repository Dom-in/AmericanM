-- spawn (client): goes where the server says; once the player stands
-- there, tells this client's resources (`playerSpawned`, as in FiveM) and
-- the server (`spawn:spawned`).

local spawning = 0

-- Where the player stands; nil while they are not in the world.
local function here()
    local ped = PlayerPedId()
    if not DoesEntityExist(ped) then
        return nil
    end
    return GetEntityCoords(ped)
end

local function near(at)
    local p = here()
    return p ~= nil and #(p - at) < 3
end

RegisterNetEvent("spawn:at", function(x, y, z)
    spawning = spawning + 1
    local mine = spawning
    local at = vector3(x, y, z)
    SetPlayerCoords(x, y, z)
    CreateThread(function()
        -- Right after loading, the ground there can take a while to come
        -- in; AmericanM holds the player at the spot (behind a black
        -- screen) until they have stood there for a few seconds, a minute
        -- at most. Sometimes the game keeps the player at its own start a
        -- few metres away for good: standing still there for 10 s (within
        -- 12 m) counts too.
        local since, waited = nil, 0
        local still, stillSince = nil, nil
        while waited < 70000 do
            Wait(250)
            waited = waited + 250
            if spawning ~= mine then
                return -- a newer spawn took over
            end
            local p = here()
            if p and still and #(p - still) < 0.5 then
                stillSince = stillSince or GetGameTimer()
            else
                still, stillSince = p, nil
            end
            local kept = stillSince and GetGameTimer() - stillSince >= 10000
                and #(p - at) < 12
            if near(at) or kept then
                since = since or GetGameTimer()
                if GetGameTimer() - since >= 5000 or kept then
                    if not near(at) then
                        at = p -- where the game keeps them
                    end
                    TriggerEvent("playerSpawned", { x = at.x, y = at.y, z = at.z })
                    TriggerServerEvent("spawn:spawned", at.x, at.y, at.z)
                    return
                end
            else
                since = nil
            end
        end
        -- The game kept the player elsewhere (a blocked point, or ground that
        -- never came in): they are in the world all the same, so the rest
        -- (loading screen, game modes) goes on from where they stand.
        local p = here()
        while not p do
            -- The world is being (re)loaded: wait for the player.
            Wait(500)
            if spawning ~= mine then
                return
            end
            p = here()
        end
        print(("spawn: did not reach %.1f,%.1f,%.1f; spawned where the player stands"):format(x, y, z))
        TriggerEvent("playerSpawned", { x = p.x, y = p.y, z = p.z })
        TriggerServerEvent("spawn:spawned", p.x, p.y, p.z)
    end)
end)

TriggerServerEvent("spawn:request")

-- After a death the game respawns the player at a place of its own:
-- back to one of the server's spawn points instead.
AddEventHandler("americanm:gameRespawned", function()
    TriggerServerEvent("spawn:request")
end)
