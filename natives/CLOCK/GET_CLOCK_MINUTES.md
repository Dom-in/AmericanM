---
ns: CLOCK
apiset: client
---

## GET_CLOCK_MINUTES

```lua
-- client
local minute = GetClockMinutes()
```

The game clock as the players see it. The server owns the clock (`time` on the server console, or `ExecuteCommand("time 18:30")` from a server script) and every client follows it.

## Return value

The minute, 0 to 59; 0 before the world is up.
