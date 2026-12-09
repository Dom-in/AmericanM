-- chat (client): T opens the input, Enter sends, Esc closes. Lines come
-- from players (chat:say), the server (SendChatMessage) and resources
-- (TriggerClientEvent "chatMessage" or "chat:message").

local open = false

local function show(author, text)
    SendNUIMessage({ type = "line", author = author or "", text = tostring(text) })
end

-- FiveM's shape: author, colour, text. Lines from the server's own
-- SendChatMessage arrive here too, with an empty author.
RegisterNetEvent("chatMessage")
AddEventHandler("chatMessage", function(author, _color, text)
    show(author, text)
end)

RegisterNetEvent("chat:message", function(text)
    show("", text)
end)

local function setOpen(on)
    open = on
    SetNuiFocus(on, on)
    SendNUIMessage({ type = on and "open" or "close" })
end

RegisterCommand("openchat", function()
    if not open and not IsPauseMenuActive() then
        setOpen(true)
    end
end)
RegisterKeyMapping("openchat", "Open the chat", "keyboard", "T")

RegisterNUICallback("send", function(data, cb)
    setOpen(false)
    local text = type(data) == "table" and data.text or nil
    if type(text) == "string" then
        text = text:match("^%s*(.-)%s*$")
        if text:sub(1, 1) == "/" then
            if #text > 1 then ExecuteCommand(text:sub(2)) end
        elseif text ~= "" then
            TriggerServerEvent("chat:say", text)
        end
    end
    cb({ ok = true })
end)

RegisterNUICallback("close", function(_, cb)
    setOpen(false)
    cb({ ok = true })
end)
