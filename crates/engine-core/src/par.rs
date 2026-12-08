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

/// Computes every row of `dst` in parallel: `f(y, row)` receives the
/// document row `y` as premultiplied RGBA f32 (`dst.rect.w * 4` values).
pub fn for_each_row(dst: &mut ImageBuf, f: impl Fn(i32, &mut [f32]) + Sync + Send) {
    let (y0, w) = (dst.rect.y, dst.rect.w.max(0) as usize);
    if w == 0 {
        return;
    }
    dst.data
        .par_chunks_mut(w * 4)
        .enumerate()
        .for_each(|(i, row)| f(y0 + i as i32, row));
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
