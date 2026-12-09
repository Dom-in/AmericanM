---
ns: CFX
apiset: server
---

## CANCEL_EVENT

```lua
-- server
CancelEvent()
```

Inside a `playerConnecting` handler: refuses the join, with the reason set through `setKickReason`. Elsewhere it is an error.
