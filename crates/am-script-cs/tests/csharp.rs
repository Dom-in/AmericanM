//! Runs the C# fixture (dotnet/tests/Fixture) over a Lua resource. Needs
//! .NET 8 and the two builds:
//!
//! ```text
//! dotnet build dotnet/AmericanM.Runtime -c Release -o target/dotnet
//! dotnet build dotnet/tests/Fixture -c Release -o target/dotnet-fixture
//! ```
//!
//! Without them the test is skipped, unless `AMERICANM_CS_TESTS` is set
//! (as in CI), when it fails.

use std::path::PathBuf;
use std::time::Instant;

use am_protocol::Value;
use am_script_cs::CsResource;
use am_script_lua::{Action, LuaResource};

fn target() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target")
}

fn logs(actions: &[Action]) -> Vec<String> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Log { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn csharp_scripts_run_over_the_lua_api() {
    let runtime = target().join("dotnet");
    let fixture = target().join("dotnet-fixture").join("Fixture.dll");
    if !fixture.is_file() || !runtime.join("AmericanM.Runtime.dll").is_file() {
        assert!(
            std::env::var_os("AMERICANM_CS_TESTS").is_none(),
            "the C# builds are missing"
        );
        eprintln!("skipped: build the C# runtime and fixture first");
        return;
    }
    am_script_cs::start(&runtime).unwrap();
    let r = LuaResource::new("cs").unwrap();
    let shared = am_script_lua::exports::SharedExports::default();
    r.install_exports(shared.clone()).unwrap();
    let bank = LuaResource::new("bank").unwrap();
    bank.install_exports(shared).unwrap();
    bank.exec(
        "bank.lua",
        "exports(\"balance\", function(p) return p * 10, \"EUR\" end)",
    )
    .unwrap();
    let cs = CsResource::new(r.lua()).unwrap();
    cs.load(&fixture).unwrap();
    let mut out = logs(&r.take_pending());
    let mut locals = Vec::new();
    let mut take = |actions: Vec<Action>, out: &mut Vec<String>| {
        for a in actions {
            match a {
                Action::Log { text, .. } => out.push(text),
                Action::Local { name, args } => locals.push((name, args)),
                _ => {}
            }
        }
    };
    let lua = "function MakeTimes(k) return function(x) return x * k end end
function Empty() return {} end";
    take(r.exec("test.lua", lua).unwrap(), &mut out);
    let vec = Value::Map(
        [("x", 1.5), ("y", 2.0), ("z", 3.0)]
            .into_iter()
            .map(|(k, v)| (Value::Str(k.into()), Value::Float(v)))
            .collect(),
    );
    for (name, source, args) in [
        (
            "cs:hello",
            Some(7),
            vec![Value::Str("Lucia".into()), Value::Int(1)],
        ),
        ("cs:vec", None, vec![vec]),
        ("cs:fn", None, vec![]),
        ("cs:empty", None, vec![]),
        ("cs:exports", None, vec![]),
        ("cs:throw", None, vec![]),
    ] {
        let (actions, errors) = r.dispatch(name, source, &args);
        assert!(errors.is_empty(), "{name}: {errors:?}");
        take(actions, &mut out);
    }
    if let Some((actions, error)) =
        r.run_command("cscmd", Some(3), &["a".into(), "b".into()], "cscmd a b")
    {
        assert!(error.is_none(), "{error:?}");
        take(actions, &mut out);
    }
    // A Lua resource calls the C# export.
    let twice = bank
        .exec("shop.lua", "print(\"twice \" .. exports.cs:twice(21))")
        .unwrap();
    assert!(logs(&twice).contains(&"twice 42".to_string()), "{twice:?}");
    // Ticks: the C# tick runs, awaits a tick's delay, then sends an event.
    let start = Instant::now();
    for i in 0..5 {
        let (actions, errors) = r.tick(start + std::time::Duration::from_millis(60 * i));
        assert!(errors.is_empty(), "{errors:?}");
        take(actions, &mut out);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let all = out.join("\n");
    for want in [
        "hi Lucia 2 from 7",
        "vec 1.5 2 3 cs",
        "lua says 42",
        "empty 0 0",
        "bank 40 50 EUR",
        "cs:throw: InvalidOperationException: boom",
        "cmd 3 2 cscmd a b",
        "after delay",
    ] {
        assert!(
            all.contains(want),
            "no {want:?} in:
{all}"
        );
    }
    // The C# tick's TriggerEvent, with a vector3 Lua made from its vector.
    let (name, args) = locals.first().expect("no event from the tick");
    assert_eq!(name, "cs:ticked");
    assert_eq!(args[0], Value::Int(1));
    assert!(
        matches!(&args[1], Value::Map(m) if m.len() == 3),
        "{args:?}"
    );
    drop(cs);
}
