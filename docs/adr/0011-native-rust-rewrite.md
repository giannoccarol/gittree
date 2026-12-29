# ADR-0011 — Native rewrite in Rust with GPUI

- Status: accepted
- Date: 2026-12
- Supersedes: ADR-0008 (TypeScript adoption) once the cutover below is complete

## Context

GitTree is an Electron application: about 13,000 lines of TypeScript in the
main process, 19,000 in the renderer and 9,700 lines of CSS. The product owner
decided to rewrite the whole application in Rust, user interface included.

Three shapes were considered:

1. Tauri with the current TypeScript renderer: only the backend moves.
2. Tauri with a Rust/WASM renderer: Rust logic, but still a webview.
3. A native application on GPUI: no webview, no JavaScript and no CSS.

## Decision

GitTree becomes a native GPUI application (option 3), written from scratch in
a Cargo workspace at the repository root:

- `crates/gittree-core` — domain models, input validation, Git execution, the
  per-repository queue and every Git capability. No UI and no network client.
- `crates/gittree-services` — repository workspace, credential vault, hosting
  providers, AI, agent sessions, updates and diagnostics.
- `crates/gittree-app` — the GPUI composition root, theme, localization and
  views.

Dependencies point one way: `app -> services -> core`.

The earlier decisions that describe behavior stay in force and are ported, not
redesigned: the operation queue (ADR-0001), validation of untrusted input
(ADR-0002 and ADR-0004, now at the public API of `gittree-core`), agent
sessions (ADR-0005), local-first AI (ADR-0007) and graph snapshots (ADR-0010).
Repository content stays untrusted data even without a renderer process.

Git keeps running through the installed `git` binary with argv arrays, never a
shell string, so hooks, credentials and configuration behave as they do today.

Persisted user data (registered repositories, settings, agent tasks) is read
from the existing locations. Secrets encrypted by Electron `safeStorage` are
not assumed to be readable; the user may have to sign in again.

## Sequence

The Electron application stays in the tree and keeps working until the native
one covers its features. The TypeScript sources, the npm toolchain and the
rules that protect them are removed in one separate, final cutover step.

## Consequences

- The IPC bridge, the preload and the Content Security Policy disappear; their
  validation rules move to typed Rust interfaces.
- The CSS and the DOM components are rebuilt as GPUI views. The design tokens
  carry over, but the result is not pixel-identical.
- The Node test suite cannot run against the new code. Its cases are the
  specification for the Rust tests.
- electron-builder stays, only to wrap the finished program: 1.x clients accept
  an update only with the same file names, installer identity and manifests.
  Signing on macOS and the updater inside the program are our own.
- The version stays in `package.json`, where semantic-release writes it; the
  build reads it from there.
- Windows and macOS must be verified on their own machines before a release.
