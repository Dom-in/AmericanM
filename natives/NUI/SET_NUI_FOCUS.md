---
ns: NUI
apiset: client
---

## SET_NUI_FOCUS

```lua
-- client
SetNuiFocus(focus, cursor?)
```

Hands keyboard and mouse to the resource's page (the game stops reading them) until `SetNuiFocus(false)` or the resource stops. The F8 console and the pause menu still come first.

## Parameters

* **focus**: `true` to give the page the input.
* **cursor**: Show the cursor.
