-- freeroam (server): the default game type.
--
-- Free roam needs no rules of its own: the spawn resource puts players at
-- the map's spawn points and back after a death. This resource tells
-- server lists what runs here: the game type "Freeroam", and the map,
-- which is the first started resource with `spawnpoint` metadata (its
-- `map_name` metadata if it has one, else its resource name).

local function is_map(name)
    return GetNumResourceMetadata(name, "spawnpoint") > 0
end

local function map_title(name)
    if GetNumResourceMetadata(name, "map_name") > 0 then
        return GetResourceMetadata(name, "map_name", 0)
    end
    return name
end

-- `leaving`: a resource that is stopping (still listed as started).
local function update_map(leaving)
    for i = 0, GetNumResources() - 1 do
        local name = GetResourceByFindIndex(i)
        if name ~= leaving and GetResourceState(name) == "started" and is_map(name) then
            SetMapName(map_title(name))
            return
        end
    end
    SetMapName("")
end

SetGameType("Freeroam")
update_map()

AddEventHandler("onResourceStart", function(name)
    if name ~= GetCurrentResourceName() and is_map(name) then
        update_map()
    end
end)

AddEventHandler("onResourceStop", function(name)
    if name == GetCurrentResourceName() then
        SetGameType("")
        SetMapName("")
    elseif is_map(name) then
        update_map(name)
    end
end)
