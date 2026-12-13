# Default resources and FiveM-style API names

How FiveM boots a playable server, and what AmericanM needs so a fresh server
does the same in the sandbox. Sources read: `citizenfx/cfx-server-data`
(archived) and `citizenfx/natives`. Neither repository has a licence, and the
mapmanager manifest asks that it not be recreated, so nothing is copied from
them. AmericanM ships its own resources, written from scratch, that fill the
same roles.

## What the FiveM defaults do

A FiveM server starts its game logic only through resources. The engine does
not spawn anyone. A stock `server.cfg` ensures these:

| Resource | Role | Without it |
| --- | --- | --- |
| mapmanager | Tracks which resource is the current *map* and which is the *gametype*; runs `map` files as small Lua directive scripts (spawn points, vehicle generators). Fires `onClientMapStart`, `onClientGameTypeStart`, and their `Stop` events. | No map or gametype events, so nothing below runs. |
| spawnmanager | Keeps spawn points, spawns the local player (model, position, unfreeze, give control, fade in). Exports `addSpawnPoint`, `removeSpawnPoint`, `loadSpawns`, `setAutoSpawn`, `setAutoSpawnCallback`, `spawnPlayer`, `forceRespawn`. Fires `playerSpawned`. | The player stays frozen at the loading point. |
| basic-gamemode | A gametype. On `onClientMapStart` it turns on auto-spawn and forces a respawn. | Nobody asks spawnmanager to spawn. |
| a map (for example fivem-map-skater) | Declares spawn points. | spawnmanager has nowhere to put the player. |
| sessionmanager, hardcap | Session host and a player limit. These moved into the FiveM repo. | Joining misbehaves or the server is unlimited. |
| chat | Chat box and commands. Also moved. | No chat. |
| baseevents | Watches the local player each tick and raises `baseevents:enteringVehicle`, `enteredVehicle`, `enteringAborted`, `leftVehicle`, `onPlayerDied`, `onPlayerKilled`, `onPlayerWasted` on the server. | Server scripts cannot react to those. |
| runcode, playernames, player-data, money examples, example-loadscreen | Optional examples. | Nothing essential. |

The chain is: the map starts, mapmanager fires the map event, the gametype asks
spawnmanager to spawn, and spawnmanager calls the natives that place the player.

## What this means for AmericanM

The sandbox is the same shape. The story does not run, so nothing places the
player until a resource does. AmericanM therefore needs its own default set:

1. **`spawn`** (spawnmanager role): spawn points, auto-spawn, `spawnPlayer`,
   `forceRespawn`, the `playerSpawned` event. This needs natives we do not have
   yet: set position, freeze, give control, fade. It is blocked on M2 (#1).
2. **`map`** (mapmanager role): one current map resource, spawn points declared
   in the resource's own `resource.toml` instead of a Lua directive file.
   Simpler than mapmanager: no gametype switching until someone needs it.
3. **`freeroam`** (basic-gamemode role), in `examples/resources/freeroam`.
   `spawn` already spawns players at join and after a death, so free roam
   needs no rules of its own; it names the game type ("Freeroam") and the
   running map (`map_name` metadata of the first started resource with
   spawn points) with `SetGameType`/`SetMapName`, for server lists.
4. **`baseevents`**: can be built now on the client script runtime, because the
   client already reads seat and position. It sends `onPlayerDied` and
   `onPlayerWasted` when the player dies (the client reads a dead flag), and
   `onPlayerKilled` instead of `onPlayerDied` when another player killed them
   (from what last hurt the character, see `GetPedSourceOfDeath`), with what
   killed them (`GetPedCauseOfDeath`, 0 until the game test finds it).
5. **`chat`**: belongs with the F8 console work (#3).

The server should warn, not refuse, when `spawn` or `freeroam` is missing,
because a server that runs only scripts without players is still valid.

## API names

Scripts written for FiveM use the GTA V native names in PascalCase
(`PlayerPedId`, `GetEntityCoords`, `IsPedInAnyVehicle`). The natives repository
lists about 6,000 of them by namespace (ENTITY 185, PED 612, PLAYER 248,
VEHICLE 751, ...), each with a 64-bit hash and a signature.

AmericanM cannot implement those natives by hash. GTA VI is a different
build with different hashes and, in many cases, different behaviour. What it
can do is use the **same names where the meaning is the same**, so FiveM
script authors can read AmericanM scripts. Rules:

- A name is used only when AmericanM implements that meaning. No stubs that
  return fake values.
- Where FiveM passes a ped or vehicle handle, AmericanM accepts the handle its
  own functions return, not a game handle.
- Names AmericanM adds that FiveM lacks keep the same style.

First set, mapped to what the client already reads:

| FiveM name | AmericanM today | Status |
| --- | --- | --- |
| `PlayerId()` | – | add: local player index, always 0 for now |
| `PlayerPedId()` | – | add: a handle for the local player |
| `GetEntityCoords(ped)` | `GetPlayerCoords()` | add as an alias for the local player |
| `GetEntityHeading(ped)` | `GetPlayerHeading()` | add; FiveM uses degrees |
| `GetEntitySpeed(ent)` | `GetPlayerSpeed()` | add |
| `IsPedInAnyVehicle(ped, atGetIn)` | `IsPlayerInVehicle()` | add |
| `GetVehiclePedIsIn(ped, lastVehicle)` | – | add once vehicles have handles |
| `IsPauseMenuActive()` | same | already matches |
| `GetGameTimer()` | same | already matches |
| `GetPlayerServerId(player)` | `GetPlayerServerId()` | take the argument |
| `SendNUIMessage(table)` | same | already matches |
| `TriggerServerEvent`, `RegisterNetEvent`, `AddEventHandler`, `CreateThread`, `Wait` | same | already match |

Spawning names (`SetEntityCoords`, `FreezeEntityPosition`,
`SetPlayerControl`, `NetworkResurrectLocalPlayer`, `DoScreenFadeIn`) come with
M2, when there is a verified way to do each.
