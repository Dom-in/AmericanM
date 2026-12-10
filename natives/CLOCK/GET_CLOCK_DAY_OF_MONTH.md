---
ns: CLOCK
apiset: client
---

## GET_CLOCK_DAY_OF_MONTH

```lua
-- client
local day = GetClockDayOfMonth()
```

The game clock as the players see it. The server owns the clock (`time` on the server console, or `ExecuteCommand("time 18:30")` from a server script) and every client follows it.

## Return value

The day of the month, 1 to 31; 0 before the world is up.
