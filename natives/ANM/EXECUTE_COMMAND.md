---
ns: ANM
apiset: shared
---

## EXECUTE_COMMAND

```lua
-- shared
ExecuteCommand(line)
```

Runs a console line. On the server it runs after the current call as if typed in the server console (`ensure`, `set`, `say`, a resource command); lines running lines inside each other stop 8 deep. On a client it runs like an F8 line: a client command, or else the server's.

## Parameters

* **line**: The command line.
