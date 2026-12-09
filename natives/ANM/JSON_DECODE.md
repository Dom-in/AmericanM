---
ns: ANM
apiset: shared
---

## JSON_DECODE

```lua
-- shared
local value = json.decode(text)
```

Reads JSON. Arrays become lists from 1; `null` becomes nil. Bad JSON is an error.

## Parameters

* **text**: The JSON text.

## Return value

The value.
