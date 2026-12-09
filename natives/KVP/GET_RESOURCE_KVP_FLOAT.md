---
ns: KVP
apiset: server
---

## GET_RESOURCE_KVP_FLOAT

```lua
-- server
local x = GetResourceKvpFloat(key)
```

Reads a stored value as a number; text is read as a number when it is one.

## Parameters

* **key**: The key.

## Return value

The number; 0.0 when the key is missing or not a number.
