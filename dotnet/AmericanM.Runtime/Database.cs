namespace AmericanM;

/// <summary>A query the database refused, or no database to ask.</summary>
public sealed class MySqlException : Exception
{
    public MySqlException(string message) : base(message) { }
}

/// <summary>
/// The server's MySQL/MariaDB database (the <c>mysql_connection_string</c>
/// convar), as Lua and JavaScript scripts have it. Each call returns a task
/// that completes on the server's thread; a failed query throws
/// <see cref="MySqlException"/>. Parameters are a list for <c>?</c>
/// placeholders or a dictionary for <c>@name</c> / <c>:name</c> ones.
/// </summary>
/// <example>
/// <code>
/// var rows = await MySQL.Query("SELECT name, money FROM characters WHERE money &gt; ?", new object[] { 1000 });
/// foreach (var row in rows) Debug.WriteLine($"{row["name"]} {row["money"]}");
/// </code>
/// </example>
public static class MySQL
{
    static readonly Dictionary<long, TaskCompletionSource<object?>> pending = new();
    static long next;
    // One delegate for every query, so the bridge keeps a single one.
    static readonly Action<long, bool, object?> sink = Settle;

    static void Settle(long token, bool ok, object? result)
    {
        if (!pending.Remove(token, out var done))
        {
            return;
        }
        if (ok)
        {
            done.SetResult(result);
        }
        else
        {
            done.SetException(new MySqlException(result as string ?? "query failed"));
        }
    }

    static Task<object?> Run(string kind, object? sql, object? parameters)
    {
        var token = ++next;
        var done = new TaskCompletionSource<object?>();
        pending[token] = done;
        try
        {
            Natives.Call("__americanm_mysql", kind, sql, parameters, token, sink);
        }
        catch (Exception e)
        {
            pending.Remove(token);
            done.SetException(new MySqlException(e.Message));
        }
        return done.Task;
    }

    static async Task<T?> Run<T>(string kind, object? sql, object? parameters) =>
        (T?)Codec.To(await Run(kind, sql, parameters), typeof(T));

    /// <summary>
    /// The rows a statement gives; none for one that changes things
    /// (<see cref="Update"/> and <see cref="Insert"/> say how many and which).
    /// </summary>
    public static async Task<List<Dictionary<string, object?>>> Query(string sql, object? parameters = null)
    {
        // A statement without rows answers { affectedRows, insertId }.
        var result = await Run("query", sql, parameters);
        return result is List<object?> rows
            ? (List<Dictionary<string, object?>>?)Codec.To(rows, typeof(List<Dictionary<string, object?>>)) ?? new()
            : new();
    }

    /// <summary>The first row, or null.</summary>
    public static Task<Dictionary<string, object?>?> Single(string sql, object? parameters = null) =>
        Run<Dictionary<string, object?>>("single", sql, parameters);

    /// <summary>The first column of the first row, or null.</summary>
    public static Task<object?> Scalar(string sql, object? parameters = null) => Run("scalar", sql, parameters);

    /// <summary>The first column of the first row as <typeparamref name="T"/>.</summary>
    public static Task<T?> Scalar<T>(string sql, object? parameters = null) => Run<T>("scalar", sql, parameters);

    /// <summary>The new row's id.</summary>
    public static async Task<long> Insert(string sql, object? parameters = null) =>
        await Run<long>("insert", sql, parameters);

    /// <summary>How many rows changed.</summary>
    public static async Task<long> Update(string sql, object? parameters = null) =>
        await Run<long>("update", sql, parameters);

    /// <summary>
    /// Runs statements in one transaction: strings, or
    /// <c>new { query = "...", values = new object[] { ... } }</c>. Throws when
    /// one fails (nothing is kept).
    /// </summary>
    public static async Task Transaction(IEnumerable<object> queries, object? parameters = null) =>
        await Run("transaction", queries.ToList(), parameters);

    /// <summary>Completes once the database answers.</summary>
    public static async Task Ready() => await Run("ready", null, null);
}
