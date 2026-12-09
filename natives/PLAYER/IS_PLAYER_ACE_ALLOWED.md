---
ns: PLAYER
apiset: server
---

## IS_PLAYER_ACE_ALLOWED

```lua
-- server
local ok = IsPlayerAceAllowed(player, permission)
```

Whether a player holds a permission, through a group they are in (`add_principal`) or a grant of their own (`add_ace identifier.key:...`). A grant covers the names below it: `command` covers `command.kick`.

## Parameters

* **player**: The player's id (a number, or a string such as `source` from a client event).
* **permission**: A dotted name.

## Return value

`true` or `false`; `false` for no such player.

## Examples

```lua
RegisterCommand("heal", function(src)
    if not IsPlayerAceAllowed(src, "admin.heal") then return end
    -- ...
end)
```
