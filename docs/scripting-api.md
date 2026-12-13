| `playerBadMovement(player, reason, detail)` | A player sent a move no player can make, with `[movement] check = "event"` or `"kick"`: `reason` is `invalid` (the state was refused), `speed` or `teleport`; `detail` has `distance` (metres), `seconds` and `speed` (m/s). See [movement checks](movement-checks.md) |
| `playerDied(player, killer)` | A player's game says they died. `killer` is the player who killed them, or nil (a fall, drowning, not a player). The killer is the victim's game's word: the server checks only that it is another player on the server |
| `playerRevived(player)` | A player who was dead is alive again (respawned or brought back) |
# Scripting API (Lua, API version 1)

AmericanM is a sandbox: the game gives the map and the players, and
everything else (HUDs, jobs, phones, chat…) is a **resource** that server
owners add. A resource is a folder with a `resource.toml` and its Lua, HTML,
CSS and JS files.

```toml
# resources/carhud/resource.toml
version = "1.0.0"
description = "A basic vehicle HUD"
dependencies = []          # resources started before this one

[server]
scripts = ["server.lua"]   # run on the server

[client]
scripts = ["client.lua"]   # run in every player's game
files = ["html/index.html", "html/style.css", "html/hud.js"]
ui_page = "html/index.html"  # an HTML page drawn over the game

[metadata]                 # data for other resources (GetResourceMetadata)
spawnpoint = ["-1820.5, -2004.5, 4.9"]   # a key holds a string or a list
```

To start a new one, `americanm-server --new-resource myhud --lang js --ui`
(or `--lang lua` or `--lang cs`, with or without `--ui`) writes a working resource with a
chat command, a client event and a page. With `--lang cs` the server half is
a C# project to build ([C# resources](csharp.md)).

The server sends client scripts and files to players when they join, and
again whenever the resource restarts. A full example is in
[`examples/resources/carhud`](../examples/resources/carhud).

One page per function, FiveM-style, is in [natives/](../natives/README.md).

## Contents

