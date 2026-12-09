---
ns: CFX
apiset: server
---

## SEND_CHAT_MESSAGE

```lua
-- server
SendChatMessage(target, text)
```

Sends a chat line from the server. Clients get it as the local event `chatMessage`.

## Parameters

* **target**: A player id, or -1 for everyone.
* **text**: At most 256 bytes.
