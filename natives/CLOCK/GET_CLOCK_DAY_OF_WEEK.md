---
ns: CLOCK
apiset: client
---

## GET_CLOCK_DAY_OF_WEEK

```lua
-- client
local weekday = GetClockDayOfWeek()
```

The game clock as the players see it. The server owns the clock (`time` on the server console, or `ExecuteCommand("time 18:30")` from a server script) and every client follows it.

## Return value

The day of the week, 0 (Sunday) to 6 (Saturday).
