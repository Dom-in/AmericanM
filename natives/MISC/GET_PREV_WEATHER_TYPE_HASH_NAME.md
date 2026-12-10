---
ns: MISC
apiset: client
---

## GET_PREV_WEATHER_TYPE_HASH_NAME

```lua
-- client
local weather = GetPrevWeatherTypeHashName()
```

The weather the server set (`weather RAIN` on the server console, or `ExecuteCommand("weather RAIN")` from a server script), which every client shows. The shared weather changes at once, so the previous and next weather are the same.

## Return value

The weather name's hash, as `GetHashKey("RAIN")` gives it; 0 outside a session.
