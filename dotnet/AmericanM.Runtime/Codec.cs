using System.Collections;
using System.Numerics;
using System.Text.Json;

namespace AmericanM;

/// <summary>A function of the resource's Lua side (an export, a callback).</summary>
public sealed class LuaFunction
{
    readonly Resource resource;
    readonly long reference;

    internal LuaFunction(Resource resource, long reference)
    {
        this.resource = resource;
        this.reference = reference;
    }

    internal long Reference => reference;

    /// <summary>Calls it; its first result.</summary>
    public object? Invoke(params object?[] args)
    {
        var results = Host.CallRef(resource, reference, args);
        return results.Count > 0 ? results[0] : null;
    }

    /// <summary>Calls it; its first result as <typeparamref name="T"/>.</summary>
    public T? Invoke<T>(params object?[] args) => (T?)Codec.To(Invoke(args), typeof(T));
}

/// <summary>Values to and from the JSON that crosses to the server.</summary>
internal static class Codec
{
    public static object? Parse(ReadOnlySpan<byte> json, Resource? r = null)
    {
        using var doc = JsonDocument.Parse(json.ToArray());
        return From(doc.RootElement, r);
    }

    static object? From(JsonElement e, Resource? r)
    {
        switch (e.ValueKind)
        {
            case JsonValueKind.Null:
            case JsonValueKind.Undefined:
                return null;
            case JsonValueKind.True:
                return true;
            case JsonValueKind.False:
                return false;
            case JsonValueKind.Number:
                return e.TryGetInt64(out var i) ? i : e.GetDouble();
            case JsonValueKind.String:
                return e.GetString();
            case JsonValueKind.Array:
                return e.EnumerateArray().Select(x => From(x, r)).ToList();
            default:
                if (e.TryGetProperty("__luafn", out var f) && r != null)
                {
                    return new LuaFunction(r, f.GetInt64());
                }
                if (e.TryGetProperty("__vec", out var v))
                {
                    var n = v.EnumerateArray().Select(x => (float)x.GetDouble()).ToArray();
                    return n.Length switch
                    {
                        2 => new Vector2(n[0], n[1]),
                        3 => new Vector3(n[0], n[1], n[2]),
                        _ => new Vector4(n[0], n[1], n[2], n.Length > 3 ? n[3] : 0),
                    };
                }
                var map = new Dictionary<string, object?>();
                foreach (var p in e.EnumerateObject())
                {
                    map[p.Name] = From(p.Value, r);
                }
                return map;
        }
    }

    public static string Write(object? value, Resource r)
    {
        using var stream = new MemoryStream();
        using (var w = new Utf8JsonWriter(stream))
        {
            Put(w, value, r, 0);
        }
        return System.Text.Encoding.UTF8.GetString(stream.ToArray());
    }

    static void Put(Utf8JsonWriter w, object? v, Resource r, int depth)
    {
        if (depth > 32)
        {
            throw new InvalidOperationException("value nested too deeply");
        }
        switch (v)
        {
            case null:
                w.WriteNullValue();
                break;
            case bool b:
                w.WriteBooleanValue(b);
                break;
            case string s:
                w.WriteStringValue(s);
                break;
            case char c:
                w.WriteStringValue(c.ToString());
                break;
            case byte or sbyte or short or ushort or int or uint or long:
                w.WriteNumberValue(Convert.ToInt64(v));
                break;
            case ulong u:
                w.WriteNumberValue(u);
                break;
            case float or double or decimal:
                var d = Convert.ToDouble(v);
                if (!double.IsFinite(d))
                {
                    throw new InvalidOperationException("numbers must be finite");
                }
                w.WriteNumberValue(d);
                break;
            case Enum e:
                w.WriteNumberValue(Convert.ToInt64(e));
                break;
            case Vector2 v2:
                Vec(w, v2.X, v2.Y);
                break;
            case Vector3 v3:
                Vec(w, v3.X, v3.Y, v3.Z);
                break;
            case Vector4 v4:
                Vec(w, v4.X, v4.Y, v4.Z, v4.W);
                break;
            case LuaFunction f:
                w.WriteStartObject();
                w.WriteNumber("__luafn", f.Reference);
                w.WriteEndObject();
                break;
            case Delegate del:
                w.WriteStartObject();
                w.WriteNumber("__fn", r.IdOf(del));
                w.WriteEndObject();
                break;
            case IDictionary dict:
                w.WriteStartObject();
                foreach (DictionaryEntry kv in dict)
                {
                    w.WritePropertyName(kv.Key.ToString() ?? "");
                    Put(w, kv.Value, r, depth + 1);
                }
                w.WriteEndObject();
                break;
            case IEnumerable list:
                w.WriteStartArray();
                foreach (var item in list)
                {
                    Put(w, item, r, depth + 1);
                }
                w.WriteEndArray();
                break;
            default:
                // Any other object: its public properties.
                w.WriteStartObject();
                foreach (var p in v.GetType().GetProperties().Where(p => p.CanRead && p.GetIndexParameters().Length == 0))
                {
                    w.WritePropertyName(p.Name);
                    Put(w, p.GetValue(v), r, depth + 1);
                }
                w.WriteEndObject();
                break;
        }
    }

