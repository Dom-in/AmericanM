---
ns: CLOCK
apiset: client
---

## GET_CLOCK_MONTH

```lua
-- client
local month = GetClockMonth()
```

The shared game clock, the same for every player and never running backwards (the game itself may be up to 90 game seconds off it). The server owns the clock (`time` on the server console, or `ExecuteCommand("time 18:30")` from a server script) and every client follows it.

## Return value

The month counted from 0 (0 is January, 11 is December), as FiveM counts it.
