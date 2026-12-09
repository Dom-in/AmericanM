---
ns: STATEBAG
apiset: shared
---

## ADD_STATE_BAG_CHANGE_HANDLER

```lua
-- shared
local id = AddStateBagChangeHandler(key, bag, fn)
```

Calls `fn(bag, key, value)` after every matching change to a state bag (`GlobalState`, `Player(id).state`, `Entity(id).state`). Handlers may change bags again, up to 256 rounds in a row.

## Parameters

* **key**: The key, or nil for any.
* **bag**: `"global"`, `"player:<id>"`, `"entity:<id>"`, or nil for any.
* **fn**: The handler.

## Return value

An id for `RemoveStateBagChangeHandler`.

## Examples

```lua
AddStateBagChangeHandler("job", nil, function(bag, key, value)
    print(bag, key, value and value.name)
end)
```
