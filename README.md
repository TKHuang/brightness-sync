# brightness-sync

Windows tool that synchronizes monitor brightness via DDC/CI. Set one monitor as the source and others follow — with smooth 3-second transitions.

## Features

- Reads brightness from a source monitor, applies to targets with configurable offset and scale
- Smooth brightness transitions (linear interpolation over 3s)
- System tray with pause/resume
- Settings GUI (egui)
- Optional start with Windows
- Config stored at `%APPDATA%\brightness-sync\config.toml`

## Build

Requires Rust toolchain. See `Makefile` for shortcuts.

```
make dev      # debug build
make release  # optimized release build (LTO, stripped)
make run      # build and run debug
make test     # run tests
make clean    # remove build artifacts
```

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
