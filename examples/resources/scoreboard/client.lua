-- scoreboard (client): hold Home to see who is on the server. Players in
-- this player's scope (near enough to be seen) are marked.

local shown = false

RegisterCommand("+scoreboard", function()
    if shown or IsPauseMenuActive() then return end
    shown = true
    TriggerServerEvent("scoreboard:ask")
end)

RegisterCommand("-scoreboard", function()
    shown = false
    SendNUIMessage({ show = false })
end)

RegisterKeyMapping("+scoreboard", "Show the players", "keyboard", "Home")

RegisterNetEvent("scoreboard:list", function(list)
    if not shown or type(list) ~= "table" then return end
    local me = GetPlayerServerId()
    local rows = {}
    for _, p in ipairs(list) do
        rows[#rows + 1] = {
            id = p.id,
            name = p.name,
            ping = p.ping,
            me = p.id == me,
            near = p.id ~= me and GetPlayerFromServerId(p.id) ~= -1,
        }
    end
    table.sort(rows, function(a, b) return a.id < b.id end)
    SendNUIMessage({ show = true, players = rows })
end)
