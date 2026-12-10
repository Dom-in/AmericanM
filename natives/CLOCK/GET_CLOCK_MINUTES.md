---
ns: CLOCK
apiset: client
---

## GET_CLOCK_MINUTES

```lua
-- client
local minute = GetClockMinutes()
```

The shared game clock, the same for every player and never running backwards (the game itself may be up to 90 game seconds off it). The server owns the clock (`time` on the server console, or `ExecuteCommand("time 18:30")` from a server script) and every client follows it.

## Return value

The minute, 0 to 59; 0 before the world is up.
