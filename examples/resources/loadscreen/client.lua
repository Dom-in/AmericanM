-- Keeps the loading screen up until the spawn resource has placed the
-- player, then lets it fade out (FiveM's loadscreen_manual_shutdown).

SendLoadingScreenMessage({ tip = "Press F8 for the console." })

AddEventHandler("playerSpawned", function()
    SendLoadingScreenMessage({ tip = "Welcome!" })
    ShutdownLoadingScreenNui()
end)
