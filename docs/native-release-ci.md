# Native release acceptance on GitHub Actions

`Native release packages` runs the same-repository draft pull request's head commit on `macos-15` (arm64) and `windows-2025` (x64). Both jobs check the Rust host triple before building. The Linux x86_64 package continues through the existing release scripts.

The draft PR uses the full Orcharness commit pinned in the workflow. Make that commit reachable from a public branch in `makescape/orcharness` before opening the draft, and update the pin if the packaging change lands at a different SHA. Use an orcli revision with the native packager and both prebuilt installers, plus an Orcharness revision with the native `scripts-package.ts` and bridge builder. The client also records its own locked `orcharness-rpc` revision. The installed daemon must speak that client's protocol even when the daemon's source commit and the library pin differ.

Once the workflow file is on the default branch, dispatch the pair explicitly. The orcli commit must be on the selected branch and contain the packager and acceptance scripts. The Orcharness commit must be on a branch of the public upstream repository. See the [GitHub dispatch requirements](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#workflow_dispatch).

```bash
gh workflow run native-release.yml --repo makescape/orcli --ref "$ORCLI_BRANCH" \
  -f orcli_sha="$ORCLI_SHA" -f orcharness_sha="$ORCHARNESS_SHA"
```

The jobs use the official Orcharness bridge, the native packages, and the shipping `install.sh --no-link` or `install.ps1 -NoPath` in a disposable install. The installer reads both packages from a local `file://` mirror and verifies their checksums. The smoke checks the installed CLI version, the exact daemon build and RPC protocol, and the completed JSON result of a real CLI turn against an executable Codex fixture. On Windows orcli starts the native daemon with `--stdio`. On macOS orcli connects to the daemon's Unix socket and shuts it down after the test. The fixture has no provider account or network calls. The disposable data folder disables the Python environment download and engine sandbox, as in the Orcharness package test. The Claude bridge is verified as a packaged file.

## Consume the staged assets

Use the run with both native jobs successful at the intended pair of commits. Each target has a separate `native-release-<target>-attempt-<n>` artifact. If failed jobs were rerun, select the successful attempt for each target.

```bash
gh run download "$RUN_ID" --repo makescape/orcli \
  --name "native-release-$TARGET-attempt-$ATTEMPT" --dir "staged/$TARGET"
```

- `provenance.json` records both full source SHAs, the locked RPC dependency SHA, the workflow run and attempt, the target and toolchain, and the file digests.
- `smoke.json` records the installed CLI version, running harness build, RPC protocol and transport, and completed turn result.
- `orcli/` contains the target archive and its `SHA256SUMS`. Put each target's directory under the matrix directory expected by `scripts/package-release.sh --assemble`. Add the ordinary Linux x86_64 package from the same orcli revision before assembly. That command checks the archives and creates the combined checksums and installers.
- `orcharness/` contains `orcharness-kernel-<target>.tar.gz`, the extracted `orcharness-kernel-<target>.json`, and their `SHA256SUMS`. Pass the successful native archives to `bun scripts-release.ts prepare vX.Y.Z --out <new-directory> <archive>...` in the Orcharness checkout when `vX.Y.Z` points to the proven Orcharness commit. The preparation command validates each archive against that tag and emits a shared checksum file. Include the Linux archive from the same commit when assembling all targets.

The workflow stages these files as Actions artifacts. Release publication is a separate release-manager operation. Keep DEV-TOAUTH-90 open until the native jobs have passed and suitable assets from both repositories are public.
