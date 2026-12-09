---
ns: KVP
apiset: server
---

## GET_RESOURCE_KVP_STRING

```lua
-- server
local text = GetResourceKvpString(key)
```

Reads a stored value as text. A number stored with the Int or Float setters comes back as its text.

## Parameters

* **key**: The key.

## Return value

The text, or nil when the key is missing.
