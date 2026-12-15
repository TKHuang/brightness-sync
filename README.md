# brightness-sync

Windows tool that synchronizes monitor brightness via DDC/CI. Set one monitor as the source and others follow — with smooth 3-second transitions.

## Features

- Reads brightness from a source monitor, applies to targets with configurable offset and scale
- Smooth brightness transitions (linear interpolation over 3s)
- System tray with pause/resume
- [Rune](https://github.com/anomalyco/rune) settings window with per-display brightness previews
- Optional start with Windows
- Config stored at `%APPDATA%\brightness-sync\config.toml`

## Settings

Double-click the tray icon. Choose **Set source**, then turn on the switch for each display that should follow it. **Refresh** reads the displays again without discarding edits. The target percentage uses the last source reading. **Apply** saves while keeping the window open. **Save & Hide** returns to the tray.

Windows can report the same monitor through multiple DDC backends. Choose one entry per physical screen. If a cable or port change alters the display IDs, check the source and followers again.

## Build

Requires Rust toolchain. See `Makefile` for shortcuts.

```
make dev      # debug build
make release  # optimized release build (LTO, stripped)
make run      # build and run debug
make test     # run tests
make clean    # remove build artifacts
```

Use `cargo build --release --locked` for a standard Cargo build. Keep the lockfile when building. The DX12 backend and gpu-allocator must resolve to the same windows crate version.

### Forge builds

The native Windows backend is experimental. Install [Forge v0.2.1 for Windows x64 MSVC](https://github.com/0xtlt/forge/releases/tag/v0.2.1) on PATH or unpack its archive under `target/forge`. From PowerShell run

```powershell
rustup toolchain install 1.100.1 --profile minimal
.\forge-dev.ps1
.\forge-dev.ps1 -Release
.\target\forge-dev\debug\brightness-sync.exe --settings
```

GitHub Actions uses the same `-Release` command and checks that a second launch exits before publishing `target/forge-dev/release/brightness-sync.exe`. The tray and settings window each allow one instance per Windows session.

The script uses the Rust toolchain's bundled LLD linker for the application. Forge and Cargo use separate build directories. Omit `--settings` to run the tray and sync engine.

## UI checks

Run `cargo test --locked` for the sync engine and settings tests. In PowerShell, `.\tests\ui\verify.ps1` also renders a two-display adjustment sequence and the minimum-size empty window using synthetic displays. Inspect `target/pair.png` and `target/no-displays.png` for the resulting frames.

## Config

```toml
source_monitor = "winapi-MONITOR_ID-0"
poll_interval_secs = 10

[[targets]]
monitor_id = "winapi-MONITOR_ID-1"
offset = 0
scale = 1.0
```

Target brightness = `clamp(source * scale + offset, 0, 100)`

## License

MIT
