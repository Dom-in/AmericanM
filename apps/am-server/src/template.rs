//! `americanm-server --new-resource <name>`: a resource to start from, in
//! Lua, JavaScript or C# (server side), with an optional page over the game.
//!
//! The resource has:
//! - a server script with a chat command;
//! - a client script answering the server's event;
//! - with `--ui`, a page the command opens, which closes itself through an
//!   NUI callback.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Lua,
    Js,
    /// C# on the server (a project to build), Lua in the game.
    Cs,
}

impl std::str::FromStr for Lang {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "lua" => Ok(Self::Lua),
            "js" | "javascript" => Ok(Self::Js),
            "cs" | "c#" | "csharp" => Ok(Self::Cs),
            _ => Err(format!("{s}: the language is lua, js or cs")),
        }
    }
}

/// A C# class name for a resource name: `my-hud_2` -> `MyHud2`.
pub fn class_name(name: &str) -> String {
    let mut out = String::new();
    for part in name.split(['-', '_']).filter(|p| !p.is_empty()) {
        let mut cs = part.chars();
        if let Some(c) = cs.next() {
            out.push(c.to_ascii_uppercase());
            out.extend(cs);
        }
    }
    if !out.starts_with(|c: char| c.is_ascii_alphabetic()) {
        out.insert(0, 'R');
    }
    out
}

/// The C# server half of a resource: (path inside it, text).
fn csharp_server(name: &str) -> Vec<(String, String)> {
    let class = class_name(name);
    let project = format!(
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <!-- `dotnet build` writes bin/{name}.dll, which resource.toml names. -->
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
    <ImplicitUsings>enable</ImplicitUsings>
    <Nullable>enable</Nullable>
    <AssemblyName>{name}</AssemblyName>
    <RootNamespace>{class}</RootNamespace>
    <OutputPath>../bin</OutputPath>
    <AppendTargetFrameworkToOutputPath>false</AppendTargetFrameworkToOutputPath>
    <!-- The server's runtime; pass -p:AmericanMRuntime=... if yours is elsewhere. -->
    <AmericanMRuntime Condition="'$(AmericanMRuntime)' == ''">$(MSBuildProjectDirectory)/../../../dotnet/AmericanM.Runtime.dll</AmericanMRuntime>
  </PropertyGroup>
  <ItemGroup>
    <Reference Include="AmericanM.Runtime">
      <HintPath>$(AmericanMRuntime)</HintPath>
      <Private>false</Private>
    </Reference>
  </ItemGroup>
</Project>
"#
    );
    let script = format!(
        r#"using AmericanM;

// Runs on the server. `/{name}` in chat sends the player an event.
public class {class} : BaseScript
{{
    public {class}()
    {{
        RegisterCommand("{name}", (player, args, raw) =>
        {{
            if (player == 0)
            {{
                Debug.WriteLine("{name}: run it from the game's chat");
                return;
            }}
            TriggerClientEvent("{name}:open", player, API.GetPlayerName(player));
        }});
    }}
}}
"#
    );
    vec![
        (format!("src/{name}.csproj"), project),
        (format!("src/{class}.cs"), script),
    ]
}

