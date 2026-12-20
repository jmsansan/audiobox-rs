# Repository instructions

audiobox is a dependency-free Rust audio library published on crates.io. Use English
for code, documentation, diagnostics and commit messages. The open issues, by
milestone, are the plan; the README says what works and what does not.

## Principles

- **Safe Rust, no dependencies.** `unsafe` is forbidden (`#![forbid(unsafe_code)]`)
  and `[dependencies]` stays empty. A dependency, even an optional or a dev one, needs
  the owner's approval.
- **Determinism.** The same input and options give the same samples and bytes on
  every platform, WebAssembly included. Rendered paths use the crate's own
  `crate::math` series instead of `sin`, `exp` or `powf`, randomness is seeded, and
  nothing depends on clocks, hash-map order or thread timing. Tests render twice and
  in chunks and compare.
- **Real time.** Whatever runs in a render callback (`Synth::fill`, mixer renders,
  voices) allocates nothing and takes no locks: memory and tables are prepared with
  the object. The `tests/*_alloc.rs` suites prove it with a counting allocator; extend
  them when a new instrument, effect or voice joins a callback path.
- **Bounded input.** Text, files and banks from untrusted sources have limits that
  fail with `ErrorCode::LimitExceeded` before any large allocation. Score errors carry
  a stable code, a message and the line and column they come from.
- **Features compile alone.** Every feature builds and passes clippy on its own; code
  shared by two features lives in a module enabled by either.
- **Own designs.** Algorithms come from papers, standards, our own measurements and
  permissively licensed sources that are credited. Do not read or adapt code from
  GPL or AGPL projects (Strudel, TidalCycles, SuperCollider and the like), even to
  "see how they did it". Bundled third-party code keeps its licence file and a
  notice next to it, as `src/synth/NOTICE-FM.md` does.
- **No media in the package.** Tests synthesize their audio or read
  `tests/fixtures`, which does not ship; `scripts/check-package.py` enforces the
  distribution's contents and size. The crate ships no samples, presets taken from
  products or patch banks.
- **Claims are measured.** An assistant cannot hear. Every audible claim, such as no
  clicks, pitch within a cent or a loudness, is backed by a test or a measurement in
  `docs/`. A new or changed sound is released only after the owner has listened to
  it; until then it is marked as measured, not approved.

## Validation

Run what CI runs before asking for review:

- `cargo fmt --check`
- `cargo clippy --locked --offline --all-targets -- -D warnings`, then with
  `--all-features` and with each of `--features synth`, `voice`, `mixer`, `music`,
  `events` and `file-stream`
- `cargo test --locked --offline`, `cargo test --locked --offline --all-features` and
  `cargo test --locked --offline --release --all-features`
- `RUSTDOCFLAGS=-D warnings cargo doc --locked --offline --no-deps --all-features`
- `cargo package --locked --offline`

CI also runs `scripts/check-package.py`, the minimum Rust version (1.85) and the
determinism suites under WebAssembly; add a new suite that checks deterministic
output to the `webassembly` job's list. Commit `Cargo.lock`.

## Documentation

A capability changes its module documentation (the reference for text formats), the
README, a page in `docs/` when it needs more than a paragraph, and `CHANGELOG.md`
under Unreleased. Public struct fields and enum variants that break literals or
matches go under "Changed" with the way to keep compiling. Doc examples are tested;
keep them short and runnable.

## Workflow

- One branch and one pull request per issue, named `<number>-<slug>`, with
  `Closes #<number>`. The pull request lists the commands that were run with their
  results, and what was not verified.
- Never push to `main` or force-push.
- When an issue leaves a design choice open, write the options with examples and a
  recommendation in the issue before building, unless the owner has already decided.
- Review: a read-only reviewer (an agent that edits nothing) reads
  `git diff main...HEAD` and answers GO or NO-GO with findings at `file:line`. Fix the
  findings, review again, and record the verdict in the pull request.
- After a GO and green CI, the agent that did the work merges with
  `gh pr merge --merge --match-head-commit <sha>`. Releases (tag, GitHub release,
  `cargo publish`) follow the changelog once the owner has listened to what is new in
  sound.
