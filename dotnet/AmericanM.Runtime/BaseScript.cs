using System.Numerics;

namespace AmericanM;

/// <summary>
/// A server script: every non-abstract class deriving from it in a
/// resource's assembly is made once when the resource starts.
/// </summary>
/// <example>
/// <code>
/// public class Hello : BaseScript
/// {
///     public Hello()
///     {
///         EventHandlers["playerJoining"] += new Action(() =&gt;
///             Debug.WriteLine($"{API.GetPlayerName(Source)} joined"));
///         Tick += async () =&gt; await Delay(1000);
///     }
/// }
/// </code>
/// </example>
public abstract class BaseScript
{
    Resource? resource;

    /// <summary>Handlers by event name: <c>EventHandlers["name"] += new Action&lt;string&gt;(...)</c>.</summary>
    protected EventHandlerDictionary EventHandlers { get; }

    /// <summary>This resource's exports (<c>Exports.Add</c>) and other resources' (<c>Exports["bank"].pay(...)</c>).</summary>
    protected ExportDictionary Exports { get; } = new();

    /// <summary>Runs every server tick; one that returns an unfinished task is not run again until it finishes.</summary>
    protected event Func<Task>? Tick;

    readonly HashSet<Func<Task>> running = new();

    protected BaseScript()
    {
        EventHandlers = new EventHandlerDictionary();
    }

    internal void Attach(Resource r)
    {
        resource = r;
        EventHandlers.Attach(r);
    }

    internal void RunTicks()
    {
        if (Tick == null)
        {
            return;
        }
        foreach (var d in Tick.GetInvocationList().Cast<Func<Task>>())
        {
            if (running.Contains(d))
            {
                continue;
            }
            Task task;
            try
            {
                task = d();
            }
            catch (Exception e)
            {
                Debug.WriteLine($"tick: {e.GetType().Name}: {e.Message}");
                continue;
            }
            if (!task.IsCompleted)
            {
                running.Add(d);
                task.ContinueWith(t =>
                {
                    running.Remove(d);
                    if (t.Exception is { } ex)
                    {
                        Debug.WriteLine($"tick: {ex.InnerException?.Message ?? ex.Message}");
                    }
                }, TaskScheduler.FromCurrentSynchronizationContext());
            }
            else if (task.Exception is { } ex)
            {
                Debug.WriteLine($"tick: {ex.InnerException?.Message ?? ex.Message}");
            }
        }
    }

    /// <summary>A task that ends after <paramref name="ms"/> milliseconds (at a server tick).</summary>
    public static Task Delay(int ms) => Resource.Current.Scheduler.Delay(ms);

    /// <summary>The player who sent the net event being handled (as Lua's <c>source</c>), or 0.</summary>
    public static int Source => Resource.Current.Source is { } s ? Convert.ToInt32(s) : 0;

    /// <summary>To this resource's and other resources' handlers on the server.</summary>
    public static void TriggerEvent(string name, params object?[] args) =>
        Natives.Call("TriggerEvent", Prepend(name, args));

    /// <summary>To one player's client scripts (-1: everyone).</summary>
    public static void TriggerClientEvent(string name, int player, params object?[] args) =>
        Natives.Call("TriggerClientEvent", Prepend(name, Prepend(player, args)));

    /// <summary>Lets clients send this event (as Lua's <c>RegisterNetEvent</c>).</summary>
    public static void RegisterNetEvent(string name) => Natives.Call("RegisterNetEvent", name);

    /// <summary>A console and chat command: the handler gets the player (0: console), the arguments and the raw line.</summary>
    public static void RegisterCommand(string name, Action<int, List<object?>, string> handler, bool restricted = false) =>
        Natives.Call("RegisterCommand", name, handler, restricted);

    static object?[] Prepend(object? first, object?[] rest)
    {
        var all = new object?[rest.Length + 1];
        all[0] = first;
        rest.CopyTo(all, 1);
        return all;
    }
}

/// <summary>Exports: functions resources offer each other, as Lua's <c>exports</c>.</summary>
public sealed class ExportDictionary
{
    /// <summary>Offers <paramref name="fn"/> to other resources as <paramref name="name"/>.</summary>
    public void Add(string name, Delegate fn) => Natives.Call("exports", name, fn);

    /// <summary>Another resource's exports.</summary>
    public ResourceExports this[string resource] => new(resource);
}

/// <summary>
/// One resource's exports: <c>Call&lt;T&gt;("name", ...)</c>, or <c>dynamic</c> member
/// calls (<c>Exports["bank"].pay(...)</c>) that give the first result.
/// </summary>
public sealed class ResourceExports : System.Dynamic.DynamicObject
{
    readonly string resource;

    internal ResourceExports(string resource) => this.resource = resource;

    /// <summary>Every result of the export.</summary>
    public List<object?> Invoke(string name, params object?[] args) => Natives.Invoke(Path(name), args);

