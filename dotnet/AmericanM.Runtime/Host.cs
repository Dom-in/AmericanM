using System.Reflection;
using System.Runtime.InteropServices;
using System.Runtime.Loader;
using System.Text;

namespace AmericanM;

/// <summary>
/// The entry points americanm-server calls (through hostfxr), and the
/// calls back into it. Every call happens on the server's simulation
/// thread, one at a time.
/// </summary>
/// <remarks>
/// Values cross as UTF-8 JSON. Besides plain JSON, <c>{"__fn": id}</c> is a
/// C# delegate handed to the server, <c>{"__luafn": ref}</c> a function of
/// the resource's Lua side, and <c>{"__vec": [x, y, z]}</c> a vector.
/// Buffers the server returns are given back with its free function;
/// buffers returned to it are freed with <see cref="Free"/>.
/// </remarks>
public static unsafe class Host
{
    // invoke(resource, name, nameLen, json, jsonLen, out json, out len) -> 0 or error
    static delegate* unmanaged<ulong, byte*, int, byte*, int, byte**, int*, int> invoke;
    // call_ref(resource, ref, json, jsonLen, out json, out len) -> 0 or error
    static delegate* unmanaged<ulong, long, byte*, int, byte**, int*, int> callRef;
    // free(buffer, len)
    static delegate* unmanaged<byte*, int, void> freeNative;

    static readonly Dictionary<ulong, Resource> Resources = new();

    [UnmanagedCallersOnly]
    public static int Boot(IntPtr invokeFn, IntPtr callRefFn, IntPtr freeFn)
    {
        invoke = (delegate* unmanaged<ulong, byte*, int, byte*, int, byte**, int*, int>)invokeFn;
        callRef = (delegate* unmanaged<ulong, long, byte*, int, byte**, int*, int>)callRefFn;
        freeNative = (delegate* unmanaged<byte*, int, void>)freeFn;
        // Numbers and dates read and write the same on every server.
        System.Globalization.CultureInfo.DefaultThreadCurrentCulture = System.Globalization.CultureInfo.InvariantCulture;
        System.Globalization.CultureInfo.CurrentCulture = System.Globalization.CultureInfo.InvariantCulture;
        return 0;
    }

    /// <summary>Loads a resource's assembly and starts its scripts.</summary>
    [UnmanagedCallersOnly]
    public static int Load(ulong handle, byte* path, int pathLen, byte** outText, int* outLen)
    {
        try
        {
            var file = Encoding.UTF8.GetString(path, pathLen);
            if (!Resources.TryGetValue(handle, out var r))
            {
                r = new Resource(handle);
                Resources[handle] = r;
            }
            r.Enter(() => r.LoadAssembly(file));
            return 0;
        }
        catch (Exception e)
        {
            Give(Describe(e), outText, outLen);
            return 1;
        }
    }

    /// <summary>Runs a delegate the server was handed: <c>{"args": [...], "source": n}</c>.</summary>
    [UnmanagedCallersOnly]
    public static int Dispatch(ulong handle, long fn, byte* json, int len, byte** outText, int* outLen)
    {
        try
        {
            if (!Resources.TryGetValue(handle, out var r))
            {
                throw new InvalidOperationException("the resource is not loaded");
            }
            var call = Codec.Parse(new ReadOnlySpan<byte>(json, len)) as Dictionary<string, object?>
                ?? throw new InvalidOperationException("bad call");
            var args = call.TryGetValue("args", out var a) && a is List<object?> l ? l : new List<object?>();
            var source = call.TryGetValue("source", out var s) ? s : null;
            object? result = null;
            r.Enter(() => result = r.Run(fn, args, source));
            Give(Codec.Write(result, r), outText, outLen);
            return 0;
        }
        catch (Exception e)
        {
            Give(Describe(e), outText, outLen);
            return 1;
        }
    }

    /// <summary>The resource stopped: its scripts and assembly go.</summary>
    [UnmanagedCallersOnly]
    public static void Unload(ulong handle)
    {
        if (Resources.Remove(handle, out var r))
        {
            r.Unload();
        }
    }

    /// <summary>Frees a buffer this side returned.</summary>
    [UnmanagedCallersOnly]
    public static void Free(IntPtr buffer) => Marshal.FreeHGlobal(buffer);

    static string Describe(Exception e)
    {
        while (e is TargetInvocationException { InnerException: { } inner })
        {
            e = inner;
        }
        return $"{e.GetType().Name}: {e.Message}";
    }

    static void Give(string text, byte** outText, int* outLen)
    {
        var bytes = Encoding.UTF8.GetBytes(text);
        var p = (byte*)Marshal.AllocHGlobal(Math.Max(bytes.Length, 1));
        bytes.CopyTo(new Span<byte>(p, bytes.Length));
        *outText = p;
        *outLen = bytes.Length;
    }

    /// <summary>Calls a function of the resource's Lua side by its global name.</summary>
    internal static List<object?> Invoke(Resource r, string name, object?[] args)
    {
        var nameBytes = Encoding.UTF8.GetBytes(name);
        var json = Encoding.UTF8.GetBytes(Codec.Write(args, r));
        byte* outText = null;
        int outLen = 0;
        int rc;
        fixed (byte* n = nameBytes)
        fixed (byte* j = json)
        {
            rc = invoke(r.Handle, n, nameBytes.Length, j, json.Length, &outText, &outLen);
        }
        return Answer(r, rc, outText, outLen, name);
    }

    /// <summary>Calls a Lua function the resource was handed.</summary>
    internal static List<object?> CallRef(Resource r, long reference, object?[] args)
    {
        var json = Encoding.UTF8.GetBytes(Codec.Write(args, r));
        byte* outText = null;
        int outLen = 0;
        int rc;
        fixed (byte* j = json)
        {
            rc = callRef(r.Handle, reference, j, json.Length, &outText, &outLen);
        }
        return Answer(r, rc, outText, outLen, "a Lua function");
    }

