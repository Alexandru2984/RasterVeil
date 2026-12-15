//! Parallel filters must produce exactly the sequential result: work is split
//! along rows, columns or blocks, and every value is computed with the same
//! arithmetic whatever the thread count.

use engine_core::buffer::ImageBuf;
use engine_core::geom::IRect;
use engine_core::par::with_threads;
use engine_filters::adjust::{Adjustment, PreparedAdjustment};
use engine_filters::filter::Filter;
use engine_filters::stylize::EdgeOperator;

/// Premultiplied pixels with varied alpha (including fully transparent).
fn image(rect: IRect) -> ImageBuf {
    let mut b = ImageBuf::new(rect).expect("buffer");
    let mut s = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 40) as f32 / (1u64 << 24) as f32
    };
    for p in b.data.chunks_exact_mut(4) {
        let a = if next() < 0.1 { 0.0 } else { next() };
        p[0] = next() * a;
        p[1] = next() * a;
        p[2] = next() * a;
        p[3] = a;
    }
    b
}

fn filters() -> Vec<Filter> {
    vec![
        Filter::GaussianBlur { radius: 0.8 },
        Filter::GaussianBlur { radius: 7.0 },
        // σ > 20 runs three box passes.
        Filter::GaussianBlur { radius: 31.0 },
        Filter::BoxBlur { radius: 5 },
        Filter::Median { radius: 2 },
        Filter::Sharpen { amount: 1.5 },
        Filter::UnsharpMask {
            amount: 1.2,
            radius: 3.0,
            threshold: 0.02,
        },
        Filter::HighPass { radius: 5.0 },
        Filter::EdgeDetect {
            operator: EdgeOperator::Sobel,
        },
        Filter::EdgeDetect {
            operator: EdgeOperator::Laplacian,
        },
        Filter::ReduceNoise(engine_filters::denoise::ReduceNoise {
            strength: 8.0,
            preserve_details: 0.3,
            color_noise: 0.6,
            sharpen_details: 0.4,
        }),
        Filter::SmartSharpen(engine_filters::sharpen::SmartSharpen::default()),
        Filter::LensBlur(Box::new(engine_filters::bokeh::LensBlur {
            radius: 40.0,
            brightness: 0.5,
            threshold: 0.8,
            depth_source: engine_filters::bokeh::DepthSource::Transparency,
            ..Default::default()
        })),
        Filter::Clouds {
            foreground: [0.0; 3],
            background: [1.0; 3],
            seed: 9,
        },
        Filter::Wind {
            method: engine_filters::stylize_extra::WindMethod::Wind,
            direction: engine_filters::stylize_extra::WindDirection::FromRight,
            seed: 2,
        },
    ]
}

fn bits(b: &ImageBuf) -> Vec<u32> {
    b.data.iter().map(|v| v.to_bits()).collect()
}

#[test]
fn filters_are_identical_with_any_thread_count() {
    // Odd sizes: partial column strips and uneven row splits.
    let input = image(IRect::new(-13, 7, 301, 197));
    let out = IRect::new(-3, 12, 270, 160);
    for f in filters() {
        let one = with_threads(1, || f.apply(&input, out))
            .expect("pool")
            .expect("filter");
        for n in [2, 3, 8] {
            let many = with_threads(n, || f.apply(&input, out))
                .expect("pool")
                .expect("filter");
            assert_eq!(many.rect, one.rect, "{} rect", f.name());
            assert!(
                bits(&many) == bits(&one),
                "{} differs with {n} threads",
                f.name()
            );
        }
    }
}

#[test]
fn adjustments_are_identical_with_any_thread_count() {
    let input = image(IRect::new(0, 0, 333, 251));
    let adj = PreparedAdjustment::new(&Adjustment::BrightnessContrast {
        brightness: 0.2,
        contrast: 0.35,
    });
    let mut one = input.clone();
    with_threads(1, || adj.apply(&mut one)).expect("pool");
    let mut many = input.clone();
    with_threads(6, || adj.apply(&mut many)).expect("pool");
    assert!(bits(&one) == bits(&many));
    assert!(bits(&one) != bits(&input), "the adjustment changed nothing");
}
