# ADR-0008: Browser storage

**Status:** accepted

## Context

The editor is local first: projects and autosaves must persist without an account, and must work offline.

## Decision

- Projects live in IndexedDB: metadata with thumbnails in one store, `.rvl` Blobs in another, written in one transaction.
- Autosave snapshots are records with a flag.
- The app requests persistent storage and shows the usage estimate.
- Preferences live in `localStorage`.

## Alternatives

| Alternative | Why not |
|---|---|
| Origin Private File System | Good for large files, but uneven support for synchronous access handles outside workers, and no indexing |
| Cache Storage | Not meant for user data |
| Account-only cloud storage | Contradicts local first and privacy |

## Trade-offs

Browser quotas vary, and browsers can evict data without the persist grant. Users are told when storage is full, and export remains available.

## Consequences

The cloud is purely optional, and the server never sees images that the user did not explicitly upload.
