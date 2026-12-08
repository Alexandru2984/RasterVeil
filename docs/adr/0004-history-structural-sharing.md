# ADR-0004: History by structural sharing

**Status:** accepted

## Context

Undo must be unlimited in practice, cheap for small edits, and correct for every operation type, including layer tree changes and canvas resizes.

## Decision

Every mutation runs in a transaction. The history entry stores the *before* and *after* copies of only the touched layer records, ordering, selection and canvas properties. Layer clones are shallow, because tiles are `Arc`-shared copy-on-write, so an entry retains exactly the modified tiles. Memory retained only by history is measured, and the oldest entries are dropped beyond the budget.

## Alternatives

| Alternative | Why not |
|---|---|
| Command pattern with inverse operations | Every operation would need a hand-written, exact inverse. This is error-prone for filters and impossible for lossy operations without snapshots anyway |
| Full document snapshots | Prohibitive memory use |

## Trade-offs

A full-canvas filter retains the before-tiles of the whole layer. That is inherent to undo and bounded by the budget.

## Consequences

- Any new operation gets correct undo for free by running inside `begin`/`commit`.
- Preview sessions reuse the same mechanism: roll back, then reapply.
