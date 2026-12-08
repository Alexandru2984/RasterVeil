# Memory management

The WebAssembly heap can only grow, and browsers kill tabs that exceed their limits. The engine therefore accounts for memory explicitly and fails gracefully.

## Accounting

`engine-core::memory::MemoryTracker` keeps atomic counters by category: tiles, masks, working buffers, history, and composite cache.

- Tiles register on allocation and unregister on drop.
- Working buffers (`ImageBuf`) register on creation.

## Budget

- The engine worker sets a budget of 35 % of `navigator.deviceMemory` (4 GB is assumed when the browser does not report it), capped at 2.5 GiB because wasm32 memory is limited to 4 GiB. Users can override it in **Preferences ▸ Performance**, up to 3 GiB.
- Before large allocations (new or opened documents, resampling, canvas resizes, filters), callers use `check_budget` and receive `OutOfMemory`. The UI shows the error as a recoverable message: the operation is refused and nothing is lost.

## Sharing

Copy-on-write tiles (ADR-0002, ADR-0004) mean that the following cost only the tiles that diverge:
- duplicated layers;
- history entries;
- smart-object sources;
- the project-save path, which writes tiles shared between layers only once.

## Bounded caches

| Cache | Bound |
|---|---|
| Composite cache | Byte budget with LRU eviction (visible tiles are pinned) |
| History | Its own budget; the oldest entries are dropped first |
| Font registry | Fonts capped at 64 MiB each. In the UI, user fonts are capped at 32 MiB |

## Decode limits

The decoders enforce:
- maximum width and height (30 000 px);
- a maximum pixel count;
- a decoder allocation limit.

These limits apply before any pixel buffer is allocated.
