---
ns: ANM
apiset: server
---

## OS_DATE

```lua
-- server
local text = os.date(format?, time?)
```

Lua's `os.date`, always in UTC (a leading `!` changes nothing). `"*t"` gives a table (`year`, `month`, `day`, `hour`, `min`, `sec`, `wday` with 1 for Sunday, `yday`, `isdst` false). Other formats use the `%` codes: `%Y %y %C %m %d %e %j %H %I %M %S %p %a %A %b %h %B %w %u %D %x %F %T %X %R %c %Z %z %n %t %%`. An unknown code is an error.

## Parameters

* **format**: `"%c"` if left out.
* **time**: Seconds since 1970-01-01; now if left out.

## Return value

The text, or the table for `"*t"`.

## Examples

```lua
print(os.date("%Y-%m-%d %H:%M:%S"))  -- 2026-12-09 18:05:07
```
