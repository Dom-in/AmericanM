# Movement checks

The server runs no game, so it can't know where a player really is. It can
see moves that no player can make between two of their states, and flag
them:

- `invalid`: numbers that are not finite, or a place outside the world. The
  server refuses the state.
- `speed`: a velocity above `max_speed`.
- `teleport`: a jump farther than `max_speed` allows in the time between two
  states. The server takes the new place anyway, so a player moved by
  something the server didn't see doesn't get stuck.

```toml
[movement]
check = "log"      # off, log, event or kick
max_speed = 200.0  # metres a second; faster than any vehicle
join_grace = 90    # seconds after joining with no checks but `invalid`
```

| `check` | What happens |
|---|---|
| `off` | No checks. Invalid states are still refused. |
| `log` (default) | A warning in the server log: the 1st, 2nd, 4th, 8th... flag of each player. |
| `event` | The log, plus the `playerBadMovement(player, reason, detail)` event for server scripts. |
| `kick` | The log and the event. A player flagged 3 times within a minute is kicked ("impossible movement"). |

The console's `players` shows each player's flag count.

## Not flagged

- **The first spawn:** the first `join_grace` seconds after joining.
- **Moves by the server:** 3 seconds after `SetEntityCoords(GetPlayerPed(id), ...)`
  or `SetPlayerRoutingBucket`.
- **Respawns:** a dead player (the `DEAD` pose, or their game reporting the death), and 3 seconds after they stop
  being dead.
- **Falling:** moving down isn't limited.
- **Cars:** `max_speed` is above any vehicle.
- **Stalls:** the time between two states is taken from the player's own clock
  (`time_ms`), at most 1 second more than the server saw. So after a lost
  second, the late states arriving together aren't a teleport.

A client script that moves its own player (`SetPlayerCoords` on the client)
is flagged as a teleport, because the server can't tell it from a cheat.
Move players from the server instead, with
`SetEntityCoords(GetPlayerPed(id), x, y, z)`.

Example: tell admins.

```lua
AddEventHandler("playerBadMovement", function(player, reason, d)
    print(("%s: %s (%.0f m in %.2f s, %.0f m/s)"):format(
        GetPlayerName(player), reason, d.distance, d.seconds, d.speed))
end)
```
