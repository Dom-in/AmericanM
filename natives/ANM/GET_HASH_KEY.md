---
ns: ANM
apiset: shared
---

## GET_HASH_KEY

```lua
-- shared
local hash = GetHashKey(name)
```

The name's 32-bit joaat hash, the one the game uses for weather types and
other names. Case does not matter.

Models are not keyed by it in this game (see
[GET_MODEL_KEY](GET_MODEL_KEY.md)). The model functions still take a hash
this script got from `GetHashKey`: `CreateVehicle(GetHashKey("sultan"), ...)`
makes a sultan.

## Parameters

* **name**: Any text, such as a weather type.

## Return value

The hash as a signed 32-bit integer, as in FiveM.

## Examples

```lua
print(GetHashKey("RAIN") == GetNextWeatherTypeHashName())
```
