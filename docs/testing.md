# Testing

Brevduva has four kinds of checks. CI runs the first three on every pull request (see `.github/workflows/ci.yml`);
the window checks are partly run by CI and partly by hand.

| Kind | Where | Run with | Needs |
| --- | --- | --- | --- |
| Rust tests | inside each crate (`#[cfg(test)]`, `tests/`) | `cargo test -p <crate>` | nothing; some need the test servers or a model file (below) |
| Node tests | `ui/test/`, `src-tauri/notice/test/`, `scripts/test/` | `pnpm test` | Node only |
| Conformance | `adapters/http/conformance/` | `node adapters/http/conformance/compare.mjs` | the test servers, a debug build of `brevduva-http` |
| Window checks | `src-tauri/checks/` | see below | a bench or debug build of the app |

Before a pull request, also run `cargo fmt --all`, `pnpm version:check`, `pnpm typecheck` and `bash scripts/check-core.sh`
([CONTRIBUTING.md](../CONTRIBUTING.md#before-opening-a-pull-request)).

## The test servers

`testing/docker-compose.yml` starts throwaway servers on local ports: Dovecot (IMAP, ManageSieve), Mailpit (catches
what is sent) and Radicale (CalDAV, CardDAV). Everything is kept in memory, so nothing touches a real server.

```bash
pnpm test:up      # start
pnpm test:down    # stop
```

## Rust tests

```bash
cargo test --workspace
```

Tests that need more than the code are marked `#[ignore]` with the reason, and run with `-- --ignored`:

- "needs the test stack's Dovecot": start the test servers first.
- "needs a model file": set `BREVDUVA_TEST_MODEL` to the path of a GGUF model.

CI runs the ones that need the test servers after the conformance comparison. With the test servers up (and nothing
else on their ports), one at a time because some share a test user:

```bash
cargo test -p brevduva-core --lib -- --ignored --test-threads=1 live_sync:: live_shared::
cargo test -p brevduva-mail --lib -- --ignored --test-threads=1 notify::tests::dovecot_takes_the_shared_namespaces notify::live::
cargo test -p brevduva-sieve --lib -- --ignored --test-threads=1 managesieve::
cargo test -p brevduva-dav --lib -- --ignored client::live::
```

A test switched off for want of a file or a variable says "skipped" when it is run without it, instead of passing
silently.

CI uses `--profile ci` (release optimisation without LTO), which is much faster to build than `--release`. CI also
packages and starts the app from that same build (`BREVDUVA_PROFILE=ci`, so `stage.mjs --bundle`, the start checks and
`bundle-contents.sh` use `target/ci`), so the tests only compile the test programs on top of it. The release itself is
always built with `release`.

On GitHub's runners (pull requests) CI starts from the Rust build `warm-cache.yml` saves after each merge to main;
runners kept between jobs keep their own build folder and use no cache. `scripts/test/workflows.test.ts` checks that the two
workflows still build the same things under the same cache keys.

The quick checks job also runs `scripts/check-core.sh` (the core has no HTTP, Tauri or UI dependencies), so that rule
fails within a minute. It also checks the Rust code's layout (`cargo fmt --all --check`, with
`rustfmt.toml`): run `cargo fmt --all` before committing. Clippy runs in the Linux package job and fails it on any
warning. Known security problems in the npm packages and Rust crates are checked by `audit.yml`: weekly, and when
`pnpm-lock.yaml` or `Cargo.lock` changes.

## Node tests

`pnpm test` runs three folders with Node's own test runner (`node --test`, TypeScript by stripping types):

- `ui/test/`: logic from `ui/src/` that doesn't need a browser (calendar drag, shortcuts, fuzzy search…), and in
  `ui/test/components/` some of the UI's screens, rendered (`pnpm test:components`).
- `src-tauri/notice/test/`: the window's update notice and the 0.11 updater it came from.
- `scripts/test/`: the build and release tooling (`version.mjs`, the Rust version pin, the tray icons, the build folder, the workflows'
  caches).

## Conformance

`compare.mjs` holds the routes to Brevduva's own reference answers, recorded in `adapters/http/conformance/recorded/`.
Run it when you change how the core answers the UI:

```bash
pnpm test:up
cargo build -p brevduva-http
node adapters/http/conformance/compare.mjs
```

[adapters/http/conformance/README.md](../adapters/http/conformance/README.md) explains what is recorded, why, and how to update the answers.

## Coverage

CI's "Coverage (report only)" job runs the Rust tests, the ones that need the test servers and the conformance
comparison on a build that records what runs (`-C instrument-coverage`), and the Node tests, screens included. It puts
how many lines each crate and UI folder has covered in the run's summary (`scripts/coverage.mjs`, from LCOV files of
LLVM's and Node's coverage). The tests themselves don't count: a Rust file is cut at its `#[cfg(test)]` line, and the
fake servers and test kits (`fake_*.rs`, `live_*.rs`, `scripted.rs`, `testkit.rs`) are left out. The job fails
nothing, and "CI passed" doesn't wait for it.

`pnpm test:coverage` shows the same for the UI's `.ts` files on your own machine.

## Window checks

The app has no WebDriver (WKWebView doesn't offer one). Instead, a debug build, or a release build with
`--features bench`, runs the script named in `BREVDUVA_SPIKE_SCRIPT` inside the window each time the page is ready.
Other switches:

- `BREVDUVA_SPIKE_DATA`: a data folder of its own. Only ever point it at a **copy** of a real one.
- `BREVDUVA_SPIKE_DOWNLOADS`: save downloads without asking.

From `src-tauri/`:

```bash
BREVDUVA_SPIKE_SCRIPT=checks/popout-and-look.js cargo run
```

CI runs two of them on every system, on the `ci` build (`BREVDUVA_PROFILE`; without it they look in `target/release`):

- `node src-tauri/checks/smoke.mjs`: a bench build starts on an empty data folder and draws its window (on Linux under
  `xvfb-run -a dbus-run-session`).
- `bash src-tauri/checks/bundle-contents.sh`: the packages carry no PostgreSQL and no Node.

The others (`views.js`, `themes.js`, `capture-themes.mjs`, `heavy-screens.js`, `notifications.js`, …) are run by hand;
each starts with a comment saying what it checks and how to run it. `src-tauri/linux/run.sh` runs them on Linux in a
container with a virtual display. Checking an update end to end is described in [releasing.md](releasing.md).
