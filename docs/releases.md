# Releases and self-update

AmericanM updates itself from this repository's GitHub releases:

```text
americanm update              is there a newer version? (and its notes)
americanm update --install    download, verify and install it
```

## What a release is

A release `v<version>` carries three assets:

| Asset | What it is |
|---|---|
| `americanm-<version>-windows-x64.zip` | The package: `americanm.exe`, `americanm-server.exe`, `americanm_client.dll`, `dotnet\` (the C# runtime), `LICENSE`, `README.md` |
| `americanm-manifest.json` | The package's name, size and SHA-256, the version and the tag |
| `americanm-manifest.json.sig` | An Ed25519 signature of the manifest, as hex |

## What the launcher checks

- **Signature:** the manifest must be signed with one of the release keys built into the launcher (`am_updater::selfupdate::RELEASE_KEYS`). GitHub, the CDN and the network are not trusted. The signed message starts with `americanm-release-manifest-v1\n`, so a signature made for anything else never passes.
- **Contents:** the manifest must name AmericanM, a plain `major.minor.patch` version, the release's own tag, and a `.zip` package with no path in its name.
- **Version:** only a version newer than the running one is offered, so an old signed release can't roll an install back.
- **Package:** the download must have the manifest's size and SHA-256 before anything is unpacked. It is unpacked with the same zip-slip-safe extraction as the translation layers.
- **Builds from source:** a launcher running from a cargo `target\` folder never installs. Update it with `git pull` and `cargo build --release`.

Before it checks anything, the launcher looks only at the 10 newest releases and skips pre-releases. A release whose manifest doesn't verify is passed over. An older release behind it isn't offered either.

## How it installs

The package is unpacked into `.update\staging` inside AmericanM's folder. Then each file is moved into place:

1. The file it replaces is renamed `<name>.old`. Windows lets a running program or a loaded DLL be renamed, but not overwritten.
2. If any move fails, every file goes back as it was.
3. The `.old` files are removed the next time the launcher starts.

Files the package doesn't have, such as your own, are left alone. Settings, saves and logs live in `%LOCALAPPDATA%\AmericanM`, not in this folder.

## Making a release

1. Set `version` in the workspace `Cargo.toml`, merge it, then tag that commit as `v<version>` and push the tag.
2. The **Release** workflow (`.github/workflows/release.yml`) does the rest:
   - It checks that the tag matches the version.
   - It builds the package.
   - It writes the manifest with `americanm-release manifest`.
   - It signs it with `americanm-release sign`.
   - It publishes all three assets.

`americanm-release sign` refuses a key that isn't in `RELEASE_KEYS`. It also verifies the signature the way the launcher will, before anything is published.

## The release key

Releases are signed with the key whose public half is in `RELEASE_KEYS` (made 2026-12-12). Its secret half is in two places:

- the repository secret `AMERICANM_RELEASE_KEY`, which the release workflow uses
- the owner's offline copy

Whoever has the secret can ship code to every AmericanM install, so it is never committed, logged or shared.

To change keys:

1. Make a new one:

   ```text
   cargo run -p am-updater --bin americanm-release -- keygen
   ```

2. Add its `public` value to `RELEASE_KEYS`, and ship that in a release still signed with the old key.
3. Then put the new `secret` in `AMERICANM_RELEASE_KEY`.
4. Remove the old public key a release later, once installs have the new one.

If the secret is ever exposed, do the same, and remove the exposed key from `RELEASE_KEYS` in that first release.
