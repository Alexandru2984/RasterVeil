# Storage

## In the browser (local first)

### Project library

The library lives in the IndexedDB database `rasterveil`:
- `projects` holds the metadata: name, size, dimensions, timestamps, PNG thumbnail, and an autosave flag.
- `data` holds the `.rvl` bytes as Blobs.

Writes use one transaction per project, so a project is never half-written.

### Autosave

- Unsaved documents are snapshotted at a configurable interval (default 2 minutes). Snapshots are skipped while a session is open and when nothing changed since the last snapshot.
- Snapshots are marked `autosave`. On the next start, the app offers to recover them.
- An explicit save turns the snapshot into a regular project.

### Quota

- `navigator.storage.estimate()` is shown in the Projects dialog.
- The app requests persistent storage (`navigator.storage.persist()`) so the browser does not evict the library.
- `QuotaExceededError` is reported with a clear message and never loses the open document.

### Preferences

Preferences are kept in `localStorage` (`rasterveil.prefs`). Signed-in users can sync them through the API.

### Offline

`sw.js` behaves as follows:
- It caches the app shell and the hashed assets.
- Navigations are network-first, with a cached fallback.
- `/api/`, `/health` and `/ready` are never cached.

## On the server (optional cloud)

### Projects

Projects are immutable versions:
- `projects` holds one row per project: owner, title, dimensions, current version, total size, thumbnail key.
- `project_versions` holds one row per upload: version number, storage key, SHA-256, size.

### Object storage

Objects are stored on a filesystem volume (`/data/storage`):

```text
projects/{project_id}/{version_id}.rvl
projects/{project_id}/thumb-{uuid}.png
```

Only the server generates keys, and every key is validated against this pattern, so no user input ever reaches a path. The storage layer sits behind a small interface (stage, commit, open, delete), so an S3-compatible backend such as Cloudflare R2 can be added without touching the handlers. That backend is not implemented: the filesystem volume is the supported backend.

### Upload pipeline

1. The upload streams to a temporary file. The size limit is enforced while streaming, and the SHA-256 is computed on the way.
2. The server checks the SHA-256 against `X-Content-SHA256` (end-to-end integrity).
3. The server validates the container with the engine's own reader, then extracts the embedded thumbnail. This runs off the async runtime, with at most 2 uploads in parallel.
4. A transaction then:
   - locks the project row;
   - checks `X-Base-Version`, returning 409 `version_conflict` if another device saved first;
   - checks the quota;
   - inserts the version;
   - prunes versions beyond the retention limit (20 by default);
   - updates the totals.
5. The file is `fsync`ed and renamed into place *before* the transaction commits. If the commit fails, the file is removed.

### Deletion

Deleting a version, a project or an account enqueues the storage keys in `storage_deletions`, inside the same transaction. A worker deletes the files, and the maintenance task retries failures. Rows and files therefore never disagree permanently.

### Quotas

| Limit | Default |
|---|---|
| Storage per user | 1 GiB |
| Projects per user | 500 |
| Upload size | 95 MiB (under the CDN's request limit) |
