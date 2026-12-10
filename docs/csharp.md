# C# resources (server)

Server scripts can be C#. A resource lists its compiled assembly as a
server script, and the server runs it on .NET 8 or newer. The scripts reach
the same functions, events and exports as Lua, through the resource's Lua
API (as JavaScript does).

C# has no sandbox: an assembly can do whatever the server process can
(files, network, other processes). Only run C# resources you trust. Client
scripts cannot be C#.

## What the server needs

- The .NET 8 runtime (or newer). The server finds it under `DOTNET_ROOT`,
  else where .NET installs itself.
- `AmericanM.Runtime.dll` and its `.runtimeconfig.json` in `dotnet/` next
  to `americanm-server`, or in the folder `AMERICANM_DOTNET_DIR` names.
  Build it from the repository with
  `dotnet build dotnet/AmericanM.Runtime -c Release -o <server>/dotnet`.

Without them, starting a C# resource fails with the reason; Lua and
JavaScript resources are not affected.

## A resource

The quickest start is a template: `americanm-server --new-resource mine --lang cs`
writes `resources/mine` with a C# project in `src/` (its server half) and a
Lua client script. `dotnet build resources/mine/src` builds `bin/mine.dll`,
which `resource.toml` names. The project expects the runtime in `dotnet/`
next to the resources folder; pass `-p:AmericanMRuntime=<path to
AmericanM.Runtime.dll>` if it is elsewhere.

By hand, a resource looks like this:

```
resources/greeter/
  resource.toml
  bin/Greeter.dll
```

```toml
# resource.toml
version = "1.0.0"
[server]
scripts = ["bin/Greeter.dll"]
```

The project references `AmericanM.Runtime.dll` without copying it:

```xml
<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
    <ImplicitUsings>enable</ImplicitUsings>
  </PropertyGroup>
  <ItemGroup>
    <Reference Include="AmericanM.Runtime">
      <HintPath>path/to/server/dotnet/AmericanM.Runtime.dll</HintPath>
      <Private>false</Private>
    </Reference>
  </ItemGroup>
</Project>
```

```csharp
using System.Numerics;
using AmericanM;

public class Greeter : BaseScript
{
    public Greeter()
    {
        EventHandlers["playerJoining"] += new Action(() =>
            TriggerClientEvent("chat:message", -1, $"{API.GetPlayerName(Source)} joined"));

        RegisterNetEvent("greeter:where");
        EventHandlers["greeter:where"] += new Action<Vector3>(at =>
            Debug.WriteLine($"player {Source} is at {at}"));

        RegisterCommand("cars", (player, args, raw) =>
            Debug.WriteLine($"{Natives.Call<List<object>>("GetAllVehicles")?.Count} cars"));

        Tick += async () =>
        {
            await Delay(60_000);
            TriggerClientEvent("chat:message", -1, "a minute passed");
        };
    }
}
```

Every non-abstract class deriving from `BaseScript` in the assembly is made
once when the resource starts. A resource may list several assemblies.

## The API

| C# | Notes |
|---|---|
| `EventHandlers["name"] += new Action<...>(...)` | Handles an event; arguments are converted to the delegate's parameter types (numbers, strings, `bool`, `Vector2/3/4`, `List<T>`, arrays, `object`, `Dictionary<string, object?>` for maps). Like Lua, clients reach a handler only after `RegisterNetEvent(name)` |
| `Source` | The player who sent the net event being handled (Lua's `source`), else 0 |
| `Tick += async () => { ... }` | Runs every server tick; one whose task has not finished is not started again |
| `await Delay(ms)` | Continues at a server tick at least `ms` later |
| `TriggerEvent(name, ...)`, `TriggerClientEvent(name, player, ...)` | As in Lua; player -1 is everyone |
| `RegisterNetEvent(name)`, `RegisterCommand(name, (player, args, raw) => ...)` | As in Lua |
| `API.GetPlayerName`, `GetPlayers`, `DropPlayer`, `GetConvar`, `CreateVehicle`, `DeleteEntity`, `DoesEntityExist`, `GetEntityCoords`, `GetCurrentResourceName` | Typed helpers |
| `Natives.Call<T>(name, ...)`, `Natives.Call(name, ...)`, `Natives.Invoke(name, ...)` | Any function of the [server API](scripting-api.md#server-functions) by its Lua name; `Invoke` gives all results |
| `Exports.Add(name, delegate)` | Offers a function to other resources (Lua `exports.res:name(...)`, JavaScript, C#) |
| `Exports["res"].Call<T>(name, ...)`, `Exports["res"].Invoke(name, ...)`, `((dynamic)Exports["res"]).name(...)` | Calls another resource's export; `Invoke` gives all results, a `dynamic` call the first |
| `LuaFunction` | A Lua function handed to C# (an export, a callback): `f.Invoke<T>(...)` |
| `await MySQL.Query(sql, parameters)`, `Single`, `Scalar`, `Scalar<T>`, `Insert`, `Update`, `Transaction`, `Ready` | The server's database ([Database (MySQL)](scripting-api.md#database-mysql)). Rows are `Dictionary<string, object?>`; parameters a list for `?` or a dictionary for `@name`; a failed query throws `MySqlException` |
| `Debug.WriteLine(text)` | To the server log, as `print` |

Values cross as copies. Vectors cross as `System.Numerics` vectors. A
delegate passed to a function (as `RegisterCommand` does) is called back
on the server's thread.

Everything runs on the server's simulation thread. Code that leaves it
(`Task.Run`, threads, timers of its own) must not call the API from there;
`await` inside handlers and ticks comes back to the server's thread.
Numbers are formatted the same on every server (invariant culture).

When the resource stops, its scripts and assembly are unloaded.
