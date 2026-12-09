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

On x86-64 the cost of one value depends on which Poly1305 code the build selects (see "Where the time goes").
The image and `scripts/install.sh` select the portable code. To measure what they ship, give each command above
the same argument:

```sh
--config "target.'cfg(target_arch=\"x86_64\")'.rustflags=['--cfg','poly1305_backend=\"soft\"']"
```

`erp-test-models` enables test-only features that refuse a plain release build, hence the `release-tests` profile.
The payroll test installs a test key, so it measures the sealed mode. The batch is compared with the revision
before payroll amounts could be sealed (`eb182003`), built the same way in its own checkout and target directory,
the two taking turns. From `hr_payroll` 1.2 that test reads the
amounts back through the ORM for its audit digest, so the digest differs from the ones recorded earlier, which
were computed in SQL.

## Results of 2026-12-10: the portable Poly1305 code

Same host as below. The two builds of one revision (`5a22073f` with the build argument and without it) took
turns: three runs each for one value and for the rows, two runs of three batches each for payroll. The table gives
the range over the runs. The load average was 6 during the runs for one value and 11 to 13 during the rest.

| Measure | Clear | Sealed, AVX2 code picked at run time | Sealed, portable code | Budget | Result |
|---|---|---|---|---|---|
| Seal one value of 14, 16 or 64 bytes | | 1.47 to 1.55 µs | 0.61 to 0.66 µs | 2 µs | within |
| Open one value of 14, 16 or 64 bytes | | 1.20 to 1.23 µs | 0.36 to 0.38 µs | 1 µs | within |
| Seal one value of 16 KiB | | 10.9 to 12.1 µs | 13.3 to 13.6 µs | | 2 µs slower |
| Open one value of 16 KiB | | 11.4 to 11.7 µs | 14.1 to 14.6 µs | | 3 µs slower |
| List 10,000 rows with the amount | 8.4 to 9.1 ms | 20.8 to 21.6 ms (+12.0 to +13.0 ms) | 12.1 to 13.0 ms (+3.1 to +4.0 ms) | 0.5 µs a value: +5 ms | within |
| Statements of that list | 1 | 1 | 1 | equal | within |
| List 10,000 rows without the amount | 6.4 to 9.0 ms | 6.7 to 7.9 ms | 7.2 to 9.2 ms | | as the clear list of the same run; the column is not fetched |
| Total of each of 30 rules over 30,000 lines | 3.9 to 5.8 ms, summed by the database | 71.8 to 76.7 ms | 45.7 to 64.5 ms | +100 ms | within |
| Read then save the 30 lines of one slip | 0.47 to 0.57 ms | 0.57 to 0.68 ms | 0.54 to 0.55 ms | +1 ms | within |
| Create 30,000 rows | 216 to 239 ms | 261 to 284 ms (+19 to +24%) | 257 to 271 ms (+11 to +15%) | | |
| Compute a payroll batch, 1,000 employees and 23 rules, 6 samples | | 916 to 1,069 ms, median 970 | 943 to 995 ms, median 975 | | no difference beyond the spread |
| ORM statements of that batch | | 42 | 42 | equal | within |

A short value, which every sealed number and date is, opens three times faster and seals more than twice as fast.
A long text pays for it: by a straight line through the two sizes the two builds meet near 4 KiB (not measured).

The list had a budget of +15% of the clear list. It is now stated for each value, 0.5 µs for a value that is opened:
on a list that takes 9 ms in clear, +15% leaves 135 ns a value, which of the implementations probed below only AES
with hardware instructions reaches. A sealed amount adds 0.31 to 0.40 µs a row to this list.

The batch seals 23,000 values, so the portable code should save about 20 ms of 970. The host was busy during that
part and the samples spread by more. The comparison with the clear revision below was not repeated.

## Results of 2026-12-09

Measured before the build selected the portable Poly1305 code. The table above replaces the rows that open or
seal values; the batch next to the clear revision, the memory and the sizes stand.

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
more than the whole message on a short one. Other targets have only the portable code.

Since 2026-12-10 the build flag is applied where the project builds a server: the `Dockerfile` and
`scripts/install.sh`. Cargo has no stable place in the repository for it (`.cargo/config.toml` is a file of each
checkout, not tracked), so any other x86-64 build has to pass the argument shown under "How to measure". A
`RUSTFLAGS` in the environment replaces it, as the CI test job's does. A build without the flag gives the same
result and is only slower.

Another cipher is not applied: it needs a new envelope version and, with a 96-bit nonce, a limit on the values
sealed under one key.

## Not measured

- The project's benchmark host and an arm64 host: the build host above was the only one reachable.
- The payroll journal posting itself. The totals row above times its new part (reading and summing the lines of
  a batch) on a test model.
- `scripts/benchmarks/payroll`, which drives a running server. Its ERPForAll driver now reads the computed lines
  through JSON-2 instead of SQL; that change was not run.
- A 95th percentile: the samples are too few, the table gives medians and ranges.
- Blind indexes: nothing about them changed.
