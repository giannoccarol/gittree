# GitTree engineering instructions

These instructions apply to the entire repository.

## Two codebases until the cutover

GitTree 2 is the native Rust program in `crates/` (ADR-0011). GitTree 1.x, the Electron application in `src/`, stays in the tree as the reference for behavior and is removed in one separate step. New features go only into `crates/`; `src/` receives fixes at most.

## Rust rules

- Dependencies point one way: `gittree-app -> gittree-services -> gittree-core`. The core knows neither the network nor the interface.
- Start Git with separate arguments, never through a shell. Validate paths, refs, remotes and URLs at the public API of `gittree-core`.
- Every operation of a repository goes through its queue (ADR-0001).
- Never block the interface: Git, files and network run on background threads, and a late answer for something no longer shown is dropped.
- `unsafe` is denied. Clippy stays without warnings and `cargo fmt` without differences.
- Every text exists in `assets/locales/en.json` and `it.json`.
- Colors, radii and sizes come from `theme.rs`.
- Tests use real temporary repositories; the screen tests draw the real window without a display.
- Code for one system must also compile when it is not the one in use: CI builds Linux, Windows and macOS.
- Keep GitTree local and privacy-first: no telemetry, repository upload or automatic diagnostics upload.
- File names, installer identity and update manifests follow `docs/RELEASING.md`: 1.x clients depend on them.

Before a checkpoint run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.

The sections below apply to `src/` only, except the change workflow and the skills.

## Product invariants (1.x)

- Keep the stack vanilla: TypeScript with strict typing, Electron and the native DOM — no framework, no bundler.
- The ADR-0008 migration is complete: every module under `src/` is `.mts` except `src/renderer/i18n.js`, the documented classic-script exception carrying translation resources. New source files are `.mts` with `strict` typing; never add new `.js` under `src/`.
- Preserve the named `window.gitTree` API. Never expose a generic public IPC invoke method.
- Preserve registered-repository validation, the per-repository Git queue and `{ error }` IPC envelopes. Their runtime shape is frozen; type them from `src/shared/` without changing it.
- Keep GitTree local and privacy-first: no telemetry, repository upload or automatic diagnostics upload.
- Treat `CONTEXT.md` and the ADRs in `docs/adr/` as architectural constraints.

## TypeScript migration rules (ADR-0008)

- Never mix a `.js`→`.ts` conversion with a behavior change in the same commit; conversions are behavior-preserving renames plus types only.
- Never mix architectural cleanup (extractions A1–A8 of the migration plan) with a TS conversion; sequence them refactor-first for domains being restructured, types-first for shared contracts.
- The typecheck must stay at zero errors: never reintroduce `any`, silence diagnostics or lower `npm run typecheck` below 0.
- Shared IPC contracts, bridge types and domain models live in `src/shared/`; main, preload and renderer import them from there.

## Required project skills

- Use `.agents/skills/gittree-vanilla-architecture/SKILL.md` for architecture work, refactors, new modules, renderer components, dependency boundaries or maintainability reviews.
- Use `.agents/skills/gittree-test-engineering/SKILL.md` for test strategy, fixtures, coverage, Electron E2E, performance checks or flaky-test work.
- Also use `.agents/skills/gittree-design-system/SKILL.md` for every renderer-facing UI or CSS change.
- Also use `.agents/skills/gittree-release/SKILL.md` for release, packaging, signing or updater work.

Read every selected `SKILL.md` completely before changing files. Read only the referenced resource needed for the task.

## Architecture rules

- Keep `src/main/main.js` as composition and lifecycle code. Put behavior in cohesive domain modules.
- Register IPC by domain. Validate untrusted input at the IPC seam before calling domain code.
- Keep `GitService` and `HostingService` as stable public facades; deepen their internal modules instead of widening public APIs.
- Give each renderer component one complete UI responsibility. For new or extracted components, prefer explicit `mount`, `update` and `destroy` lifecycle methods.
- Inject bridge, translation, storage, dialogs and callbacks through constructors or factories. Do not add dependencies on `window.app`; access globals only in renderer composition roots.
- Prefer a deep module with a small interface over several forwarding wrappers.
- Keep domain state outside DOM nodes. Render from explicit state and make cleanup of listeners, timers and subscriptions deterministic.
- Use `textContent` for plain text and the shared HTML encoder only when markup is required.

## Change workflow

1. Map the current public behavior and applicable ADRs.
2. Add characterization tests before moving risky behavior.
3. Make one coherent, behavior-preserving extraction at a time.
4. Run the narrowest relevant tests while iterating, then `npm run quality` before checkpointing.
5. Keep intermediate commits focused, independently revertible and described with Conventional Commits.

Do not mix architectural cleanup with new product features. If a change needs a public contract change, stop and document the decision first.
