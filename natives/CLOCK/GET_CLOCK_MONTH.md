---
ns: CLOCK
apiset: client
---

## GET_CLOCK_MONTH

```lua
-- client
local month = GetClockMonth()
```

The game clock as the players see it. The server owns the clock (`time` on the server console, or `ExecuteCommand("time 18:30")` from a server script) and every client follows it.

## Return value

The month counted from 0 (0 is January, 11 is December), as FiveM counts it.
