---
ns: ANM
apiset: server
---

## OS_CLOCK

```lua
-- server
local s = os.clock()
```

Seconds, with a fraction, since the resource's Lua state was made. Use it to measure how long something takes. (Lua's own counts processor time; here it is wall time.)

## Return value

The seconds as a number.

## Examples

```lua
local t = os.clock()
DoWork()
print(("took %.1f ms"):format((os.clock() - t) * 1000))
```
