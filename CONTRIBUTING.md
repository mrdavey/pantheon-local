# Contributing

For a bug, open an issue with your OS, agent CLI version and steps to reproduce. Remove tokens, prompts and private repo paths from logs.

Build the React assets as described in the README. Run the Rust checks from the repository root.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --bins --examples
cargo test --locked
```

For dependency reviews, run `cargo deny --locked check advisories sources` with cargo-deny installed and `npm --prefix web audit`. Both checks need access to current advisory data.

The default suite uses temporary Git repos and compiled fixture agents. The terminal launch test uses the system `script` and `stty` commands (included with macOS and available in util-linux and coreutils on Linux). To run the desktop and mobile workbench tests, install Chrome or Chromium with a matching ChromeDriver and run the command below. Set `CHROME_BIN` and `CHROMEDRIVER` when the executables are outside their standard locations.

```sh
cargo test --locked --test workbench -- --ignored --test-threads=1
```

For live qualification, set `SWARM_NATIVE_PROFILES` to your profiles file, `SWARM_NATIVE_COORDINATOR` to a profile name and `SWARM_NATIVE_WORKERS` to comma-separated worker names. Run `cargo test --locked --test native native_smoke -- --ignored --nocapture` to use those accounts. Set `SWARM_NATIVE_BROWSER` to the Chrome executable for the quote tracker scenario. [Adapter contract](docs/architecture.md#native-adapters)

## Release archives

Pushing a `vX.Y.Z` tag matching `Cargo.toml` publishes the macOS archive and its SHA-256 checksum to GitHub Releases. To build a release locally on Linux or macOS, check out the desired tag, install the build tools listed in the README, and run these commands from the repository root.

```sh
./scripts/package.sh
./scripts/ci/verify-package.sh
```

The archive and checksum are in `bin/`. Verification checks the SHA-256 digest and archive filename before extracting the archive and running its bundled end-to-end and experiment tests. Packaged guides keep links to included files local and link to other source files at the matching release tag.

### Local macOS release

Complete these steps for every release tag, including tags that exist only locally.

1. On macOS, build the exact tagged commit in a clean checkout with the two commands above. Use a temporary worktree when the active checkout has edits or its release binary is the installed CLI.
2. Keep the verified archive, SHA-256 file and extracted bundle together in `releases/<tag>/`. Check the retained archive against its checksum and confirm the extracted `swarm --version` matches the tag.
3. Update the installed `swarm` and the command used by the existing Pantheon Local app launcher from that bundle. Verify the CLI on `PATH` and the launcher's target both resolve to the verified binary or a byte-identical copy. Restart an idle service on its existing address and verify it serves the tagged workbench. If a restart would interrupt a run, report that it is pending.
4. After verification, move superseded Pantheon Local release folders, archives, checksums and stale release links in `releases/` and `bin/` to Trash. Inspect the entries first. Preserve the current release, Git tags, user data and any files still needed by an active run or for recovery. Remove the temporary build checkout after the handoff.

## CI selection

Pull requests and pushes to `main` start a small selection job. It compares the checked-out tree (the merge result for a PR) with a successfully checked base on `main`. If that base is pending or failed, CI includes changes since the most recent verified ancestor it can find. Without a verified comparison it selects the full set. New commits to a PR cancel its superseded run.

CI discovers Cargo tests and examples in both standard layouts (`tests/name.rs` or `tests/name/main.rs`, and the corresponding `examples/` paths). Files under a target's directory belong to that target. The ownership and dependency rules in `scripts/ci/targets.py` also describe shared Rust modules, the daemon, fixture executables, the frontend, and platform-specific packaging.

| Changed input | What runs |
| --- | --- |
| Documentation or repository metadata | Selection only |
| Example recipe or profile JSON | Parse the changed sample |
| React source, styles, or web dependencies | Vite production build and headless Chrome smoke check on Linux |
| One or more integration tests | Format, lint and run those targets. Build the fixtures they launch. |
| Standalone Cargo example | Format, lint, build and test the example, plus any suites that use it |
| Shared test module or executable fixture | Check the targets that compile the module or launch the fixture |
| Production daemon source | Build and lint the binary and run its unit, integration, and workbench consumers |
| macOS launcher | Build, extract and verify the macOS archive |
| Release workflow | Verify the macOS archive and test the publication commands offline |
| Shared packaging scripts | Verify archives on Linux and macOS |
| CI policy, removed Cargo target, or unknown input | Full coverage |

Mixed edits take the union of the affected targets on each platform. Node setup and embedded web assets are selected separately. For example, changes to `tests/service.rs` and `tests/e2e.rs` run those two suites with the fixture agent. The workbench tests also need a built web bundle. Signed-in native qualification stays opt-in.

To inspect the selection for committed changes without contacting GitHub, run `python3 scripts/ci/checks.py explain BASE` from the repository root, replacing `BASE` with a comparison commit. The Actions selection log shows the same target lists. When adding cross-directory source imports or changing which fixture a suite launches, update `SHARED` or `FIXTURES` in the target model and cover the relationship in `tests/ci.rs`. New integration targets conservatively depend on all example executables until their fixture requirements are declared.

CI reuses a successful command from the last 20 runs when its selected targets, input files, workflow, runner and tool versions match. A later failure or missing evidence runs the command. A fresh runner builds fixtures needed by a pending test even if the earlier build passed. GitHub caches the web bundle separately.

For a release tag, the selector reuses green main CI for the tagged commit or waits up to ten minutes for a known active run. Tags qualify the full daemon-backed browser suite, including changes previously checked by the frontend job alone. An unverified tag also runs the missing Rust checks. The package job builds and verifies the macOS archive. The publisher downloads that job's artifact by ID, checks its digest and rechecks the archive against its checksum. Only that pair is published.

Run `cargo test --locked --test ci` with Python 3 and Node.js available to check the selection rules and exercise the release commands with a local stand-in for GitHub.

To connect another coding harness or contribute a built-in integration, follow the [agent adapter guide](docs/agent-adapters.md).
