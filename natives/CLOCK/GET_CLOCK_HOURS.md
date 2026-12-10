---
ns: CLOCK
apiset: client
---

## GET_CLOCK_HOURS

```lua
-- client
local hour = GetClockHours()
```

The game clock as the players see it. The server owns the clock (`time` on the server console, or `ExecuteCommand("time 18:30")` from a server script) and every client follows it.

## Return value

The hour, 0 to 23; 0 before the world is up.