    static List<object?> Answer(Resource r, int rc, byte* text, int len, string what)
    {
        try
        {
            var span = new ReadOnlySpan<byte>(text, len);
            if (rc != 0)
            {
                throw new LuaException($"{what}: {Encoding.UTF8.GetString(span)}");
            }
            return Codec.Parse(span, r) as List<object?> ?? new List<object?>();
        }
        finally
        {
            if (text != null)
            {
                freeNative(text, len);
            }
        }
    }
}

/// <summary>An error the Lua side raised.</summary>
public sealed class LuaException(string message) : Exception(message);

/// <summary>One resource's C# side: its assembly, scripts and delegates.</summary>
internal sealed class Resource(ulong handle)
{
    [ThreadStatic] static Resource? current;

    public ulong Handle { get; } = handle;
    readonly List<BaseScript> scripts = new();
    readonly Dictionary<long, Delegate> delegates = new();
    readonly Dictionary<Delegate, long> ids = new(ReferenceEqualityComparer.Instance);
    long nextId = 1;
    readonly Scheduler scheduler = new();
    AssemblyLoadContext? context;
    bool ticking;

    /// <summary>The resource whose call is running.</summary>
    public static Resource Current =>
        current ?? throw new InvalidOperationException("no resource is running (called off the server's thread?)");

    public Scheduler Scheduler => scheduler;

    public object? Source { get; private set; }

    public void Enter(Action action)
    {
        var before = current;
        var context = SynchronizationContext.Current;
        current = this;
        SynchronizationContext.SetSynchronizationContext(scheduler);
        try
        {
            action();
            scheduler.Pump();
        }
        finally
        {
            current = before;
            SynchronizationContext.SetSynchronizationContext(context);
        }
    }

    public void LoadAssembly(string file)
    {
        context ??= new ResourceContext(Path.GetFileName(file));
        var assembly = context.LoadFromAssemblyPath(Path.GetFullPath(file));
        var found = assembly.GetTypes()
            .Where(t => t.IsSubclassOf(typeof(BaseScript)) && !t.IsAbstract)
            .ToList();
        foreach (var t in found)
        {
            var script = (BaseScript)(Activator.CreateInstance(t, nonPublic: true)
                ?? throw new InvalidOperationException($"{t.Name} could not be made"));
            script.Attach(this);
            scripts.Add(script);
        }
        if (!ticking)
        {
            ticking = true;
            ScheduleTick();
        }
    }

    void ScheduleTick() =>
        Host.Invoke(this, "SetTimeout", new object?[] { 0, (Action)OnTick });

    void OnTick()
    {
        scheduler.Advance();
        foreach (var s in scripts)
        {
            s.RunTicks();
        }
        ScheduleTick();
    }

    public long IdOf(Delegate d)
    {
        if (!ids.TryGetValue(d, out var id))
        {
            id = nextId++;
            ids[d] = id;
            delegates[id] = d;
        }
        return id;
    }

    public object? Run(long id, List<object?> args, object? source)
    {
        if (!delegates.TryGetValue(id, out var d))
        {
            throw new InvalidOperationException($"no delegate {id}");
        }
        var before = Source;
        Source = source;
        try
        {
            return Codec.Call(d, args);
        }
        finally
        {
            Source = before;
        }
    }

    public void Unload()
    {
        scripts.Clear();
        delegates.Clear();
        ids.Clear();
        context?.Unload();
        context = null;
    }

    /// <summary>
    /// The resource's own assemblies; AmericanM.Runtime itself comes from
    /// where the server loaded it, so the scripts share its types.
    /// </summary>
    sealed class ResourceContext(string name) : AssemblyLoadContext(name, isCollectible: true)
    {
        static readonly AssemblyLoadContext Runtime =
            GetLoadContext(typeof(Resource).Assembly) ?? Default;

        protected override Assembly? Load(AssemblyName assemblyName) =>
            assemblyName.Name == typeof(Resource).Assembly.GetName().Name
                ? Runtime.LoadFromAssemblyName(assemblyName)
                : null;
    }
}

/// <summary>
/// Where a resource's <c>await</c>s continue: on the server's thread, at
/// its next call or tick. Also keeps <see cref="BaseScript.Delay"/>'s
/// timers.
/// </summary>
internal sealed class Scheduler : SynchronizationContext
{
    readonly Queue<(SendOrPostCallback, object?)> queue = new();
    readonly List<(long due, TaskCompletionSource done)> timers = new();

    public override void Post(SendOrPostCallback d, object? state)
    {
        lock (queue)
        {
            queue.Enqueue((d, state));
        }
    }

    public override void Send(SendOrPostCallback d, object? state) => d(state);

    public void Pump()
    {
        for (var n = 0; n < 10_000; n++)
        {
            (SendOrPostCallback, object?) next;
            lock (queue)
            {
                if (queue.Count == 0)
                {
                    return;
                }
                next = queue.Dequeue();
            }
            next.Item1(next.Item2);
        }
    }

    public Task Delay(int ms)
    {
        var done = new TaskCompletionSource();
        timers.Add((Environment.TickCount64 + Math.Max(ms, 0), done));
        return done.Task;
    }

    /// <summary>Ends the timers that are due.</summary>
    public void Advance()
    {
        var now = Environment.TickCount64;
        var due = timers.Where(t => t.due <= now).ToList();
        timers.RemoveAll(t => t.due <= now);
        foreach (var t in due)
        {
            t.done.SetResult();
        }
    }
}
