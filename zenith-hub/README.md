# Zenith Hub

Launcher for Zenith Engine: manages engine versions and projects.

## Run

```
npm install
npm run tauri dev
```

## Layout

- `crates/zenith-hub-core` - all logic, no Tauri (a CLI can reuse it)
- `src-tauri` - Tauri commands, thin wrappers over the core
- `src` - React UI; `src/api.ts` is the only place that talks to Rust

## Data

`%LOCALAPPDATA%\ZenithHub\` (or the platform's local data dir):

- `config.toml` - `manifest_url`
- `projects.json` - project list
- `versions/<version>/` - extracted builds, `.zenith-installed` marks a complete one
- `downloads/` - archives while installing

## Manifest

```json
{
  "schema": 1,
  "versions": [
    {
      "version": "0.1.0",
      "channel": "stable",
      "released": "2026-12-10",
      "builds": {
        "windows-x86_64": { "url": "https://.../zenith-0.1.0-windows-x86_64.zip", "sha256": "...", "size": 123456 }
      }
    }
  ]
}
```

Build keys are `<os>-<arch>` as in `std::env::consts` (`windows-x86_64`, `linux-x86_64`, `macos-aarch64`).
`channel` is `stable`, `beta` or `nightly`. Builds are zip archives; a single top folder is unwrapped.

## Projects

Each project has `Zenith.toml` in its root:

```toml
[project]
name = "My Game"
engine = "0.1.0"
```

Opening runs `<version>/zenith_editor(.exe) --path <project>` (also looked up in `<version>/bin/`).
