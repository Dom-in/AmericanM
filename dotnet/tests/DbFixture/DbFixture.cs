using AmericanM;

/// Runs once on the first tick, then logs "done". Without a database every
/// query throws, which it logs too.
public class DbFixture : BaseScript
{
    bool started;

    public DbFixture()
    {
        Tick += async () =>
        {
            if (started)
            {
                return;
            }
            started = true;
            try
            {
                await Run();
            }
            catch (MySqlException e)
            {
                Debug.WriteLine($"failed {e.Message.Length > 0}");
            }
            Debug.WriteLine("done");
        };
    }

    static async Task Run()
    {
        await MySQL.Query("DROP TABLE IF EXISTS am_cs_test");
        await MySQL.Query("CREATE TABLE am_cs_test (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(32) NOT NULL, money BIGINT NOT NULL)");
        var id = await MySQL.Insert("INSERT INTO am_cs_test (name, money) VALUES (?, ?)", new object[] { "Lucia", 500 });
        await MySQL.Insert("INSERT INTO am_cs_test (name, money) VALUES (@name, @money)",
            new Dictionary<string, object?> { ["@name"] = "Jason", ["@money"] = 20 });
        Debug.WriteLine($"id {id}");
        var rows = await MySQL.Query("SELECT name, money FROM am_cs_test WHERE money > ?", new object[] { 100 });
        Debug.WriteLine($"rows {rows.Count} {rows[0]["name"]} {rows[0]["money"]}");
        Debug.WriteLine($"scalar {await MySQL.Scalar<long>("SELECT COUNT(*) FROM am_cs_test")}");
        var one = await MySQL.Single("SELECT name FROM am_cs_test WHERE id = ?", new object[] { id });
        Debug.WriteLine($"single {one?["name"]} {await MySQL.Single("SELECT name FROM am_cs_test WHERE id = 999") is null}");
        Debug.WriteLine($"changed {await MySQL.Update("UPDATE am_cs_test SET money = money + 1")}");
        await MySQL.Transaction(new object[]
        {
            new { query = "UPDATE am_cs_test SET money = money - 100 WHERE name = ?", values = new object[] { "Lucia" } },
            new { query = "UPDATE am_cs_test SET money = money + 100 WHERE name = ?", values = new object[] { "Jason" } },
        });
        Debug.WriteLine($"after tx {await MySQL.Scalar<long>("SELECT money FROM am_cs_test WHERE name = 'Jason'")}");
        try
        {
            await MySQL.Query("SELEKT 1");
            Debug.WriteLine("error no");
        }
        catch (MySqlException)
        {
            Debug.WriteLine("error yes");
        }
        await MySQL.Query("DROP TABLE am_cs_test");
    }
}
