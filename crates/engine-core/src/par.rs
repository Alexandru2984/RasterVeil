//! Data parallelism (rayon).
//!
//! Work is split along independent rows or tiles, and each output value is
//! computed with exactly the arithmetic of the sequential code. Results are
//! therefore identical with any number of threads.
//!
//! Natively rayon uses a thread per core. In the browser, the multithreaded
//! WebAssembly build runs a pool of Web Workers on shared memory
//! (wasm-bindgen-rayon). The single-threaded build has no threads, and rayon
//! then runs everything on the calling thread.

pub use rayon::prelude::*;

use crate::buffer::ImageBuf;

/// Number of threads parallel work is spread over.
pub fn threads() -> usize {
    rayon::current_num_threads()
}

/// Below this many pixels work stays on the calling thread: handing it to
/// the pool costs more than it saves, and in the browser waking a worker
/// adds latency that small, frequent jobs (brush dabs) would feel.
pub const MIN_PARALLEL_PIXELS: usize = 1 << 15;

/// Whether work over `pixels` pixels is worth spreading over the pool.
pub fn worth_it(pixels: usize) -> bool {
    pixels >= MIN_PARALLEL_PIXELS && threads() > 1
}

/// Calls `f(index, row)` for every `row_len`-long row of `data`, in
/// parallel when `worth_it(pixels)`.
pub fn rows_mut<T: Send>(
    data: &mut [T],
    row_len: usize,
    pixels: usize,
    f: impl Fn(usize, &mut [T]) + Sync + Send,
) {
    if row_len == 0 {
        return;
    }
    if worth_it(pixels) {
        data.par_chunks_mut(row_len)
            .enumerate()
            .for_each(|(i, row)| f(i, row));
    } else {
        data.chunks_mut(row_len)
            .enumerate()
            .for_each(|(i, row)| f(i, row));
    }
}

/// Computes every row of `dst`: `f(y, row)` receives the document row `y`
/// as premultiplied RGBA f32 (`dst.rect.w * 4` values).
///
/// Keep heavy per-pixel loops in a function called from `f` rather than in
/// the closure itself: a function's reference arguments are known not to
/// alias the output row, while values captured by the closure are reloaded
/// on every pixel (measured 20-35 % slower).
pub fn for_each_row(dst: &mut ImageBuf, f: impl Fn(i32, &mut [f32]) + Sync + Send) {
    let (y0, w) = (dst.rect.y, dst.rect.w.max(0) as usize);
    let pixels = dst.data.len() / 4;
    rows_mut(&mut dst.data, w * 4, pixels, |i, row| f(y0 + i as i32, row));
}

/// Runs `f` on a dedicated pool of `n` threads, so tests and benchmarks can
/// compare thread counts. Fails where threads cannot be created (the
/// single-threaded WebAssembly build).
pub fn with_threads<R: Send>(
    n: usize,
    f: impl FnOnce() -> R + Send,
) -> Result<R, rayon::ThreadPoolBuildError> {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(n).build()?;
    Ok(pool.install(f))
}
