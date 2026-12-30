# ADR-0012 — The changes follow the files instead of a timer

- Status: accepted
- Date: 2026-12

## Context

While the changes were on screen, GitTree read the working tree every two
seconds: `git status`, `git diff --cached` and the times of the changed files,
also when nothing happened. A new file appeared after up to two seconds, and a
large repository kept Git at work all the time.

## Decision

The system tells when files change (`gittree-core/src/git/watch.rs`, with the
`notify` crate that GPUI Component already brings along). Git stays the only
source of what changed: a notice only says that it is worth asking.

- The watch lives while the changes of a repository are on screen, and ends
  with them. While the window is in the background, notices are ignored: it
  reads everything again when it gets the focus.
- What Git ignores is not watched on Linux and not counted elsewhere, so that a
  build does not cause work. In the Git folder only the index, `HEAD` and the
  heads of the operations count.
- A burst becomes one notice: after 80 ms of silence, or 400 ms. The next one
  comes 0.9 s after the first event at the earliest, and never sooner than four
  times what the last reading took.
- The readings that follow a notice use `--no-optional-locks`. They come at the
  moment in which another program works on the repository, and must not make its
  commands fail on a locked index.
- Linux needs one watch for each folder, shared by all programs. With more than
  12,000 folders, on a network disk or when the system refuses, GitTree goes
  back to a reading every two seconds.
- Every thirty seconds the changes are read anyway: a rule about what to ignore
  may change outside the repository.

## Consequences

- A change is on screen after about 0.2 s, and nothing runs while nothing
  happens.
- Notices of the system differ: Linux names single files, macOS and Windows
  watch the whole tree and may report more than what happened. A notice too many
  costs one reading.
- Each reading still takes its turn in the queue of the repository (ADR-0001).
