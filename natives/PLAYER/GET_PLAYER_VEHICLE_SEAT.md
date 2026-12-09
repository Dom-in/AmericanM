---
ns: PLAYER
apiset: client
---

## GET_PLAYER_VEHICLE_SEAT

```lua
-- client
local seat = GetPlayerVehicleSeat()
```

Where this player sits.

## Return value

`"driver"`, `"passenger"`, `"pilot"`, or nil on foot.
