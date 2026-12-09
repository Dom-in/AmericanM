-- scoreboard (server): everyone on the server, for the player who asks.
-- Clients only know the players near them; the server knows them all.

RegisterNetEvent("scoreboard:ask", function()
    local list = {}
    for _, id in ipairs(GetPlayers()) do
        local n = tonumber(id)
        list[#list + 1] = { id = n, name = GetPlayerName(n), ping = GetPlayerPing(n) }
    end
    TriggerClientEvent("scoreboard:list", source, list)
end)
