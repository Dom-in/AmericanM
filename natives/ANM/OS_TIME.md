---
ns: ANM
apiset: server
---

## OS_TIME

```lua
-- server
local t = os.time(date?)
local seconds = os.difftime(t2, t1)
```

Lua's `os.time`: seconds since 1970-01-01 UTC. With a date table (`year`, `month`, `day`, and optional `hour` (12 if left out), `min`, `sec`) it gives that moment, in UTC; out-of-range fields roll over (`day = 32` is the next month). `os.difftime(a, b)` is `a - b`. The rest of `os` (programs, files, environment) is not there.

## Parameters

* **date**: Optional date table.

## Return value

The seconds, a whole number.

## Examples

```lua
local week = 7 * 24 * 3600
SetResourceKvpInt("expires", os.time() + week)
```
