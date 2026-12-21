# Versioning after the move

This repository points to the shared client. Do not add a Cargo workspace,
create release tags here or publish standalone packages. Make new changes in
[clients/orcli in Orcharness](https://github.com/makescape/orcharness/tree/main/clients/orcli).

The shared workspace on `main` uses `0.0.1` through `0.0.999` with no leading zeros.
One signed tag `v0.0.X` in `makescape/orcharness` covers orcli, Kernel, Bash, the Claude
bridge and the RPC crate. The RPC protocol number is independent. Inser publishes
separately. Never repeat the one-time cleanup or reuse a released tag.

Follow the [active versioning rules](https://github.com/makescape/orcharness/blob/main/.claude/rules/versioning.md)
for bumps, package validation and publication.
