using System.Numerics;
using AmericanM;

public class Fixture : BaseScript
{
    int ticks;

    public Fixture()
    {
        EventHandlers["cs:hello"] += new Action<string, int>((who, n) =>
            Debug.WriteLine($"hi {who} {n + 1} from {Source}"));
        EventHandlers["cs:vec"] += new Action<Vector3>(v =>
            Debug.WriteLine($"vec {v.X} {v.Y} {v.Z} {API.GetCurrentResourceName()}"));
        EventHandlers["cs:fn"] += new Action(() =>
            Debug.WriteLine($"lua says {Natives.Call<LuaFunction>("MakeTimes", 21)!.Invoke<int>(2)}"));
        EventHandlers["cs:empty"] += new Action(() =>
            Debug.WriteLine($"empty {Natives.Call<List<object>>("Empty")!.Count} {Natives.Call<Dictionary<string, object>>("Empty")!.Count}"));
        EventHandlers["cs:throw"] += new Action(() => throw new InvalidOperationException("boom"));
        RegisterCommand("cscmd", (src, args, raw) =>
            Debug.WriteLine($"cmd {src} {args.Count} {raw}"));
        Tick += OnTick;
    }

    async Task OnTick()
    {
        ticks++;
        if (ticks == 1)
        {
            await Delay(0);
            Debug.WriteLine("after delay");
            TriggerEvent("cs:ticked", ticks, new Vector3(1, 2, 3));
        }
    }
}
