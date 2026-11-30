# codecli

Terminal client of the codeharness daemon. codecli is a product of its own: it installs a codeharness
package, starts its `codeharnessd` and drives it over the JSON-lines RPC. The CLI and the harness are
updated separately.

## Layout on a machine

```
<home>/
  harness/
    current                  text file: the name of the active package folder
    <build id>-<target>/     a codeharness package as published
      harness.json           version, rpcProtocol, launch program, SHA-256 of each file
      bin/codeharnessd
  data/                      journal, tasks, accounts: codecli's own, never shared
```

`<home>` is `%LOCALAPPDATA%\codecli` on Windows, `~/Library/Application Support/codecli` on macOS,
`$XDG_DATA_HOME/codecli` or `~/.local/share/codecli` on Linux; `CODECLI_HOME` replaces it.

## Commands

```
codecli status [--json]      Starts the harness and prints its version, sandbox and RPC protocol
```

Options: `--harness <path>` (or `CODECLI_HARNESS`) runs a given `codeharnessd` instead of the installed
package; `--data <dir>` uses another data folder.

## Not there yet

- Installing and updating the harness package (signed catalog, SHA-256 check, switch, rollback).
- Updating codecli itself.
- Sessions: starting a task, showing its events, answering permission cards.
- A data compatibility floor that refuses a harness older than the data.
- On Windows, a job object that ends the daemon when codecli is killed.

## Development

```
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The dependency on `codeharness-rpc` is fetched from a private repository with the machine's git
(`.cargo/config.toml`).
