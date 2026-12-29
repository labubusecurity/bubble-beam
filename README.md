# Bubble Beam
<p align="center"><img src="assets/logo.png" alt="Bubble Beam logo" width="480"></p>

Host-side virtual-controller proxy. Reads a real game controller via evdev,
creates a virtual controller via `/dev/uinput`, and forwards events. The
virtual device is named `Bubble Beam Virtual Controller` with vendor/product
0 and an empty uniq, so it never carries the real device's identity.

## Usage

```
bubblebeam [--config PATH] [--no-grab]
bubblebeam --list
bubblebeam --help
bubblebeam --version
```

- Default: grab the matched real device and forward events to the virtual device.
- `--no-grab`: forward without grabbing the real device.
- `--list`: print candidate controllers (name, `vid:pid`, path). Serials are never printed.
- `--config PATH`: read device entries from a TOML file (see `config.example.toml`).

Without a config file, built-in defaults match DualShock 4 v1 (`054c:05c4`)
and v2 (`054c:09cc`) with no serial requirement.

Config `vid`/`pid` are hex strings such as `"054c"`. `serial` is optional and
is matched against the device uniq when set.

Force feedback is not forwarded in v1.

Any source read error ends the pump and is logged; the process exits 0 on a
clean disconnect end and non-zero on other errors (no match, ambiguous match,
sink failure).

## Build

```
cargo build --release
cargo test
```

## License

MIT