    /// <summary>The export's first result as a <typeparamref name="T"/>.</summary>
    public T? Call<T>(string name, params object?[] args) => Natives.Call<T>(Path(name), args);

    public override bool TryInvokeMember(System.Dynamic.InvokeMemberBinder binder, object?[]? args, out object? result)
    {
        var all = Invoke(binder.Name, args ?? Array.Empty<object?>());
        result = all.Count > 0 ? all[0] : null;
        return true;
    }

    // A path the bridge follows: exports[resource][name].
    string Path(string name) => $"exports\0{resource}\0{name}";
}

/// <summary>A script's event handlers by name.</summary>
public sealed class EventHandlerDictionary
{
    readonly Dictionary<string, EventHandlerEntry> entries = new();
    Resource? resource;

    internal void Attach(Resource r)
    {
        resource = r;
        foreach (var e in entries.Values)
        {
            e.Register(r);
        }
    }

    public EventHandlerEntry this[string name]
    {
        get
        {
            if (!entries.TryGetValue(name, out var e))
            {
                e = new EventHandlerEntry(name);
                entries[name] = e;
                if (resource != null)
                {
                    e.Register(resource);
                }
            }
            return e;
        }
        // `EventHandlers["x"] += d` assigns back what the getter gave.
        set { }
    }
}

/// <summary>The handlers of one event.</summary>
public sealed class EventHandlerEntry
{
    readonly string name;
    readonly List<Delegate> handlers = new();
    bool registered;

    internal EventHandlerEntry(string name) => this.name = name;

    public static EventHandlerEntry operator +(EventHandlerEntry e, Delegate d)
    {
        e.handlers.Add(d);
        return e;
    }

    public static EventHandlerEntry operator -(EventHandlerEntry e, Delegate d)
    {
        e.handlers.Remove(d);
        return e;
    }

    internal void Register(Resource r)
    {
        if (registered)
        {
            return;
        }
        registered = true;
        Func<object?[], object?> run = Run;
        Host.Invoke(r, "AddEventHandler", new object?[] { name, run });
    }

    object? Run(params object?[] args)
    {
        var list = args.ToList();
        foreach (var h in handlers.ToArray())
        {
            try
            {
                var result = Codec.Call(h, list);
                if (result is Task { IsFaulted: true } t)
                {
                    Debug.WriteLine($"{name}: {t.Exception?.InnerException?.Message}");
                }
            }
            catch (Exception e)
            {
                var inner = e is System.Reflection.TargetInvocationException { InnerException: { } i } ? i : e;
                Debug.WriteLine($"{name}: {inner.GetType().Name}: {inner.Message}");
            }
        }
        return null;
    }
}

/// <summary>Any function of the server's script API, by its Lua name.</summary>
public static class Natives
{
    /// <summary>Calls it; its results.</summary>
    public static List<object?> Invoke(string name, params object?[] args) =>
        Host.Invoke(Resource.Current, name, args);

    /// <summary>Calls it for what it does.</summary>
    public static void Call(string name, params object?[] args) => Invoke(name, args);

    /// <summary>Calls it; its first result as <typeparamref name="T"/>.</summary>
    public static T? Call<T>(string name, params object?[] args)
    {
        var results = Invoke(name, args);
        return (T?)Codec.To(results.Count > 0 ? results[0] : null, typeof(T));
    }
}

/// <summary>Common server functions with C# types; the rest through <see cref="Natives"/>.</summary>
public static class API
{
    public static string GetCurrentResourceName() => Natives.Call<string>("GetCurrentResourceName") ?? "";
    public static string GetPlayerName(int player) => Natives.Call<string>("GetPlayerName", player) ?? "";
    public static List<int> GetPlayers() =>
        Natives.Call<List<string>>("GetPlayers")?.Select(int.Parse).ToList() ?? new List<int>();
    public static void DropPlayer(int player, string reason) => Natives.Call("DropPlayer", player, reason);
    public static string GetConvar(string name, string fallback) => Natives.Call<string>("GetConvar", name, fallback) ?? fallback;
    public static int CreateVehicle(string model, Vector3 at, float heading) =>
        Natives.Call<int>("CreateVehicle", model, at.X, at.Y, at.Z, heading);
    public static bool DeleteEntity(int entity) => Natives.Call<bool>("DeleteEntity", entity);
    public static bool DoesEntityExist(int entity) => Natives.Call<bool>("DoesEntityExist", entity);
    public static Vector3 GetEntityCoords(int entity) => Natives.Call<Vector3>("GetEntityCoords", entity);
}

/// <summary>The server's log.</summary>
public static class Debug
{
    public static void WriteLine(string text) => Natives.Call("print", text);
    public static void WriteLine(string format, params object?[] args) => WriteLine(string.Format(format, args));
}
