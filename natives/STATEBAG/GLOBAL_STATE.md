---
ns: STATEBAG
apiset: shared
---

## GLOBAL_STATE

```lua
-- shared
GlobalState.key = value
```

The server-wide state bag. The server writes; everyone reads. Setting a key to nil removes it.

## Examples

```lua
GlobalState.round = 3   -- server
print(GlobalState.round) -- either side
```
