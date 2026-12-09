-- spawn (client): goes where the server says; once the player stands
-- there, tells this client's resources (`playerSpawned`, as in FiveM) and
-- the server (`spawn:spawned`).

local spawning = 0

local function dist2(ax, ay, az, bx, by, bz)
    local dx, dy, dz = ax - bx, ay - by, az - bz
    return dx * dx + dy * dy + dz * dz
end

local function near(x, y, z)
    local px, py, pz = GetEntityCoords(PlayerPedId())
    if not px then
        return false
    end
    return dist2(px, py, pz, x, y, z) < 3 * 3
end

RegisterNetEvent("spawn:at", function(x, y, z)
    spawning = spawning + 1
    local mine = spawning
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
            local px, py, pz = GetEntityCoords(PlayerPedId())
            if px and still and dist2(px, py, pz, still[1], still[2], still[3]) < 0.5 * 0.5 then
                stillSince = stillSince or GetGameTimer()
            else
                still, stillSince = px and { px, py, pz }, nil
            end
            local kept = stillSince and GetGameTimer() - stillSince >= 10000
                and dist2(px, py, pz, x, y, z) < 12 * 12
            if near(x, y, z) or kept then
                since = since or GetGameTimer()
                if GetGameTimer() - since >= 5000 or kept then
                    if not near(x, y, z) then
                        x, y, z = px, py, pz -- where the game keeps them
                    end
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
        while not px do
            -- The world is being (re)loaded: wait for the player.
            Wait(500)
            if spawning ~= mine then
                return
            end
            px, py, pz = GetEntityCoords(PlayerPedId())
        end
        print(("spawn: did not reach %.1f,%.1f,%.1f; spawned where the player stands"):format(x, y, z))
        TriggerEvent("playerSpawned", { x = px, y = py, z = pz })
        TriggerServerEvent("spawn:spawned", px, py, pz)
    end)
end)

TriggerServerEvent("spawn:request")

-- After a death the game respawns the player at a place of its own:
-- back to one of the server's spawn points instead.
AddEventHandler("americanm:gameRespawned", function()
    TriggerServerEvent("spawn:request")
end)
