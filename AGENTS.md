# codecli working agreements

This repository owns the terminal product: the command line, the installer and updater of the harness
package, and its own update. It is a consumer of `makescape/codeharness`, never a fork of it.

- The harness is not linked in. codecli starts the installed `codeharnessd` with `--stdio` and speaks the
  RPC of `codeharness-rpc`, pinned to an immutable Git revision in `Cargo.toml`.
- Never change codeharness to make this repository compile or pass its tests; raise the pin instead.
- codecli has its own installation and its own data folder. It never opens the data of another
  consumer (Codescape): one harness per data folder.
- Permission, journal and sandbox guarantees belong to the daemon. Do not reimplement or bypass them here.
- Keep code, comments and documentation in English; user-visible messages are French.
- Do not commit or push unless requested. Keep unrelated changes intact.

Validation: `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, then `cargo test`.
