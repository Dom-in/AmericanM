---
ns: KVP
apiset: server
---

## SET_RESOURCE_KVP_FLOAT

```lua
-- server
SetResourceKvpFloat(key, value)
```

Stores a number under a key, kept across restarts.

## Parameters

* **key**: 1 to 256 bytes.
* **value**: A finite number; NaN and infinities raise an error.

## Examples

```lua
SetResourceKvpFloat("tax", 0.08)
```
