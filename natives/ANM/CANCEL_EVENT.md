---
ns: ANM
apiset: server
---

## CANCEL_EVENT

```lua
-- server
CancelEvent()
```

Inside a `playerConnecting` handler: refuses the join, with the reason set through `setKickReason`. Inside an `onResourceStarting` handler: keeps that resource from starting. Elsewhere it is an error.
