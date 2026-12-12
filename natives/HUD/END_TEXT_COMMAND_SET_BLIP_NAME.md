---
ns: HUD
apiset: client
---

## END_TEXT_COMMAND_SET_BLIP_NAME

```lua
-- client
BeginTextCommandSetBlipName("STRING")
AddTextComponentString(text)
EndTextCommandSetBlipName(blip)
```

Names a blip, as in FiveM: the name is put together from the text
components added after `BeginTextCommandSetBlipName`, and
`EndTextCommandSetBlipName` gives it to the blip.
`AddTextComponentSubstringPlayerName` and
`AddTextComponentSubstringPlainText` add text the same way. Numbers are
added as text.

The name is given to the game's own blip, the way the game's natives name
a blip. A blip keeps its name when its style changes.

## Parameters

* **blip**: From [ADD_BLIP_FOR_COORD](ADD_BLIP_FOR_COORD.md) or
  [ADD_BLIP_FOR_ENTITY](ADD_BLIP_FOR_ENTITY.md), of this resource.

The first 64 characters are kept; control characters are left out. The
kind given to `BeginTextCommandSetBlipName` (`"STRING"`) is not used. Without
a `BeginTextCommandSetBlipName` before it, or for a blip that does not
exist, nothing happens.

## Examples

```lua
local blip = AddBlipForCoord(-1820.0, -2070.0, 5.0)
BeginTextCommandSetBlipName("STRING")
AddTextComponentString("Gas station")
EndTextCommandSetBlipName(blip)
```