    static void Vec(Utf8JsonWriter w, params float[] n)
    {
        w.WriteStartObject();
        w.WriteStartArray("__vec");
        foreach (var x in n)
        {
            w.WriteNumberValue(x);
        }
        w.WriteEndArray();
        w.WriteEndObject();
    }

    /// <summary>Calls a delegate with arguments made into its parameters' types.</summary>
    public static object? Call(Delegate d, List<object?> args)
    {
        var ps = d.Method.GetParameters();
        var call = new object?[ps.Length];
        for (var i = 0; i < ps.Length; i++)
        {
            var p = ps[i];
            if (p.GetCustomAttributes(typeof(ParamArrayAttribute), false).Length > 0)
            {
                var rest = args.Skip(i).ToArray();
                var element = p.ParameterType.GetElementType()!;
                var array = Array.CreateInstance(element, rest.Length);
                for (var k = 0; k < rest.Length; k++)
                {
                    array.SetValue(To(rest[k], element), k);
                }
                call[i] = array;
                break;
            }
            call[i] = i < args.Count
                ? To(args[i], p.ParameterType)
                : p.HasDefaultValue ? p.DefaultValue : Default(p.ParameterType);
        }
        return d.DynamicInvoke(call);
    }

    static object? Default(Type t) => t.IsValueType ? Activator.CreateInstance(t) : null;

    /// <summary>A value as <paramref name="t"/>, where that makes sense.</summary>
    public static object? To(object? v, Type t)
    {
        var under = Nullable.GetUnderlyingType(t);
        if (v == null)
        {
            return under != null ? null : Default(t);
        }
        t = under ?? t;
        if (t == typeof(object) || t.IsInstanceOfType(v))
        {
            return v;
        }
        if (t == typeof(string))
        {
            return v is IConvertible ? Convert.ToString(v, System.Globalization.CultureInfo.InvariantCulture) : v.ToString();
        }
        if (t.IsEnum)
        {
            return Enum.ToObject(t, Convert.ToInt64(v));
        }
        if (t.IsPrimitive || t == typeof(decimal))
        {
            if (v is bool b && t != typeof(bool))
            {
                v = b ? 1 : 0;
            }
            return Convert.ChangeType(v, t, System.Globalization.CultureInfo.InvariantCulture);
        }
        if (v is Dictionary<string, object?> m)
        {
            float F(string k) => m.TryGetValue(k, out var x) && x != null ? Convert.ToSingle(x) : 0f;
            if (t == typeof(Vector3)) return new Vector3(F("x"), F("y"), F("z"));
            if (t == typeof(Vector2)) return new Vector2(F("x"), F("y"));
            if (t == typeof(Vector4)) return new Vector4(F("x"), F("y"), F("z"), F("w"));
        }
        if (v is List<object?> list)
        {
            if (t.IsArray)
            {
                var element = t.GetElementType()!;
                var array = Array.CreateInstance(element, list.Count);
                for (var i = 0; i < list.Count; i++)
                {
                    array.SetValue(To(list[i], element), i);
                }
                return array;
            }
            if (t.IsGenericType && t.GetGenericTypeDefinition() == typeof(List<>))
            {
                var element = t.GetGenericArguments()[0];
                var typed = (IList)Activator.CreateInstance(t)!;
                foreach (var x in list)
                {
                    typed.Add(To(x, element));
                }
                return typed;
            }
        }
        if (v is List<object?> { Count: 0 } && t.IsGenericType && t.GetGenericTypeDefinition() == typeof(Dictionary<,>))
        {
            return Activator.CreateInstance(t);
        }
        if (v is LuaFunction f && typeof(Delegate).IsAssignableFrom(t))
        {
            throw new InvalidCastException($"a Lua function is a {nameof(LuaFunction)}, not a {t.Name}");
        }
        throw new InvalidCastException($"cannot make a {v.GetType().Name} into a {t.Name}");
    }
}
