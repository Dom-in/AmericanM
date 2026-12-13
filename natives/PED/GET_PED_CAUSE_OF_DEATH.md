---
ns: PED
apiset: client
---

## GET_PED_CAUSE_OF_DEATH

```lua
-- client
local weapon = GetPedCauseOfDeath(ped)
```

What killed this player's character, while it is dead: the weapon hash the
game keeps with what last hurt it (see
[GET_PED_SOURCE_OF_DEATH](GET_PED_SOURCE_OF_DEATH.md)).

Where the game keeps it is not confirmed yet on build b99f876b, so this is 0
for now unless the client is started with `AMERICANM_DEATH_CAUSE_AT` (the
field's offset, for tests). `baseevents` passes it on as `weaponhash`.

## Parameters

* **ped**: `PlayerPedId()`; other characters give 0.

## Return value

A weapon hash, or 0 when not known.

## Example

```lua
AddEventHandler("baseevents:onPlayerKilled", function(killerId, data)
    print("killed by", killerId, "with", data.weaponhash)
end)
```
