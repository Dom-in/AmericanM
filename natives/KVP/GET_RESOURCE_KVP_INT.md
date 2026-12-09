---
ns: KVP
apiset: server
---

## GET_RESOURCE_KVP_INT

```lua
-- server
local n = GetResourceKvpInt(key)
```

Reads a stored value as a whole number. A float is cut to its whole part; text is read as a number when it is one.

## Parameters

* **key**: The key.

## Return value

The number; 0 when the key is missing or not a number.
