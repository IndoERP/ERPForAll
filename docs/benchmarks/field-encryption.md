# Cost of an encrypted field

What a field declared `encrypted = true` costs next to the same field stored in clear, and how to measure it again.
A field declared `encrypted_if_keyed = true`, as the payroll amounts are, has these costs on a node with a key file
and none on a node without one.
The numbers below are indicative: one session on a shared build host, not on the project's benchmark host.

## How to measure

```sh
# one value: seal and open, no database
cargo bench --locked -p erp-orm --bench field_seal

# the same 30,000 rows with a clear and with a sealed amount (PostgreSQL 18 through DATABASE_URL)
cargo test --profile release-tests --locked -p erp-test-models --test field_encryption \
  measure_reads_and_writes_of_a_sealed_amount -- --ignored --nocapture

# one Indonesian payroll batch of 1,000 employees
ERP_PAYROLL_BENCH_EMPLOYEES=1000 cargo test --release --locked -p erp-suite-hr \
  --test payroll_indonesia -- --ignored --nocapture
```

`erp-test-models` enables test-only features that refuse a plain release build, hence the `release-tests` profile.
The payroll test installs a test key, so it measures the sealed mode. The batch is compared with the revision
before payroll amounts could be sealed (`eb182003`), built the same way in its own checkout and target directory,
the two taking turns. From `hr_payroll` 1.2 that test reads the
amounts back through the ORM for its audit digest, so the digest differs from the ones recorded earlier, which
were computed in SQL.

## Results of 2026-12-09

Host: AMD Ryzen 5 7600X (12 threads), 61 GB, Ubuntu 22.04, rustc 1.98.1, PostgreSQL 18.7 on the same host with
`fsync = off`. Other work ran on the host throughout (load average 7 to 12), so the spread between samples is as
large as some of the differences.

| Measure | Clear | Sealed | Budget | Result |
|---|---|---|---|---|
| Seal one value of 14, 16 or 64 bytes | | 1.51 µs | 2 µs | within |
| Open one value of 14, 16 or 64 bytes | | 1.20 to 1.23 µs | 1 µs | **over by 0.2 µs** |
| Compute a payroll batch, 1,000 employees and 23 rules (23,000 lines), median of 9 | 899 ms | 962 ms (+7%) | +10% | within, close to the limit (the means differ by 11%) |
| ORM statements of that batch | 42 | 42 | equal | within |
| Peak resident memory after the first batch | 163 to 170 MB (whole process) | 159 MB | +10% | within |
| List 10,000 rows with the amount | 9.0 ms | 21.0 ms (+12 ms) | +15% | **over** |
| Statements of that list | 1 | 1 | equal | within |
| List 10,000 rows without the amount | 7.1 ms | 7.0 ms | +2% | within; the column is not fetched |
| Read then save the 30 lines of one slip, median of 7 | 0.47 ms | 0.60 to 0.67 ms | +1 ms | within |
| Statements of that slip | 2 | 2 | equal | within |
| Total of each of 30 rules over 30,000 lines | 4.6 ms, summed by the database | 72 to 74 ms, read and summed by the application | +100 ms | within |
| Statements of those totals | 1 | 4 | | the lines are read in batches |
| Create 30,000 rows | 218 to 240 ms | 272 to 283 ms | | +18 to 25% |
| Stored size of a decimal | about 9 bytes | 60 bytes with a key id of 2 characters | 64 bytes | within for a key id of up to 6 characters |
| Table of 30,000 rows | 3.52 MB | 5.21 MB | | +56 bytes a row |

The list is over its budget because its baseline is small: 10,000 rows of two columns take 9 ms in clear, and
each sealed value adds the cost of opening it, 1.2 µs. Nothing else is added: the statement count is the same and
a list that does not ask for the field does not fetch it.

## Where the time goes

Nearly all of the 1.2 µs is the cipher's fixed cost per message, not the code around it. A standalone probe of
one 14-byte value with 45 bytes of associated data (not part of the repository) gave, on the same host:

| Implementation | Seal | Open |
|---|---|---|
| XChaCha20-Poly1305, RustCrypto, as built today | 1,160 ns | 1,160 ns |
| The same, built with `--cfg poly1305_backend="soft"` | 311 ns | 304 ns |
| ChaCha20-Poly1305, `aws-lc-rs` (in the lockfile) | 149 ns | 139 ns |
| AES-256-GCM, `aws-lc-rs` | 94 ns | 86 ns |

RustCrypto's Poly1305 picks its AVX2 code at run time on x86-64; its setup pays off on long messages and costs
more than the whole message on a short one. Neither the build flag nor another cipher is applied here: the flag
would have to be set wherever the server is built, and another cipher needs a new envelope version and, with a
96-bit nonce, a limit on the values sealed under one key.

## Not measured

- The project's benchmark host and an arm64 host: the build host above was the only one reachable.
- The payroll journal posting itself. The totals row above times its new part (reading and summing the lines of
  a batch) on a test model.
- `scripts/benchmarks/payroll`, which drives a running server. Its ERPForAll driver now reads the computed lines
  through JSON-2 instead of SQL; that change was not run.
- A 95th percentile: the samples are too few, the table gives medians and ranges.
- Blind indexes: nothing about them changed.
