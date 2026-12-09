---
ns: KVP
apiset: server
---

## SET_RESOURCE_KVP_INT

```lua
-- server
SetResourceKvpInt(key, value)
```

Stores a whole number under a key, kept across restarts.

## Parameters

* **key**: 1 to 256 bytes.
* **value**: A 64-bit integer.

## Examples

```lua
SetResourceKvpInt("visits", GetResourceKvpInt("visits") + 1)
```
