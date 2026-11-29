# Documents and Sign browser benchmark

The scoped target is at least 20% lower latency than Odoo for each workflow.
Median and p95 are evaluated independently.

## Environment and fixtures

- Apple M3 Pro with 12 logical CPUs and 18 GiB of memory, macOS 26.6.2.
- Headless Chromium at 1440 × 900. The runner uses loopback.
- The fixture uses native ERPForAll on macOS with PostgreSQL 18 in Docker,
  and Odoo Enterprise 20.0 with PostgreSQL 16 in Docker. Each application
  has a disposable database.
- Each folder is seeded with 10,000 active PDFs backed by the same
  3,316-byte one-page PDF. Each Sign record uses that PDF and one required
  signature field. The Odoo editor opens a template and the ERPForAll
  editor opens a draft request.

## Measured workflows

| Workflow | ERPForAll interaction | Odoo interaction |
| --- | --- | --- |
| Open folder | Open Benchmark Files from the workspace folder navigator and wait for the file list. | Open the Benchmark Files card in My Drive and wait for the file list. |
| Filename search | Enter the exact filename in the folder search and wait for the matching row. | Enter the same filename, choose the Name filter, and wait for the matching card. |
| PDF preview | Click the matching row's preview control and wait for the PDF canvas. | Click the matching card's preview thumbnail and wait for the PDF canvas. |
| Sign editor | Click Edit PDF Fields on the draft request and wait for the PDF and placed field. | Open the Sign template and wait for the PDF and placed field. |

Each workflow uses three unmeasured warmups and 20 measured trials per
application. The runner keeps one authenticated browser session per application
and alternates application order between trials. Login and navigation to the
starting screen are outside the timing window. Each sample ends two animation
frames after its visible completion condition. The p95 uses the nearest rank.

## Results

Chromium 141.0.7390.37. Durations are in milliseconds. Positive reductions
mean shorter ERPForAll latency for the same workflow.

| Workflow | ERPForAll median | Odoo median | Median reduction | ERPForAll p95 | Odoo p95 | p95 reduction |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Open folder | 116.7 | 383.9 | 69.6% (met) | 133.2 | 533.5 | 75.0% (met) |
| Filename search | 216.6 | 300.3 | 27.9% (met) | 250.2 | 497.9 | 49.7% (met) |
| PDF preview | 133.9 | 215.0 | 37.7% (met) | 156.4 | 400.0 | 60.9% (met) |
| Sign editor | 149.9 | 333.2 | 55.0% (met) | 166.7 | 865.7 | 80.7% (met) |

The [sanitized samples](documents-sign-results.json) contain all measured trials.
The native ERPForAll dev build and Dockerized Odoo run have different deployment
profiles. These observations cover the four warm workflows on this fixture.

The [benchmark runner](../../web/scripts/benchmark-document-portals.mjs)
accepts an isolated fixture manifest. The [setup guide](../../web/scripts/document-performance.md)
describes the fixture, deployment and run command.
