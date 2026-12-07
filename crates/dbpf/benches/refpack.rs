use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion, Throughput};
use oh_dbpf::refpack::{compress, decompress};

fn decode_4_mib(criterion: &mut Criterion) {
    let input: Vec<u8> = (0..256u32)
        .flat_map(|block| {
            (0..16_384u32).map(move |index| {
                if index & 1023 < 768 {
                    block as u8
                } else {
                    index as u8
                }
            })
        })
        .collect();
    let encoded = compress(&input).unwrap();
    let mut group = criterion.benchmark_group("refpack");
    group.throughput(Throughput::Bytes(input.len() as u64));
    group.bench_function("decode_4_mib", |bench| {
        bench.iter(|| decompress(black_box(&encoded)).unwrap());
    });
    group.finish();
}

criterion_group!(benches, decode_4_mib);
criterion_main!(benches);