/// A resource name: 1-64 of `a-z`, `0-9`, `_` and `-`, starting with a
/// letter or digit.
pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// The files of a new resource: (path inside it, text).
pub fn files(name: &str, lang: Lang, ui: bool) -> Vec<(String, String)> {
    let ext = match lang {
        Lang::Lua | Lang::Cs => "lua",
        Lang::Js => "js",
    };
    let server_script = match lang {
        Lang::Cs => format!("bin/{name}.dll"),
        _ => format!("server.{ext}"),
    };
    let mut manifest = format!(
        "version = \"0.1.0\"\ndescription = \"{name}\"\n\n[server]\nscripts = [\"{server_script}\"]\n\n[client]\nscripts = [\"client.{ext}\"]\n"
    );
    if ui {
        manifest += "files = [\"html/index.html\"]\nui_page = \"html/index.html\"\n";
    }
    let (server, client) = match lang {
        Lang::Lua | Lang::Cs => (
            format!(
                r#"-- Runs on the server. `/{name}` in chat sends the player an event.
RegisterCommand("{name}", function(source, args)
    if source == 0 then
        print("{name}: run it from the game's chat")
        return
    end
    TriggerClientEvent("{name}:open", source, GetPlayerName(source))
end)
"#
            ),
            if ui {
                format!(
                    r#"-- Runs in each player's game.
RegisterNetEvent("{name}:open", function(playerName)
    SendNUIMessage({{ show = true, name = playerName }})
    SetNuiFocus(true, true)
end)

RegisterNUICallback("close", function(data, cb)
    SetNuiFocus(false, false)
    SendNUIMessage({{ show = false }})
    cb({{ ok = true }})
end)
"#
                )
            } else {
                format!(
                    r#"-- Runs in each player's game.
RegisterNetEvent("{name}:open", function(playerName)
    print("{name}: hello, " .. playerName)
end)
"#
                )
            },
        ),
        Lang::Js => (
            format!(
                r#"// Runs on the server. `/{name}` in chat sends the player an event.
RegisterCommand("{name}", (source) => {{
    if (source === 0) {{
        console.log("{name}: run it from the game's chat");
        return;
    }}
    emitNet("{name}:open", source, GetPlayerName(source));
}});
"#
            ),
            if ui {
                format!(
                    r#"// Runs in each player's game.
onNet("{name}:open", (playerName) => {{
    SendNUIMessage({{ show: true, name: playerName }});
    SetNuiFocus(true, true);
}});

RegisterNUICallback("close", (data, cb) => {{
    SetNuiFocus(false, false);
    SendNUIMessage({{ show: false }});
    cb({{ ok: true }});
}});
"#
                )
            } else {
                format!(
                    r#"// Runs in each player's game.
onNet("{name}:open", (playerName) => console.log(`{name}: hello, ${{playerName}}`));
"#
                )
            },
        ),
    };
    let mut out = vec![("resource.toml".to_owned(), manifest)];
    if lang == Lang::Cs {
        out.extend(csharp_server(name));
    } else {
        out.push((format!("server.{ext}"), server));
    }
    out.push((format!("client.{ext}"), client));
    if ui {
        out.push((
            "html/index.html".to_owned(),
            r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<style>
  body { margin: 0; font: 16px system-ui, sans-serif; }
  #box { display: none; position: absolute; top: 40%; left: 50%; transform: translate(-50%, -50%);
         background: #1b1d22; color: #eee; padding: 20px 24px; border-radius: 8px; }
  button { margin-top: 12px; }
</style>
</head>
<body>
<div id="box">
  <div id="text"></div>
  <button id="close">Close</button>
</div>
<script>
  const box = document.getElementById("box");
  window.addEventListener("message", (e) => {
    box.style.display = e.data.show ? "block" : "none";
    if (e.data.name) document.getElementById("text").textContent = `Hello, ${e.data.name}`;
  });
  document.getElementById("close").onclick = () =>
    fetch(`https://${GetParentResourceName()}/close`, { method: "POST", body: "{}" });
</script>
</body>
</html>
"#
            .to_owned(),
        ));
    }
    out
}

/// Writes a new resource into `resources/<name>`; the files written.
pub fn create(resources: &Path, name: &str, lang: Lang, ui: bool) -> anyhow::Result<Vec<PathBuf>> {
    anyhow::ensure!(
        valid_name(name),
        "{name}: a resource name is 1-64 of a-z, 0-9, _ and -"
    );
    let dir = resources.join(name);
    anyhow::ensure!(!dir.exists(), "{} already exists", dir.display());
    let mut written = Vec::new();
    for (rel, text) in files(name, lang, ui) {
        let p = dir.join(&rel);
        std::fs::create_dir_all(p.parent().unwrap_or(&dir))?;
        std::fs::write(&p, text)?;
        written.push(p);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_checked() {
        assert!(valid_name("my-hud_2"));
        assert!(!valid_name(""));
        assert!(!valid_name("Hud"));
        assert!(!valid_name("../x"));
        assert!(!valid_name("-x"));
    }

    #[test]
    fn class_names_are_csharp_names() {
        assert_eq!(class_name("my-hud_2"), "MyHud2");
        assert_eq!(class_name("bank"), "Bank");
        assert_eq!(class_name("9lives"), "R9lives");
        assert_eq!(class_name("a--b"), "AB");
    }

    #[test]
    fn every_template_is_a_valid_resource() {
        for lang in [Lang::Lua, Lang::Js, Lang::Cs] {
            for ui in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let written = create(dir.path(), "demo", lang, ui).unwrap();
                let cs = usize::from(lang == Lang::Cs);
                assert_eq!(written.len(), if ui { 4 } else { 3 } + cs);
                if lang == Lang::Cs {
                    // What `dotnet build` would write.
                    let bin = dir.path().join("demo/bin");
                    std::fs::create_dir_all(&bin).unwrap();
                    std::fs::write(bin.join("demo.dll"), b"").unwrap();
                }
                let res = am_resources::Resource::load(&dir.path().join("demo"))
                    .unwrap_or_else(|e| panic!("{lang:?} ui={ui}: {e}"));
                assert_eq!(res.server_scripts().count(), 1);
                assert!(
                    create(dir.path(), "demo", lang, ui).is_err(),
                    "no overwrite"
                );
            }
        }
    }
}
