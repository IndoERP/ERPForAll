// SPDX-License-Identifier: MIT OR Apache-2.0
//! Cost of sealing and opening one value of an encrypted field (`FieldKeys::seal` and `open`):
//! 14 bytes (the clear form of a decimal), 16 and 64 bytes, and 16 KiB for a long text. No database.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "benchmark setup")]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use erp_orm::field_encryption::FieldKeys;

/// A fixed benchmark key, never a deployment's.
const KEYS: &str = "b1 BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=\n";

fn seal_open(c: &mut Criterion) {
    let keys = FieldKeys::parse(KEYS).unwrap();
    for len in [14_usize, 16, 64, 16_384] {
        let clear = vec![0x5a_u8; len];
        c.bench_function(&format!("seal_{len}b"), |b| {
            b.iter(|| {
                keys.seal("hr.payslip.line", "amount", black_box(&clear))
                    .unwrap()
            });
        });
        let envelope = keys.seal("hr.payslip.line", "amount", &clear).unwrap();
        c.bench_function(&format!("open_{len}b"), |b| {
            b.iter(|| {
                keys.open("hr.payslip.line", "amount", black_box(&envelope))
                    .unwrap()
            });
        });
    }
}

criterion_group!(benches, seal_open);
criterion_main!(benches);
