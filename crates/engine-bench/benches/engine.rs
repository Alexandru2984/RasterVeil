//! Native engine benchmarks. Run: `cargo bench -p engine-bench`.
//! Results are recorded in docs/performance/benchmark-results.md.

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use engine_bench::{layered_document, layered_document_depth, noise_f32_buf, noise_rgba8};
use engine_core::buffer::ImageBuf;
use engine_core::geom::IRect;
use engine_core::pixel::BitDepth;
use engine_render::composite::{CompositeOptions, composite_region};
use std::hint::black_box;
use std::time::Duration;

fn composite(c: &mut Criterion) {
    let mut g = c.benchmark_group("composite");
    for &(size, layers) in &[(1024u32, 4usize), (2048, 4), (2048, 8)] {
        let doc = layered_document(size, size, layers);
        let rect = IRect::new(0, 0, size as i32, size as i32);
        g.throughput(Throughput::Elements(u64::from(size) * u64::from(size)));
        g.bench_with_input(
            BenchmarkId::new(format!("{layers}_layers"), size),
            &doc,
            |b, doc| {
                b.iter(|| {
                    composite_region(black_box(doc), rect, &CompositeOptions::default())
                        .expect("composite")
                });
            },
        );
    }
    // A 1920×1080 viewport-sized region of a large document.
    let doc = layered_document(4096, 4096, 4);
    let view = IRect::new(1000, 1000, 1920, 1080);
    g.throughput(Throughput::Elements(1920 * 1080));
    g.bench_function("viewport_1080p_of_4096_4_layers", |b| {
        b.iter(|| {
            composite_region(black_box(&doc), view, &CompositeOptions::default())
                .expect("composite")
        })
    });
    g.finish();
}

fn filters(c: &mut Criterion) {
    let mut g = c.benchmark_group("filters");
    let size = 1024u32;
    let rect = IRect::new(0, 0, size as i32, size as i32);
    let buf = ImageBuf::from_rgba8(rect, &noise_rgba8(size, size, 3)).expect("buffer");
    g.throughput(Throughput::Elements(u64::from(size) * u64::from(size)));
    for sigma in [2.0f32, 8.0, 32.0] {
        g.bench_with_input(
            BenchmarkId::new("gaussian_blur_1024", sigma),
            &sigma,
            |b, &s| {
                b.iter(|| {
                    engine_filters::blur::gaussian_blur(black_box(&buf), s, rect).expect("blur")
                })
            },
        );
    }
    g.bench_function("median_r2_1024", |b| {
        b.iter(|| engine_filters::blur::median(black_box(&buf), 2, rect).expect("median"))
    });
    // Camera Raw as in a typical edit: tone, local contrast, color.
    let cr = engine_filters::CameraRaw {
        exposure: 0.3,
        contrast: 20.0,
        highlights: -40.0,
        shadows: 30.0,
        clarity: 20.0,
        vibrance: 20.0,
        frame: Some(rect),
        ..Default::default()
    };
    g.bench_function("camera_raw_basic_1024", |b| {
        b.iter(|| cr.apply(black_box(&buf), rect).expect("camera raw"))
    });
    g.finish();
}

fn codecs(c: &mut Criterion) {
    let mut g = c.benchmark_group("codecs");
    let (w, h) = (2048u32, 2048u32);
    let pixels = engine_codecs::Pixels::U8(noise_rgba8(w, h, 11));
    g.throughput(Throughput::Elements(u64::from(w) * u64::from(h)));
    for format in [
        engine_codecs::Format::Png,
        engine_codecs::Format::Jpeg,
        engine_codecs::Format::Webp,
    ] {
        let opts = engine_codecs::EncodeOptions::new(format);
        let encoded = engine_codecs::encode(w, h, &pixels, None, &opts).expect("encode");
        g.bench_function(format!("encode_{}_2048", format.extension()), |b| {
            b.iter(|| engine_codecs::encode(w, h, black_box(&pixels), None, &opts).expect("encode"))
        });
        let limits = engine_codecs::DecodeLimits::default();
        g.bench_function(format!("decode_{}_2048", format.extension()), |b| {
            b.iter(|| engine_codecs::decode(black_box(&encoded.bytes), &limits).expect("decode"))
        });
    }
    g.finish();
}

fn project(c: &mut Criterion) {
    let mut g = c.benchmark_group("project");
    let doc = layered_document(2048, 2048, 4);
    let bytes = engine_project::save(&doc, None).expect("save");
    g.throughput(Throughput::Bytes(bytes.len() as u64));
    g.bench_function("save_2048_4_layers", |b| {
        b.iter(|| engine_project::save(black_box(&doc), None).expect("save"))
    });
    g.bench_function("load_2048_4_layers", |b| {
        b.iter(|| engine_project::load(black_box(&bytes)).expect("load"))
    });
    g.finish();
}

fn large_16bit(c: &mut Criterion) {
    let mut g = c.benchmark_group("large_16bit");
    let (w, h) = (4000u32, 3000u32);
    let full = IRect::new(0, 0, w as i32, h as i32);
    let view = IRect::new(1040, 960, 1920, 1080);

    {
        let doc = layered_document_depth(w, h, 4, BitDepth::U16);
        g.throughput(Throughput::Elements(1920 * 1080));
        g.bench_function("viewport_1080p_of_4000x3000_u16_4_layers", |b| {
            b.iter(|| {
                composite_region(black_box(&doc), view, &CompositeOptions::default())
                    .expect("composite")
            })
        });
        g.throughput(Throughput::Elements(u64::from(w) * u64::from(h)));
        g.bench_function("full_4000x3000_u16_4_layers", |b| {
            b.iter(|| {
                composite_region(black_box(&doc), full, &CompositeOptions::default())
                    .expect("composite")
            })
        });
        let bytes = engine_project::save(&doc, None).expect("save");
        g.throughput(Throughput::Bytes(bytes.len() as u64));
        g.bench_function("save_rvl_4000x3000_u16_4_layers", |b| {
            b.iter(|| engine_project::save(black_box(&doc), None).expect("save"))
        });
        g.bench_function("load_rvl_4000x3000_u16_4_layers", |b| {
            b.iter(|| engine_project::load(black_box(&bytes)).expect("load"))
        });
    }

    let buf = noise_f32_buf(w, h, 19);
    g.throughput(Throughput::Elements(u64::from(w) * u64::from(h)));
    g.bench_function("gaussian_blur_s8_4000x3000", |b| {
        b.iter(|| engine_filters::blur::gaussian_blur(black_box(&buf), 8.0, full).expect("blur"))
    });
    g.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default().sample_size(10).measurement_time(Duration::from_secs(4)).warm_up_time(Duration::from_secs(1));
    targets = composite, filters, codecs, project, large_16bit
}
criterion_main!(benches);
