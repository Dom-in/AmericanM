---
ns: ANM
apiset: shared
---

## GET_HASH_KEY

```lua
-- shared
local hash = GetHashKey(name)
```

The name's 32-bit hash, the same one the game uses for model and other names. Case does not matter.

## Parameters

* **name**: Any text, such as a model name.

## Return value

The hash as a signed 32-bit integer, as in FiveM, so it compares equal to `GetEntityModel`.

## Examples

```lua
print(GetHashKey("adder"))
```
