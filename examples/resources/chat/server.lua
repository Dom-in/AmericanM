-- chat (server): a player's line goes to everyone with their name.

local MAX = 200

RegisterNetEvent("chat:say", function(text)
    local from = source
    if type(text) ~= "string" then return end
    text = text:gsub("[%c]", " "):match("^%s*(.-)%s*$")
    if text == "" or #text > MAX then return end
    local name = GetPlayerName(from) or ("player " .. tostring(from))
    print(name .. ": " .. text)
    TriggerClientEvent("chatMessage", -1, name, { 255, 255, 255 }, text)
end)
