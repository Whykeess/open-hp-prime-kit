# Contributing

## Workspace Layout

- [`crates/hp-prime-native`](crates/hp-prime-native) — **active primary client** (USB HID stack, protocol V1/V2, file formats, CLI, desktop GUI).
- [`crates/hp-prime-ck`](crates/hp-prime-ck) — **legacy / maintenance-only** macOS Wine wrapper around HP's proprietary Windows installer.

## Checks Required Before Pushing

Run the full check suite from the repository root:

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

`cargo test` runs `tests/docs_sync.rs` and `tests/cli_integration.rs`, which verify:
- Every protocol opcode cited in [docs/PROTOCOL.md](docs/PROTOCOL.md), [docs/architecture.md](docs/architecture.md), and [README.md](README.md) matches `crates/hp-prime-native/src/protocol.rs`.
- Every CLI subcommand and `--flag` documented in `README.md` matches the actual compiled `--help` output of `hp-prime-native` and `hp-prime-ck`.

## Adding Hardware Support or Protocol Commands

1. **New USB PID / Model**:
   - Add the PID constant in `crates/hp-prime-native/src/transport.rs` and handle it in `PrimeModel`.
   - Record real hardware verification (`hp-prime-native list`, `hp-prime-native ready`, `hp-prime-native info`, or packet capture) before marking the device as **Observed on hardware** in [docs/SUPPORTED_HARDWARE.md](docs/SUPPORTED_HARDWARE.md). Untested models must remain labeled **Implemented, hardware-untested**.
2. **New CLI Command or Protocol Opcode**:
   - Define opcodes under `protocol::cmd` in `crates/hp-prime-native/src/protocol.rs`.
   - Update [docs/PROTOCOL.md](docs/PROTOCOL.md) and [README.md](README.md) in the same commit so `docs_sync` passes.
   - Add deterministic unit/integration tests using checked-in fixtures under `crates/hp-prime-native/tests/fixtures/` or `tempfile` — never depend on local developer paths outside the repo.
