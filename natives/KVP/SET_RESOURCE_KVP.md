---
ns: KVP
apiset: server
---

## SET_RESOURCE_KVP

```lua
-- server
SetResourceKvp(key, value)
```

Stores text under a key, kept across restarts in this resource's own store (`data/kvp/<resource>.json`). Replaces any value the key had.

## Parameters

* **key**: 1 to 256 bytes.
* **value**: Text, at most 64 KiB. All keys and values of a resource together may take 8 MiB; past a limit this raises an error.

## Examples

```lua
SetResourceKvp("motd", "Welcome back")
```