- [The sandbox and its limits](#the-sandbox-and-its-limits)
- [Shared by both sides](#shared-by-both-sides): threads and timers, ConVars, state bags, exports, JSON and other FiveM names
- [Server functions](#server-functions): resource KVP, database (MySQL), permissions, entities and routing buckets
- [Client functions](#client-functions): loading screen, controls, voice chat, settings tabs
- [Events](#events)
- [JavaScript](#javascript)
- [Values](#values)
- [Not available yet](#not-available-yet)

## The sandbox and its limits

Each resource runs in its own Lua 5.4 state: one resource cannot see
another's globals.

**Libraries available:** `string` (without `string.dump`), `table`, `math`,
`utf8` and `coroutine`.

**Server only:** `os.time`, `os.date`, `os.clock` and `os.difftime` (see
[Server functions](#server-functions)); the rest of `os` is not there.

**Removed:** `io`, the rest of `os`, `package`/`require`, `debug`, `load`,
`loadstring`, `dofile`, `loadfile`, `collectgarbage` and loading bytecode. So
a script cannot touch files (other than its resource's, through
`SaveResourceFile`), start programs or load native code.

| Limit | Server | Client | What happens past it |
|---|---|---|---|
| Memory per resource | 64 MiB | 32 MiB | The allocation fails with a Lua error |
| Time per call (the watchdog) | 250 ms | 100 ms | The call stops with "script exceeded its time budget"; a thread that does this stops for good |
| Threads and timers per resource | 256 | 256 | `CreateThread` / `SetTimeout` raise "too many threads" |
| Event arguments, encoded | 16 KiB | 16 KiB | Refused |
| UI message (`SendNUIMessage`), as JSON | – | 64 KiB | Refused |
| State bag value, encoded | 16 KiB | – | Refused |
| ConVar or state key name | 64 characters: `A-Z a-z 0-9 _ - . :` | | Refused |
| ConVar value | 256 bytes | | Refused |

The watchdog checks every 10,000 Lua instructions, so a `while true do end`
without `Wait` is stopped instead of freezing the server or the game. A
script error stops only the call (or thread) that raised it; it is logged
with the resource's name and the rest keep running.

## Shared by both sides

### Threads and timers

| Function | Notes |
|---|---|
| `CreateThread(fn)` | Starts `fn` as a thread from the next tick (server: every server tick; client: about 100 times a second) |
| `Wait(ms)` | Suspends the current thread for at least `ms` milliseconds. `Wait(0)` waits for the next tick. Only inside a thread |
| `SetTimeout(ms, fn)` | Runs `fn` once after `ms` milliseconds. Returns an id |
| `ClearTimeout(id)` | Cancels a timeout that hasn't run yet |
| `GetCurrentResourceName()` | |
| `print(...)` | To the log, tagged with the resource's name |

```lua
CreateThread(function()
    while true do
        print("still here")
        Wait(60000)
    end
end)

local t = SetTimeout(5000, function() print("five seconds later") end)
-- ClearTimeout(t) would cancel it
```

### ConVars

Named text settings, set by the server owner.

- **In `server.toml`:** put them under `[convars]` (server only) or `[replicated_convars]` (sent to clients too).
- **In the server console:** use `set <name> <value>` or `setr <name> <value>`. `convars` lists them.

```toml
[convars]
max_cars = "12"

[replicated_convars]
game_mode = "race"
```

| Function | Side | Notes |
|---|---|---|
| `GetConvar(name, default?)` | both | The value as text, or `default` (or `""`). Clients see replicated ConVars only |
| `GetConvarInt(name, default?)` | both | The value as an integer, or `default` (or 0) when unset or not a number |
| `GetConvarFloat(name, default?)` | both | The value as a number, or `default` (or 0.0) when unset or not a finite number |
| `GetConvarBool(name, default?)` | both | `true` for `true`, `1`, `yes` or `on`, `false` for `false`, `0`, `no` or `off` (any case); otherwise `default` (or false) |
| `SetConvar(name, value)` | server | Server only |
| `SetConvarReplicated(name, value)` | server | Also sent to every client, now and when they join |

### State bags

Shared values the server owns and every client can read. A bag holds keys
and [values](#values):

- `GlobalState`: one bag for the whole server.
- `Player(id).state`: one bag per player, removed when they leave.
- `LocalPlayer.state`: on a client, its own player's bag (nil before joining).
- `Entity(id).state`: one bag per networked entity (see
  [Entities and routing buckets](#entities-and-routing-buckets)), emptied
  for everyone when the entity is deleted, since its id is reused.

The server writes and clients only read. A client that tries to write gets
an error, and should ask the server with an event instead.

```lua
-- server
GlobalState.round = 3
Player(source).state:set("job", { name = "taxi", rank = 2 })
GlobalState.round = nil            -- removes the key

-- client
print(GlobalState.round, LocalPlayer.state.job and LocalPlayer.state.job.name)
```

| Function | Side | Notes |
|---|---|---|
| `GlobalState.key`, `GlobalState.key = value` | read: both; write: server | |
| `Player(id).state.key`, `Player(id).state:set(key, value)` | read: both; write: server | |
| `LocalPlayer.state.key` | client | |
| `Entity(id).state.key`, `Entity(id).state:set(key, value)` | read: both; write: server | |
| `AddStateBagChangeHandler(key, bag, fn(bag, key, value))` | both | `key` or `bag` nil matches any. `bag` is `"global"`, `"player:<id>"` or `"entity:<id>"`. Runs for every change, after it is made. Returns an id |
| `RemoveStateBagChangeHandler(id)` | both | |

Every change reaches all clients. A client that joins later gets every
current value right after joining; its scripts may already be running
by then, so read values in a change handler or a thread rather than only
at the top of a file. Change handlers may change bags again, up to 256
rounds in a row.

(A key named `set` can't be read with `bag.set`, because that's the method.)

### Exports

Resources share functions with `exports`, as in FiveM. Each resource runs
in its own Lua state, so arguments and results are copied as
[values](#values): tables, strings, numbers and booleans, not functions.
Server resources call server exports, and client resources call client exports.

```lua
-- resource "bank" (server)
exports("deposit", function(player, amount)
    -- ...
    return newBalance
end)

-- any other server resource
local balance = exports.bank:deposit(source, 25)
```

| Form | Notes |
|---|---|
| `exports(name, fn)` | Makes `fn` callable from other resources as `name`; again with the same name replaces it |
| `exports.res:name(...)`, `exports["res"].name(...)` | Calls it and returns its results. An error in it, a missing resource or a missing export raises a Lua error in the caller (catch it with `pcall`) |
| `GetInvokingResource()` | Inside a function another resource called through `exports`: that resource's name. Anywhere else nil (events do not say which resource sent them) |

The called function runs with its own resource's time limit. Exports
that call each other can nest up to 16 deep. A resource's exports go away
when it stops.

### JSON and other FiveM names

| Name | Notes |
|---|---|
| `json.encode(value, { indent = true }?)` | A table with keys 1..n becomes an array, an empty table `[]`, other tables objects (number keys become strings). Functions, NaN and infinities raise an error |
| `json.decode(text)` | Arrays become lists from 1, `null` nil. Bad JSON raises an error |
| `GetHashKey(name)` | The name's joaat hash (case-insensitive), signed 32-bit as in FiveM. The game names weather types and more with it, but not models: see "Model names" |
| `GetModelKey(name)` | The model key the game uses for a model name (case-insensitive), signed 32-bit, as `GetEntityModel` gives it |
| `IsDuplicityVersion()` | true on the server, false on a client |
| `Citizen.CreateThread`, `Citizen.Wait`, `Citizen.SetTimeout`, `Citizen.Trace` | The same as `CreateThread`, `Wait`, `SetTimeout` and `print` |
| `promise.new()`, `p:resolve(v)`, `p:reject(e)`, `p:next(onOk, onErr)` | A value that arrives later. `next` returns a new promise for what its callback returns (or the error it raises); resolving with a promise follows it. `promise.resolve(v)`, `promise.reject(e)` and `promise.all(list)` make settled or combined ones |
| `Citizen.Await(p)`, `Await(p)` | Inside a thread: waits for `p` and returns its value, or raises its error. Outside a thread only a settled promise can be awaited |
| `RegisterServerEvent(name)` | Server: the old name of `RegisterNetEvent` |
| `TriggerLatentClientEvent(name, target, bps, ...)`, `TriggerLatentServerEvent(name, bps, ...)` | Sent at once, like `TriggerClientEvent` and `TriggerServerEvent`; `bps` is ignored |
| `vector2(x, y)`, `vector3(x, y, z)`, `vector4(x, y, z, w)`, `vec2`..`vec4`, `vec(...)` | Vectors. A vector argument counts as its numbers (`vector4(v3, w)`); one number fills them all. `vec` picks the size from the count |
| `v.x`, `v.xy`, `v.zyx`, `v[1]` | Fields and swizzles (a new vector). Fields cannot be added |
| `a + b`, `a - b`, `a * b`, `a / b`, `-v`, `a == b` | Per number, for vectors of one size or a vector and a number |
| `#v`, `norm(v)` | The length, and the vector at length 1 |
| `tostring(v)`, `type(v)`, `table.unpack(v)` | `"vector3(1.0, 2.0, 3.0)"`, `"vector3"`, and the numbers |

Nesting in JSON is limited to 32 levels.

## Server functions

| Function | Notes |
|---|---|
| `RegisterCommand(name, fn(source, args, raw), restricted?)` | `source` is 0 for the console. Restricted commands need the permission `command.<name>` |
| `AddEventHandler(name, fn(...))` | `source` (a global during the call) is the sending player, or nil |
| `RegisterNetEvent(name, fn?)` | Lets clients trigger `name`; client events no resource registered are dropped |
| `TriggerEvent(name, ...)` | To every server resource, after the current call |
| `TriggerClientEvent(name, target, ...)` | `target` is a player id, or -1 for everyone |
| `SendChatMessage(target, text)` | `target` as above; at most 256 bytes |
| `DropPlayer(id, reason)` | |
| `GetPlayers()` | Ids of connected players |
| `GetNumPlayerIndices()`, `GetPlayerFromIndex(i)` | How many players are connected, and the id of the `i`th (from 0), as numbers |
| `GetPlayerName(id)` | |
| `GetPlayerPing(id)` | Round-trip time to the player in ms (updated every second), or 0 for no such player |
| `GetPlayerIdentifier(id, i?)` | `key:<16 hex>`, the same for a player across sessions. A player has one identifier, so `i` (from 0) above 0 gives nil |
| `GetPlayerIdentifiers(id)`, `GetNumPlayerIdentifiers(id)` | The list `{ "key:…" }` and its length (empty and 0 for no such player) |
| `GetPlayerIdentifierByType(id, type)` | The identifier starting `type:`; only `"key"` exists, so FiveM's `"license"` or `"steam"` give nil |
| `ExecuteCommand(line)` | Runs a server console line (`ensure`, `set`, `say`, a resource command, …) after the current call. Lines running lines inside each other stop 8 deep |
| `StartResource(name)`, `StopResource(name)` | `ensure name` and `stop name` as console lines after the current call; false for a name that cannot be one |
| `GetPlayerPosition(id)` | x, y, z the player's game last reported, or nils |
| `GetNumResources()`, `GetResourceByFindIndex(i)` | Every resource the server knows (`i` from 0) |
| `GetResourceState(name)` | `"started"`, `"stopped"` or `"missing"` |
| `GetNumResourceMetadata(name, key)`, `GetResourceMetadata(name, key, i)` | A resource's `[metadata]` values (`i` from 0), as FiveM's map resources use them |
| `LoadResourceFile(name, path)` | A file of a resource as a string, or nil. The path is relative and cannot leave the resource's folder; files over 16 MiB give nil |
| `PerformHttpRequest(url, cb, method?, data?, headers?)` | Calls a web service (http or https) off the server's thread; `cb(status, body, headers, errorData)` runs on a later tick. A 2xx or 3xx answer gives its body; others give nil and the body as `errorData`; no answer gives status 0 and the reason. Header names in `headers` are lowercase. Up to 32 requests in flight per resource, 30 s timeout, bodies up to 16 MiB |
| `SaveResourceFile(name, path, data, length?)` | Writes `data` (its first `length` bytes, if given) to a file of the calling resource, replacing it whole; missing folders are made. Only the resource's own folder: another resource's `name`, a path that leaves the folder (also through a link), `resource.toml` or more than 16 MiB give false and a line in the log. Client files written this way reach clients when the resource restarts |
| `GetResourcePath(name)` | The resource's folder on the server's disk, as a full path, or nil |
| `IsPlayerAceAllowed(id, permission)` | Whether the player holds `permission` (see [Permissions](#permissions)); false for no such player |
| `IsAceAllowed(permission)` | Whether this resource (principal `resource.<name>`) holds `permission` |
| `GetGameName()` | `"gta6"`: the game AmericanM runs |
| `SetGameType(name)` / `SetMapName(name)` | What server lists show for this server: the game type ("Freeroam") and the map. One line, at most 64 characters; `""` clears it. The in-game server browser and the console `status` line show them |
| `os.time(t?)`, `os.date(format?, t?)`, `os.difftime(a, b)` | Lua's own, in UTC (a leading `!` changes nothing). `os.date` knows `*t` and the usual `%` codes (`%Y %m %d %H %M %S %p %A %B %j %F %T %c` and more); an unknown code is an error. `os.time(t)` rolls over out-of-range fields, as Lua does |
| `os.clock()` | Seconds since the resource's Lua state was made, with a fraction: for measuring how long something takes |

### Resource KVP

Keys and values a resource keeps across restarts, as FiveM's resource KVP.
Each resource has its own store, saved to `data/kvp/<resource>.json` in
the server's folder when something changed (once a tick) and when the
resource stops. Keys are 1 to 256 bytes; a string value at most 64 KiB;
all of one resource's keys and values together at most 8 MiB.

| Function | Notes |
|---|---|
| `SetResourceKvp(key, text)`, `SetResourceKvpInt(key, n)`, `SetResourceKvpFloat(key, x)` | Stores a value (replacing any value of the key). Past a limit, or a float that is not finite, raises an error |
| `GetResourceKvpString(key)` | The text, or nil. A number is given as text |
| `GetResourceKvpInt(key)`, `GetResourceKvpFloat(key)` | The number, or 0 when missing. Text is read as a number when it is one |
| `DeleteResourceKvp(key)` | |
| `StartFindKvp(prefix)`, `FindKvp(handle)`, `EndFindKvp(handle)` | Walk the keys starting with `prefix`, in sorted order: `FindKvp` gives the next key, then nil |
| `GetResourceKvpKeys(prefix?)` | AmericanM's own: the same keys as a list |

```lua
local visits = GetResourceKvpInt("visits") + 1
SetResourceKvpInt("visits", visits)

local h = StartFindKvp("cash:")
repeat
    local key = FindKvp(h)
    if key then print(key, GetResourceKvpInt(key)) end
until not key
EndFindKvp(h)
```

### Database (MySQL)

Server Lua talks to a MySQL or MariaDB database with the names FiveM
resources use (oxmysql's `MySQL` table, and the older `MySQL.Async` and
`MySQL.Sync`). There is nothing to install: name the database in
`server.toml`. Keep it under `[convars]`, never `[replicated_convars]`: it
holds the password.

```toml
[convars]
mysql_connection_string = "mysql://rp:secret@127.0.0.1:3306/leonida"
# or: "host=127.0.0.1;port=3306;user=rp;password=secret;database=leonida"
```

Every call runs on a thread of its own and never holds the server. Each
call takes the SQL, then parameters, then a callback that gets the result.
The same call with `.await` (inside `CreateThread`) waits for the result
and gives it back. Calls without `.await` also give a promise. A failed
query is logged; `.await` raises its error.

| Function | Result |
|---|---|
| `MySQL.query(sql, params?, cb?)` | A list of rows (tables keyed by column) for a `SELECT`; `{ affectedRows, insertId }` for anything else |
| `MySQL.single(sql, params?, cb?)` | The first row, or nil |
| `MySQL.scalar(sql, params?, cb?)` | The first column of the first row, or nil |
| `MySQL.insert(sql, params?, cb?)` | The new row's id |
| `MySQL.update(sql, params?, cb?)` | How many rows changed |
| `MySQL.transaction(statements, params?, cb?)` | `true` when every statement went through; otherwise all are rolled back (false, or an error with `.await`). Statements are SQL strings (sharing `params`) or `{ query = sql, values = params }` |
| `MySQL.ready(cb)` | Calls `cb` once the database answers |
| `MySQL.Async.fetchAll`, `fetchSingle`, `fetchScalar`, `insert`, `execute`, `transaction` | As `query`, `single`, `scalar`, `insert`, `update`, `transaction` with a callback |
| `MySQL.Sync.*` | The same names, waiting (as `.await`) |

Parameters are a list for `?` placeholders, or a table of names for
`@name` (or `:name`) placeholders; the keys may be written with or without
the `@`. A table given as a parameter is stored as JSON text.

Values come back as Lua values:
- `TINYINT(1)` as a boolean, other numbers as numbers;
- `DATE`, `DATETIME` and `TIMESTAMP` as milliseconds since 1970 (read as UTC; `os.date("!%F %T", t // 1000)` writes them back as text), `TIME` as `"HH:MM:SS"`;
- NULL as nil, everything else as text.

```lua
RegisterNetEvent("rp:newCharacter", function(name)
    local owner = GetPlayerIdentifierByType(source, "key")
    CreateThread(function()
        local id = MySQL.insert.await("INSERT INTO characters (owner, name) VALUES (?, ?)", { owner, name })
        local row = MySQL.single.await("SELECT * FROM characters WHERE id = @id", { id = id })
        print(row.name)
    end)
end)

MySQL.query("SELECT name, money FROM characters WHERE money > ?", { 1000 }, function(rows)
    for _, r in ipairs(rows) do print(r.name, r.money) end
end)
```

JavaScript server scripts have the same `MySQL` with oxmysql's JavaScript
names: `query`, `single`, `scalar`, `insert`, `update`, `transaction`,
`prepare`, `execute` and `ready` each return a promise (and also take a
callback); a failed query rejects it with an `Error`. Rows are objects,
lists are arrays.

```js
onNet("rp:balance", async () => {
    const player = source;
    const money = await MySQL.scalar("SELECT money FROM characters WHERE owner = ?", [GetPlayerIdentifierByType(player, "key")]);
    emitNet("rp:balance", player, money);
});
```

The connection has no TLS, so keep the database on the same machine or
network. C# resources use it through `MySQL` too ([C#](csharp.md#the-api)):
`await MySQL.Query(...)`, `Insert`, `Scalar<long>` and so on.

### Permissions

Players and resources (principals) belong to groups, and groups are
granted dotted permission names; a grant covers the names below it
(`command` covers `command.kick`). They are set in `server.toml`
(`[permissions.principals]` and `[permissions.groups]`) and, while the
server runs, with these console lines (FiveM's names, also from
`ExecuteCommand`):

| Line | Notes |
|---|---|
| `add_ace <who> <permission> allow` | `who` is `group.<name>`, a player (`identifier.key:<hex>` or `key:<hex>`) or `resource.<name>` |
| `remove_ace <who> <permission>` | Takes a grant back |
| `add_principal <player or resource> group.<name>` | Puts it in the group |
| `remove_principal <player or resource> group.<name>` | |

Changes from the console last until the server stops. Only grants exist:
`deny` is refused, and groups cannot be put inside groups.

```lua
local player = source
ExecuteCommand("add_ace group.mod command.kick allow")
ExecuteCommand("add_principal identifier." .. GetPlayerIdentifier(player) .. " group.mod")
-- The lines run after this call, so ask later:
SetTimeout(0, function() print(IsPlayerAceAllowed(player, "command.kick")) end)  -- true
```

### Entities and routing buckets

The server keeps a registry of networked entities, in the style of
OneSync. Each entity has an owner: the client that simulates it and sends
its state. The server takes state only from the owner and passes it to
the players that can see it.

- **Ownership.** A new entity has no owner until a player is within 424 m
  in its routing bucket; then the nearest one owns it. When the owner
  leaves, goes out of range or changes bucket, the nearest fitting player
  takes over (ties go to the lower player id). `entityOwnerChanged`
  tells server scripts. A new owner's state updates count from 0 again.
- **Orphans.** What happens when the owner is gone and nobody else is in
  range is the entity's orphan mode (`SetEntityOrphanMode`, FiveM's
  numbers): `2` (the default for script-made entities) keeps it where it
  is without an owner until a player comes in range; `0` deletes it (one
  that never had an owner waits for its first); `1` keeps it, but deletes
  it as soon as its owner leaves the server, even if others are near.
- **Scope.** A player sees the entities within 424 m in its own routing
  bucket. Entering and leaving that range creates and removes them on
  that client. `SetEntityDistanceCullingRadius` gives one entity its own
  range, for seeing and owning it.
- **Routing buckets.** Players and entities only see others in the same
  bucket (0 by default).
- **Resources.** Entities a resource's scripts create are deleted when
  that resource stops (after its `onResourceStop` handlers), as in FiveM;
  players' own cars are not.
- **Players.** A player gets the positions of the players in its bucket
  within `stream_radius` (`server.toml`, 400 m by default; the nearest
  128). `playerEnteredScope` and
  `playerLeftScope` tell server scripts when that set changes.

| Function | Notes |
|---|---|
| `CreateVehicle(model, x, y, z, heading?)` | `model` is a name, a model key or a `GetHashKey` hash (see "Model names" below). Returns the entity id |
| `CreatePed(pedType, model, x, y, z, heading?)` | `pedType` is ignored. Players within 120 m see the ped standing there, facing `heading`, made by the game from `model`, held at the position the server has for it (`SetEntityCoords` moves it). It does not walk or react yet |
| `CreateObject(model, x, y, z)` | Players within 150 m see it there, made by the game from `model` (their game is asked to load the model first if it hasn't), and put back when it is knocked away |
| `DeleteEntity(id)` | true if it existed. Players' games delete their copy of an object |
| `SetEntityCoords(id, x, y, z)` | Puts it there, standing still; true if it exists. A car a player simulates is moved by their game (with anyone in it); peds, objects and cars nobody simulates move on the server at once. Also takes a `vector3`, and players' peds (see `GetPlayerPed`) |
| `SetEntityRotation(id, pitch, roll, yaw, order?, p5?)` | Turns it (degrees, kept in -180 to 180); true if it exists. Only FiveM's default order (2) is used. Objects show the whole rotation, peds the yaw. A car a player simulates keeps the rotation its game sends |
| `SetEntityHeading(id, heading)` | The yaw alone, keeping pitch and roll |
| `GetEntityRotation(id)` | A `vector3` (pitch, roll, yaw); (0, 0, 0) without such an entity |
| `DoesEntityExist(id)` | |
| `GetEntityCoords(id)` | A `vector3`; (0, 0, 0) without such an entity, as in FiveM |
| `GetEntityHeading(id)`, `GetEntityModel(id)` | The model is its signed 32-bit model key: `GetEntityModel(car) == GetModelKey("sultan")` |
| `GetEntityType(id)` | 0 none, 1 ped, 2 vehicle, 3 object |
| `NetworkGetEntityOwner(id)` | The owning player's id, or nil |
| `GetAllVehicles()`, `GetAllPeds()`, `GetAllObjects()` | Lists of ids |
| `GetPlayerPed(id)` | A joined player's character, or 0. `DoesEntityExist`, `GetEntityCoords`, `GetEntityHeading`, `GetEntityVelocity` (a `vector3`, metres per second), `GetEntityType` (1), `NetworkGetEntityOwner` (the player) and `GetEntityRoutingBucket` take it, from the state the player last sent; `SetEntityCoords(ped, x, y, z)` moves the player there (given an entity id, it moves the entity). `GetAllPeds()` does not list players. `GetEntityHealth(ped)`, `GetPedArmour(ped)` and `IsPedDeadOrDying(ped)` give what the player's game last reported (0, 0 and false before it did) |
| `SetEntityRoutingBucket(id, bucket)`, `GetEntityRoutingBucket(id)` | |
| `SetPlayerRoutingBucket(id, bucket)`, `GetPlayerRoutingBucket(id)` | |
| `SetEntityOrphanMode(id, mode)`, `GetEntityOrphanMode(id)` | `mode`: 0 delete when nobody can own it, 1 delete when its owner leaves, 2 keep. Other modes raise an error. The setter returns true if the entity exists; the getter nil if not |
| `SetEntityDistanceCullingRadius(id, radius)` | Metres within which players see (and may own) it; 0 goes back to 424. Negative or not finite raises an error. True if the entity exists |

The registry and its network messages work, and client scripts can read
the entities in their scope.

**Players' own cars.** When a player drives a car, their game client
registers it as an entity they own (model, position, rotation, velocity;
at most 8 per player, deleted when they leave) and sends its state 20
times a second; server scripts see it with `entityCreated`,
`GetAllVehicles` and the functions above, and client scripts through
their entity copy. Other players' games show the car, model and all, and
move it along; a model their game doesn't have is shown as a common car.
`americanm bot <server> --around x,y,z --car sultan` emulates a second
player driving a car.

**Model names.** This game does not key its models by joaat, the hash
`GetHashKey` gives. On build b99f876b a model's key is the low 64 bits of
MurmurHash3_x64_128 (seed 0) of its lower-case name; we use the low 32
bits. So:

- `CreateVehicle("sultan", ...)` (and `CreatePed`, `CreateObject`) hash
  the name with the model key. `GetModelKey("sultan")` gives the same
  number, and so does `GetEntityModel` for that car.
- `CreateVehicle(GetHashKey("sultan"), ...)` works too, as FiveM scripts
  write it: each script remembers the names it gave `GetHashKey`, and the
  model functions turn such a hash into that name's model key. A hash
  made elsewhere (another resource, a client, a literal) is taken as a
  model key.
- `GetHashKey` itself stays joaat, because weather types and other game
  names need it (`GetNextWeatherTypeHashName() == GetHashKey("RAIN")`).
  So `GetEntityModel(car) == GetHashKey("sultan")` is false; compare
  with `GetModelKey("sultan")`.
- FiveM model names (`adder`) mostly don't exist in this game.

## Client functions

Client scripts never call into the game directly. They read what
AmericanM reads from the running game, and their requests are carried out
after the call.

| Function | Notes |
|---|---|
| `GetPlayerServerId(player?)` | A player's id on the server; without a player, or with `PlayerId()`, this player's (0 before joining) |
| `GetActivePlayers()` | This player (`PlayerId()`, 0) and the players in its scope: the same routing bucket and near enough that the server sends their positions. Others are numbered by their server ids, so `GetPlayerServerId(p)` is `p` for them |
| `GetPlayerName(player)`, `NetworkIsPlayerActive(player)` | For a player in `GetActivePlayers()`; otherwise `"**Invalid**"` and false, as in FiveM |
| `GetPlayerFromServerId(id)` | The player for a server id: 0 for this player, the id for a player in scope, -1 otherwise |
| `GetPlayerCoords()` | x, y, z, or nils before there is a player |
| `GetPlayerHeading()` | Radians from +y, counter-clockwise |
| `GetPlayerSpeed()` | Metres a second |
| `IsPlayerInVehicle()` | |
| `GetPlayerVehicleSeat()` | `"driver"`, `"passenger"`, `"pilot"` or nil |
| `IsPlayerDead(player?)` | This player (`PlayerId()`, -1 or no argument) is dead: true from a second after the character dies (a shorter blip of the game's flag is not a death) until it is brought back (by default at the spawn point five seconds later, see `SetAutoRespawnEnabled` and `americanm:gameRespawned`). Other players answer false |
| `SetPlayerCoords(x, y, z)` | Moves this player there once the game has loaded the player; an error for points off the map |
| `IsPauseMenuActive()` | The pause menu or another full-screen menu is up |
| `IsPauseMenuOpen([name])` | Any of the game's menus is up; with `"Map"`, `"Settings"` or `"Pause"` only that one ([IS_PAUSE_MENU_OPEN](../natives/CONTROLS/IS_PAUSE_MENU_OPEN.md)) |
| `GetGameTimer()` | Milliseconds since the resource started |
| `SendNUIMessage(table)` | To the resource's `ui_page` as JSON; the page gets it as a `message` event (`event.data`) |
| `SetNuiFocus(focus, cursor?)` | `true` hands keyboard and mouse to the resource's `ui_page` (the game stops reading them) until `SetNuiFocus(false)` or the resource stops. The F8 console and the pause menu still come first |
| `RegisterNUICallback(name, fn(data, cb))` | Answers the page's `fetch("https://<resource>/<name>", { method: "POST", body: JSON.stringify(data) })`. Call `cb(value)` once; the page's promise resolves to `value` as JSON. A call with no handler resolves to `null` |
| `GetParentResourceName()` | This resource's name; pages have the same function |
| `RegisterKeyMapping(command, description, "keyboard", key)` | The key (a `keybinds.txt` name: `T`, `F5`, `Num4`, `Enter`, `Home`, `PageUp`, …) runs the console command while the game has the keyboard (not while a page, the menu or the console has it). A `+name` command also runs `-name` when the key comes up. Other mappers than `"keyboard"` are ignored; the keys go when the resource stops |
| `ExecuteCommand(line)` | Runs a console line as if typed in F8: a client resource's command, or else the server's |
| `LoadResourceFile(name, path)` | One of a running resource's client files (a `files` or `scripts` entry the server sent), or nil |
| `GetResourceState(name)`, `GetNumResources()`, `GetResourceByFindIndex(i)` | The running client resources: `"started"`, otherwise `"missing"`. Clients see no `[metadata]` |
| `SendLoadingScreenMessage(json)` | A JSON string or a table for the loading page (see [Loading screen](#loading-screen)); dropped once that page has closed |
| `ShutdownLoadingScreenNui()`, `ShutdownLoadingScreen()` | Lets a page with `loadscreen_manual_shutdown` close |
| `TriggerServerEvent(name, ...)` | Delivered only if a server resource called `RegisterNetEvent(name)` |
| `TriggerEvent(name, ...)` | To every client resource's `AddEventHandler(name, …)` on this client, on the next tick |
| `RegisterCommand(name, fn(source, args, raw))` | A command for the F8 console (`source` is 0). A line runs the first started resource's command of that name; lines no client resource handles go to the server |
| `RegisterNetEvent(name, fn?)` | Lets the server's `TriggerClientEvent(name, …)` reach this script |
| `AddEventHandler(name, fn(...))` | |
| `SetControlEnabled(name, enabled)` | Turns a control (see [Controls](#controls)) off or back on. Off, its keys do nothing and its pad button is held back too; it comes back on when the resource stops |
| `SetGamePhoneEnabled(enabled)` | The game's own phone on or off for this resource. Off by default (sandbox); back off when the resource stops. See [controls](controls.md#the-phone) |
| `SetAutoRespawnEnabled(enabled)` | Sessions keep no game saves, so the game never brings a dead player back by itself: AmericanM does, at the spawn point five seconds after death. `false` turns that off for this resource (it handles death itself, with `NetworkResurrectLocalPlayer`); back on when the resource stops |
| `NetworkResurrectLocalPlayer(x, y, z, heading)` | Brings this player back at a place, dead or alive: the character is restored and stands there, facing `heading` (degrees). FiveM's further arguments are accepted and ignored |
<<<<<<< HEAD
| `AddBlipForCoord(x, y, z)`, `AddBlipForEntity(entity)`, `SetBlipCoords(blip, x, y, z)`, `GetBlipCoords(blip)`, `GetBlipFromEntity(entity)`, `GetBlipInfoIdEntityIndex(blip)`, `SetBlipSprite(blip, style)`, `SetBlipColour(blip, colour)`, `SetBlipScale(blip, scale)`, `RemoveBlip(blip)`, `DoesBlipExist(blip)`, `BeginTextCommandSetBlipName`/`AddTextComponentString`/`EndTextCommandSetBlipName(blip)`, `SetBlipAsShortRange(blip, toggle)`, `SetBlipAlpha(blip, alpha)` | Map icons on the pause map and the minimap, drawn by the game. A blip starts as a dot; a style (hash or name) changes the icon, see [SET_BLIP_SPRITE](../natives/HUD/SET_BLIP_SPRITE.md). Colours are numbered as FiveM's common ones ([SET_BLIP_COLOUR](../natives/HUD/SET_BLIP_COLOUR.md)). A blip made for an entity follows it and goes when the entity leaves this client ([ADD_BLIP_FOR_ENTITY](../natives/HUD/ADD_BLIP_FOR_ENTITY.md)). A resource's blips go when it stops. Names ([END_TEXT_COMMAND_SET_BLIP_NAME](../natives/HUD/END_TEXT_COMMAND_SET_BLIP_NAME.md)), short range and alpha are kept but not shown in the game yet. `SetBlipDisplay`, `SetBlipCategory`, `SetBlipHighDetail`, `SetBlipPriority`, `SetBlipFlashes`, `SetBlipRotation`, `SetBlipRoute`, `SetBlipRouteColour` and `ShowHeadingIndicatorOnBlip` are taken and do nothing yet, so ported resources run |
| `SetGameDeathScreenEnabled(enabled)` | The game's own death screen (its big word in the middle) on for this resource. Off by default (sandbox); back off when the resource stops. The red look at death comes back with it too |
=======
| `AddBlipForCoord(x, y, z)`, `AddBlipForEntity(entity)`, `SetBlipCoords(blip, x, y, z)`, `GetBlipCoords(blip)`, `GetBlipFromEntity(entity)`, `GetBlipInfoIdEntityIndex(blip)`, `SetBlipSprite(blip, style)`, `SetBlipColour(blip, colour)`, `SetBlipScale(blip, scale)`, `RemoveBlip(blip)`, `DoesBlipExist(blip)`, `BeginTextCommandSetBlipName`/`AddTextComponentString`/`EndTextCommandSetBlipName(blip)`, `SetBlipAsShortRange(blip, toggle)`, `SetBlipAlpha(blip, alpha)` | Map icons on the pause map and the minimap, drawn by the game. A blip starts as a dot; a style (hash or name) changes the icon, see [SET_BLIP_SPRITE](../natives/HUD/SET_BLIP_SPRITE.md). Colours are numbered as FiveM's common ones ([SET_BLIP_COLOUR](../natives/HUD/SET_BLIP_COLOUR.md)). A blip made for an entity follows it and goes when the entity leaves this client ([ADD_BLIP_FOR_ENTITY](../natives/HUD/ADD_BLIP_FOR_ENTITY.md)). A resource's blips go when it stops. Names ([END_TEXT_COMMAND_SET_BLIP_NAME](../natives/HUD/END_TEXT_COMMAND_SET_BLIP_NAME.md)) are given to the game's blip, as its own natives give them; short range and alpha are kept but not shown in the game yet. `SetBlipDisplay`, `SetBlipCategory`, `SetBlipHighDetail`, `SetBlipPriority`, `SetBlipFlashes`, `SetBlipRotation`, `SetBlipRoute`, `SetBlipRouteColour` and `ShowHeadingIndicatorOnBlip` are taken and do nothing yet, so ported resources run |
| `DisplayHud(toggle)`, `DisplayRadar(toggle)` | The game's HUD (the health and stamina bars and its other parts, not the minimap) and the minimap off (`false`) or back on for this resource. Off while any resource has it off; back on when the resource stops. By default the health and stamina bars stay on screen instead of fading after 10 s, except over the map and menus. See [DISPLAY_HUD](../natives/HUD/DISPLAY_HUD.md), [DISPLAY_RADAR](../natives/HUD/DISPLAY_RADAR.md) |
| `SetGameDeathScreenEnabled(enabled)` | The game's own death screen (its big word in the middle) on for this resource. Off by default (sandbox); back off when the resource stops. The red filter at death is not part of it |
>>>>>>> origin/main
| `IsControlPressed(name)` | Whether a control's keys were held at the last pad reading |
| `GetGameplayCamCoord()`, `GetGameplayCamRot()`, `GetGameplayCamFov()` (and their `GetFinalRenderedCam…` names) | The camera the game drew its last frame with: a `vector3` position, a `vector3` rotation in degrees (pitch, roll, yaw), and the vertical field of view in degrees |
| `World3dToScreen2d(x, y, z)`, `GetScreenCoordFromWorldCoord(x, y, z)` | Where a point (or a `vector3`) shows on screen: `true, x, y` with x and y from 0 to 1 across the window, else `false, -1, -1`. For NUI labels over places and entities |
| `GetAllVehicles()`, `GetAllPeds()`, `GetAllObjects()` | The server's entities in this player's scope (see [Entities and routing buckets](#entities-and-routing-buckets)) |
| `DoesEntityExist(id)`, `GetEntityCoords(id)`, `GetEntityHeading(id)`, `GetEntityModel(id)`, `GetEntityType(id)`, `NetworkGetEntityOwner(id)` | As on the server, from this client's copy: positions are what the owner last sent. Clients cannot create, delete or move entities, or change buckets |
| `PlayerPedId()`, `GetPlayerPed(-1)`, `PlayerId()` | FiveM's names for this player's character and this player (`GetPlayerServerId(PlayerId())` works). `GetPlayerPed(player)` gives another player's character while they are in scope, for `NetworkGetPlayerIndexFromPed(ped)` and `IsPedAPlayer(ped)`; `GetPedSourceOfDeath(PlayerPedId())` says what killed this player (its own ped, the killer's ped, or 0). The entity functions take the ped too: `GetEntityCoords`, `GetEntityHeading` (degrees, 0 north, counter-clockwise), `GetEntitySpeed`, `GetEntityType` (1), `DoesEntityExist`, `IsPedInAnyVehicle(ped, false)`, `IsEntityDead(ped)`, `IsPedDeadOrDying(ped, true)` (both as `IsPlayerDead()`), `GetEntityHealth(ped)` (130 for a fresh character, 0 dead; as `GetPlayerHealth()`), `SetEntityHealth(ped, health)` (0 to 10000, does not revive; as `SetPlayerHealth`) and `SetEntityCoords(ped, x, y, z)` (as `SetPlayerCoords`; other entities cannot be moved from a client) |
| `GetEntityHealth(GetPlayerPed(id))`, `GetPedArmour`, `IsEntityDead`, `IsPedDeadOrDying` on another player's ped | What that player's game last reported, sent on by the server when it changes; 0 and false before it did |
| `GetClockHours()`, `GetClockMinutes()`, `GetClockSeconds()`, `GetClockDayOfMonth()`, `GetClockMonth()` (from 0), `GetClockYear()`, `GetClockDayOfWeek()` (0 is Sunday) | The game clock as players see it, which follows the server's (`time` on the console). `GetPrevWeatherTypeHashName()` / `GetNextWeatherTypeHashName()` give the server's weather as `GetHashKey("RAIN")` would |

```lua
-- client.lua: a speedometer
CreateThread(function()
    while true do
        SendNUIMessage({ speed = GetPlayerSpeed() * 3.6, show = IsPlayerInVehicle() })
        Wait(100)
    end
end)
```

A page that talks back:

```lua
-- client.lua
RegisterCommand("note", function() SetNuiFocus(true, true) end)
RegisterNUICallback("close", function(data, cb)
    SetNuiFocus(false, false)
    print("note: " .. tostring(data.text))
    cb({ ok = true })
end)
```

```js
// html/index.html
fetch(`https://${GetParentResourceName()}/close`, {
  method: "POST",
  body: JSON.stringify({ text: input.value }),
}).then((r) => r.json()).then((reply) => console.log(reply.ok));
```

The repository ships small resources to start from, written for
AmericanM: `examples/resources/spawn` sends each player to one of the
points in the `spawn_points` ConVar (`"x,y,z; x,y,z"`) and in started map
resources' `spawnpoint` metadata (`examples/resources/map-start`), in turn, when
they join, and on `TriggerEvent("spawn:respawn", player)` or the
restricted `respawn` command; `examples/resources/freeroam` is the default
game type (it sets `SetGameType("Freeroam")` and the running map's
`map_name` metadata as the map name); `examples/resources/baseevents` sends
`baseevents:enteredVehicle` and `baseevents:leftVehicle` (with the seat),
and a second after the player dies `baseevents:onPlayerKilled(killerId,
{ killerinveh, deathCoords })` when another player killed them, else
`baseevents:onPlayerDied(-1, { x, y, z })`, and always
`baseevents:onPlayerWasted({ x, y, z })`, to the server and this client's
resources; `examples/resources/chat` is a text chat (`T` to type,
`Enter` to send, lines starting with `/` run commands) built on
`SetNuiFocus`, `RegisterNUICallback` and `RegisterKeyMapping`;
`examples/resources/scoreboard` lists everyone on the server while `Home`
is held (a `+scoreboard`/`-scoreboard` key mapping), marking the players
nearby.

### Loading screen

A client page named `loadscreen` in `[client]` (and listed in `files`)
replaces the built-in loading screen for everyone joining the server. It
shows from the moment the client has the server's resources until the
player stands at their spawn point, then fades out. With
`loadscreen_manual_shutdown = true` it stays up after that until a client
script calls `ShutdownLoadingScreenNui()` (at most two minutes more), so
a server can finish its own setup first.

The page gets the client's progress as `message` events:

```js
window.addEventListener("message", (e) => {
  if (e.data.type !== "americanm:loading") return; // or a script's message
  // e.data.steps: [{ stage, text, t }]  stage: "game", "pipelines",
  //   "session", "server", "resources", "world", "spawn", …; t in seconds
  // e.data.server: the server's name; e.data.done: the page closes soon
});
```

`examples/resources/loadscreen` shows the server name, a progress bar and
tips sent with `SendLoadingScreenMessage`, and shuts down on
`playerSpawned`.

### Controls

AmericanM reads the keyboard itself and gives every key a meaning by
situation (on foot, driving, flying, as a passenger, in menus), with GTA
V's PC layout as the default: `Space` jumps, `Shift` sprints, `E` is the
context action on foot and the horn when driving. The mouse (camera, fire,
aim) is the translation layer's and is not a control here. Every control,
its default keys and its pad button are listed in [controls](controls.md);
players change keys in `keybinds.txt` in the AmericanM folder.

The game's phone (`phone`, `phone_select`, `phone_back`) is off by default;
`SetGamePhoneEnabled(true)` turns it on for as long as the resource runs.

| Situation | Controls (default keys) |
|---|---|
| On foot | `move_forward` W, `move_back` S, `move_left` A, `move_right` D, `sprint` Shift, `jump` Space, `reload` R, `cover` Q, `crouch` Ctrl, `interact` E |
| Driving | `accelerate` W, `brake` S, `steer_left` A, `steer_right` D, `handbrake` Space, `horn` E, `lean_forward` Shift, `lean_back` Ctrl, `vehicle_aim` (none) |
| Flying | `throttle_up` W, `throttle_down` S, `yaw_left` A, `yaw_right` D, `pitch_down` Num8, `pitch_up` Num5, `roll_left` Num4, `roll_right` Num6 |
| Playing | `enter_vehicle` F, `look_behind` C, `weapon_wheel` Tab, `phone` Up, `phone_select` Enter, `phone_back` Backspace (the three off by default), `dpad_down` Down or Z, `dpad_left` Left, `dpad_right` Right, `pause` Esc or P, `map` M |
| Menus | `menu_accept` Enter, `menu_back` Backspace or Esc, `menu_up`/`menu_down`/`menu_left`/`menu_right` arrows or WASD, `menu_tab_left` Q, `menu_tab_right` E, `menu_option` Space |
| Anywhere | `push_to_talk` N (voice chat: read by AmericanM, not the game; works in menus too), `voice_range` F5 (Whisper, Normal, Shouting) |

On the pause map the mouse works as on a PC: drag with the left button to
move the map, turn the wheel to zoom, click (left without dragging, or
right) to put a waypoint where you clicked (clicking a waypoint again takes
it away), and the middle button centres the map on you. The map is the
game's own pad-driven screen, so the mouse is turned into its stick,
triggers and buttons; a click moves the map until the point is under the
reticle, then places the waypoint there.

```lua
-- No horn on this server, from the keyboard or a pad.
SetControlEnabled("horn", false)
```

### Voice chat

Players near each other hear each other: push-to-talk (`push_to_talk`, N
by default) sends the microphone; the server relays it to the players in
range, in the same routing bucket, and each hears it quieter with distance.
How it works, the settings and the privacy rules are in
[voice.md](voice.md). FiveM's names work where they mean the same:

| Function | Notes |
|---|---|
| `NetworkSetTalkerProximity(metres)` | How far this player is heard (default 15 m; 0 = the server's maximum). Also `MumbleSetTalkerProximity`, `MumbleSetAudioInputDistance` |
| `NetworkGetTalkerProximity()` | Also `MumbleGetTalkerProximity`, `MumbleGetAudioInputDistance` |
| `NetworkIsPlayerTalking(player)` | `PlayerId()` while this player transmits; others while their voice arrives. Also `MumbleIsPlayerTalking` |
| `NetworkSetVoiceActive(bool)` | Voice off or on for this player |
| `MumbleIsConnected()` | Voice runs (devices open, not turned off). Also `NetworkIsVoiceActive` |
| `MumbleSetVolumeOverride(player, volume)` | 0-1 instead of the distance's volume; negative gives it back. Also `MumbleSetVolumeOverrideByServerId` |

Server ConVars: `voice_enabled` (`false` turns voice off; set it with
`setr` so clients stop sending too) and `voice_maxRange` (metres, default
100: the farthest any player is heard, whatever its script asks).

```lua
-- Heard less far from inside a vehicle.
CreateThread(function()
    while true do
        NetworkSetTalkerProximity(IsPlayerInVehicle() and 8.0 or 15.0)
        Wait(500)
    end
end)
```

### Settings tabs

A resource adds tabs of its own to the game's settings screen, after
AmericanM's Voice and Controls tabs: sections of switches, lists, sliders
and buttons, drawn and edited as the game's own rows. What the player picks
is saved for the server they are on (`server-settings\<server>.txt` in the
AmericanM folder) and comes back the next time the resource adds the tab,
so `GetSettingsValue` right after `AddSettingsTab` already reads it. A
stopped resource's tabs go. The screen builds its tab bar when it opens, so
a tab added while it is open shows the next time it opens.

| Function | Notes |
|---|---|
| `AddSettingsTab(id, label, sections)` | A new tab, or one in place of the resource's tab with this `id` (1-32 of `A-Z a-z 0-9 _ -`). At most 4 tabs a resource, 8 sections a tab, 32 rows a section |
| `RemoveSettingsTab(id)` | |
| `GetSettingsValue(tab, row)` | A switch's `true`/`false`, a list's option number (from 1), a slider's number; nil for a button or an unknown row |
| `SetSettingsValue(tab, row, value)` | The resource's own change, shown at once (a list takes an option's number or its text). Not heard as `americanm:settingChanged`, and not saved: the saved values are the player's picks |

A section is `{ title = "...", rows = { ... } }`; a row is a table with
`id` (unique in the tab), `type`, `label`, an optional `description` (shown
while the player is on the row) and:

| `type` | Also | `value` |
|---|---|---|
| `switch` | `off`, `on`: the words shown (the game language's Off and On if left out) | `true` or `false` (default `false`) |
| `list` | `options`: 1-16 texts | An option's number from 1, or its text (default 1) |
| `slider` | `min` (default 0), `max`: whole numbers from 0 to 1000 | A number from `min` to `max` (default `min`) |
| `button` | | none: the player picks it |

The player's change comes as the client event
`americanm:settingChanged(tab, row, value)`, with the value as
`GetSettingsValue` gives it (`true` for a picked button):

```lua
AddSettingsTab("hud", "HUD", {
    { title = "Speedometer", rows = {
        { id = "show", type = "switch", label = "Show", value = true },
        { id = "units", type = "list", label = "Units", options = { "km/h", "mph" } },
        { id = "size", type = "slider", label = "Size", min = 1, max = 10, value = 5,
          description = "How big the speedometer is drawn." },
        { id = "reset", type = "button", label = "Reset position" },
    } },
})

AddEventHandler("americanm:settingChanged", function(tab, row, value)
    if tab ~= "hud" then return end
    if row == "reset" then
        SendNUIMessage({ reset = true })
    else
        SendNUIMessage({ [row] = value })
    end
end)
```

## Events

Built-in server events:

| Event | Notes |
|---|---|
| `playerConnecting(name, setKickReason, deferrals)` | A player asks to join; `source` is the id they will get. `GetPlayerName(source)` and `GetPlayerIdentifier(source)` work, but they are not in `GetPlayers()` yet. See [Joining](#joining) |
| `playerJoining` | `source` is the new player |
| `playerDropped(reason)` | `source` is the player who left |
| `chatMessage(name, text)` | |
| `onResourceStarting(name)` | Before a resource starts (it is not running yet, so it does not hear its own). `CancelEvent()` in a handler keeps it from starting |
| `onResourceStart(name)`, `onResourceStop(name)` | |
| `onServerResourceStart(name)`, `onServerResourceStop(name)` | Right after `onResourceStart` and `onResourceStop`, with the same name |
| `entityCreated(id)`, `entityRemoved(id)` | A networked entity was made or deleted (or orphaned and deleted) |
| `entityOwnerChanged(id, owner, previous)` | An entity got a new owner; `owner` is nil when it was orphaned and kept, `previous` nil when it had none. Not for deleted entities (`entityRemoved` covers them) |
| `playerEnteredScope(data)`, `playerLeftScope(data)` | `data.player` came into (or left) the scope of `data["for"]` (see [Entities and routing buckets](#entities-and-routing-buckets)); both are ids as strings, as in FiveM. A player who disconnects leaves no `playerLeftScope`; `playerDropped` covers it |

### Joining

`playerConnecting` lets resources refuse players or hold their join, as
FiveM's deferrals do (whitelists, queues, checks against a database):

```lua
AddEventHandler("playerConnecting", function(name, setKickReason, deferrals)
    local player = source
    if name:find("admin") then
        setKickReason("that name is reserved")
        CancelEvent()                          -- refused, with that reason
        return
    end
    deferrals.defer()                          -- hold the join
    deferrals.update("Checking the whitelist...")  -- shown while they wait
    SetTimeout(1000, function()
        if IsWhitelisted(GetPlayerIdentifier(player)) then
            deferrals.done()                   -- let them in
        else
            deferrals.done("whitelist only")   -- refused, with this reason
        end
    end)
end)
```

- `CancelEvent()` refuses the player, with the reason from `setKickReason`
  or "Connection refused". It only works in `playerConnecting`.
- `deferrals.defer()` holds the join until `deferrals.done()`; every
  handler that deferred must call it (or `done(reason)` to refuse). Joins
  nobody held go through when the handlers return.
- `deferrals.update(text)` shows `text` on the joining player's loading
  screen.
- A held join that hasn't ended after 10 minutes is refused. A player who
  disconnects while held is forgotten.
- `deferrals.presentCard` and `handover` are not available.

Built-in client events:

| Event | Notes |
|---|---|
| `americanm:gameRespawned({ x, y, z })` | The player died (or fell out of the world) and was brought back at the place given here: by the automatic respawn (at the spawn point), a resource's `NetworkResurrectLocalPlayer`, or the game itself. The screen fades back in 1.5 s later; a resource that moves the player meanwhile keeps it black until they stand at the new spot |
| `chatMessage(author, color, text)` | A chat line: a player's (from the `americanm` console's chat), or the server's `SendChatMessage` with an empty `author`; `color` is `{ 255, 255, 255 }`. Server resources can send the same with `TriggerClientEvent("chatMessage", …)` once the client calls `RegisterNetEvent("chatMessage")` |

Events of the example `spawn` resource: on the client `playerSpawned({ x, y, z })` once the player stands at the spawn point, as in FiveM (or, if the game keeps them still at a place of its own within 12 m for 10 s, there; after 70 s wherever they are); on the server `spawn:playerSpawned(player, x, y, z)`. It sends the player back to a spawn point on `americanm:gameRespawned`.

## JavaScript

Scripts can also be JavaScript, on both sides: list `.js` files under
`[server]` or `[client]` next to or instead of Lua ones. They run in QuickJS, one context per
resource. Every function on this page is a JavaScript global of the same
name (`GetPlayerName`, `TriggerClientEvent`, `GetConvar`...), and FiveM's
JavaScript names work too:

```js
// resources/hello/server.js
onNet("hello:ping", (text) => {
    const player = source;
    setTimeout(() => emitNet("hello:pong", player, `${text}!`), 100);
});
exports("greet", (name) => `hi ${name}`);
const money = exports.bank.balance(1);   // another resource's export
console.log(GetPlayerName(1));
```

| JavaScript | Same as |
|---|---|
| `on(name, fn)`, `addEventListener` | `AddEventHandler` |
| `onNet(name, fn)`, `addNetEventListener` | `RegisterNetEvent` + `AddEventHandler` |
| `emit(name, ...args)` | `TriggerEvent` |
| `emitNet(name, target, ...args)` on the server | `TriggerClientEvent` |
| `emitNet(name, ...args)` in the game | `TriggerServerEvent` |
| `setTimeout`, `setInterval`, `setImmediate`, `setTick` and their `clear...` | `SetTimeout` / `ClearTimeout` |
| `exports("name", fn)`, `exports.res.name(...)` | `exports` |
| `source` | `source` |
| `console.log` | `print` |

A vector a function gives is an array (`const [x, y, z] =
GetEntityCoords(ped)`), as in FiveM. Promises and `async` functions work. Each entry into JavaScript (a
script, an event, a timer) may run for 250 ms, and a resource's
JavaScript may use 64 MiB. A JavaScript resource also has the Lua
resource's own limits, because the calls go through it.

Not yet: `removeEventListener`, and Node.js modules (`require`, `fs`).

## Values

These cross events and live in state bags:
- nil, booleans, integers, floats and strings;
- tables: lists (keys exactly 1..n) or maps, nested at most 16 levels.

A vector is sent as a map with `x`, `y`, `z` (and `w`); it arrives as a
plain table (`vector3(t.x, t.y, t.z)` makes it a vector again).

Functions can't be sent.

## Not available yet

Most things that act on the game world from a client script, such as
spawning a car only for this player, teleporting other players, setting
the weather from a script, or playing animations. (Cars and peds a
server script makes do show in the game: see
[Entities and routing buckets](#entities-and-routing-buckets).) The game's own
gameplay systems are switched off in the sandbox. Functions for these
arrive as the matching game functions are found and tested, never as
stubs.
