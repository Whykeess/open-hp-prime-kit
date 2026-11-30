## Summary

- Describe what changed and why.

## Hardware vs Mock Verification

- [ ] Tested on **live hardware** (list model, VID:PID, firmware version, and OS in description; redact serial numbers)
- [ ] Tested **offline / `MockTransport` only** (explicitly label any untested live hardware behavior)

## Required Checks Before Merging

- [ ] `cargo fmt --all -- --check` passes
- [ ] `cargo test --workspace` passes (including `docs_sync` & `cli_integration`)
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes
- [ ] Any updated protocol opcodes (`protocol::cmd`), CLI subcommands, or `--flags` are synced across `docs/PROTOCOL.md`, `docs/SUPPORTED_HARDWARE.md`, and `README.md`
