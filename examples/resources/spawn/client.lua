-- spawn (client): goes where the server says, then tells it.

RegisterNetEvent("spawn:at", function(x, y, z)
    SetPlayerCoords(x, y, z)
    TriggerServerEvent("spawn:spawned", x, y, z)
end)

TriggerServerEvent("spawn:request")
