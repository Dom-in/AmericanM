-- carhud (server): /hudunits kmh|mph switches the caller's HUD.

RegisterCommand("hudunits", function(source, args)
    local u = args[1]
    if source == 0 then
        print("hudunits is for players")
        return
    end
    if u ~= "kmh" and u ~= "mph" then
        TriggerClientEvent("chat:message", source, "usage: /hudunits kmh|mph")
        return
    end
    TriggerClientEvent("carhud:units", source, u)
end, false)
