---
ns: ANM
apiset: shared
---

## JSON_ENCODE

```lua
-- shared
local text = json.encode(value, options?)
```

Turns a value into JSON. A table with keys 1..n becomes an array, an empty table `[]`, any other table an object. Functions, NaN and infinities are an error; nesting stops at 32 levels.

## Parameters

* **value**: The value.
* **options**: `{ indent = true }` for indented output.

## Return value

The JSON text.
