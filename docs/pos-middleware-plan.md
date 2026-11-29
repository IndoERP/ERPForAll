# Rencana implementasi middleware POS ERPForAll

**Hasil pilot.** Kasir membuka shift Jakarta, memindai barang, menerapkan kartu member dan kode DEMO10, lalu menerima tunai. Putuskan koneksi setelah ERP menyimpan pembayaran, hidupkan ulang middleware, dan buka lagi transaksi dari terminal. Kasir harus mendapatkan nomor struk yang sama, satu diskon, satu perolehan poin, satu pergerakan kas yang sesuai dan satu perintah cetak yang dapat ditelusuri. Terminal desktop dan terminal web dapat dipakai bergantian sesuai hak operator.

Dokumen ini memandu tim middleware dan pengembang klien desktop. Kontrak yang tersedia sekarang adalah JSON-2, feed register versi 1 dari addon 1.1.0 dan relay RabbitMQ. API lokal, penyimpanan cabang, pairing dan driver di bawah adalah rancangan implementasi. Gunakan [kontrak backend](../addons/point_of_sale/README.md), [producer dan feed](../addons/point_of_sale/src/events.rs), [relay yang tersedia](../integrations/pos/rabbitmq_relay.py) dan [plan terminal web Neon](pos-web-neon-plan.md) sebagai acuan.

## 1. Kepemilikan dan batas perubahan

| Pemilik | Data atau keputusan yang boleh ditulis | Kontrak dengan komponen lain |
|---|---|---|
| ERP | Penugasan dan status shift, katalog/harga resmi, kampanye, voucher, poin, pajak, pembayaran, retur, stok, jurnal dan nomor struk | Satu perintah JSON-2 per aksi bisnis. Event berisi identitas fakta yang sudah commit. |
| Middleware cabang | Antrean perintah desktop, draf kasir, snapshot yang diizinkan, inbox event, proyeksi operasional, status perangkat, spool cetak dan audit tindakan lokal | API lokal berversi untuk terminal yang telah dipasangkan. Satu adapter ERP dan satu jalur penerimaan event. |
| Terminal desktop | Interaksi, fokus, pilihan layar, keranjang yang sedang diedit dan status yang dilihat kasir | Menyerahkan perintah dengan identitas stabil. Membuka kembali hasil perintah yang tertunda melalui ID yang sama. |
| Terminal web Neon | Interaksi web, draf/antrean web dan session browser ERP | Mengirim perintah bisnis melalui transport web ERP. Memakai bridge lokal untuk perangkat khusus. Satu transaksi mempunyai satu pengirim aktif. |
| Relay dan broker | Pengiriman fakta ke subscriber terdaftar | Cursor di sisi relay, publisher confirm, persistent message serta ACK dari consumer setelah transaksi lokal. |
| Driver / provider | IO printer dan scanner, atau status otorisasi penyedia pembayaran bila terintegrasi | Melaporkan kemampuan dan bukti hasil secara eksplisit. Hanya adapter yang memiliki akses perangkat atau rahasia provider. |

Pelajaran dari sistem gerai terdahulu adalah bahwa memindahkan kepemilikan shift atau menghitung ulang promo di dua proses membuat hasil pemulihan sulit diprediksi. Di sini keputusan buka/tutup, pemakaian voucher dan posting mempunyai pemilik tunggal. Setiap perluasan harus mencantumkan pemilik, identitas operasi, perilaku jika proses berhenti sebelum/sesudah efek, strategi versi, fixture dan cara rekonsiliasi.

## 2. Topologi pilot dan batas modul

Jalankan satu layanan cabang per lokasi sebagai **monolit modular**. Mulai dengan Rust untuk daemon dan adapter JSON-2. Gunakan relay Python yang sudah tersedia sebagai proses opsional. Jalankan driver di host yang dapat menjangkau perangkat. Desktop menghubungi daemon melalui loopback atau endpoint LAN ber-TLS yang dipasangkan. Web dapat menggunakan dialog cetak dan scanner keyboard walaupun layanan perangkat sedang mati.

```text
Desktop ── API lokal ── middleware cabang ── JSON-2 atas nama kasir ── ERP
                              └── PostgreSQL 18 di gerai
Web Neon ── session ERP ───────────────────────────────────────────── ERP
Web/desktop ── permintaan perangkat ── spool / driver ── printer dan scanner
ERP ── feed per register ── relay ── RabbitMQ ── inbox cabang ── proyeksi terminal
```

- **commands** menyimpan permintaan, memeriksa scope dan menyerahkan satu operasi pada adapter ERP. **sync** menangani cursor, versi katalog, rekonsiliasi dan proyeksi. Keduanya mengakses penyimpanan melalui transaksi yang eksplisit.
- **devices** menyimpan profil, pairing, rute, antrean dan hasil perangkat. Buat adapter terpisah per protokol yang benar-benar dipakai gerai. **transport** menangani autentikasi, validasi ukuran, timeout dan korelasi. Tempatkan aturan nominal, state dan retry pada komponen pemiliknya.
- Gunakan **PostgreSQL 18 sebagai database middleware per gerai** sejak pilot. Jalankan satu primary lokal, terpisah dari database ERP pusat, pada penyimpanan persisten. Daemon Rust memiliki skema dan pool koneksi terbatas. Terminal mengakses daemon melalui API. Browser POS tetap mengelola draf web dalam IndexedDB. Simpan kredensial daemon di keystore OS.
- Pasang gerai baru lewat konfigurasi terversi yang menyebut sumber ERP, perusahaan, register, perangkat dan kapabilitas. Perubahan mapping diuji sebelum aktivasi. Sediakan impor konfigurasi, dry run, dan kembali ke revisi sebelumnya. Hindari cabang kode khusus pelanggan.

## 3. Kontrak perintah desktop

Usulan API lokal menggunakan prefix `/v1`. Field jumlah dan uang berupa string desimal. Setiap terminal terikat ke satu sumber, perusahaan dan daftar register. Middleware memvalidasi binding dan identitas kasir pada tiap permintaan. Waktu bisnis, hak akses dan nilai final mengikuti ERP.

| Endpoint lokal yang akan dibuat | Efek dan jawaban yang harus terlihat |
|---|---|
| `GET /v1/capabilities` | Versi API, register yang diizinkan, operasi online/offline, status pairing, printer serta format scan yang tersedia. |
| `POST /v1/commands` | Terima `command_id` UUID, jenis aksi, referensi register/shift dan payload terverifikasi. Persist sebelum memberi HTTP 202. Pengulangan dengan isi sama membaca status yang sudah ada. Perubahan isi dengan ID lama menghasilkan 409. |
| `GET /v1/commands/{id}` | Status, revisi lokal, alasan penolakan yang bisa ditindaklanjuti, dan identitas hasil ERP bila tersedia. Batasi ke partisi dan operator berizin. |
| `GET /v1/registers/{id}/changes?after=…` | Perubahan proyeksi kasir dari inbox lokal untuk refresh. Signal push opsional membangunkan subscriber. Reconnect selalu bisa memakai cursor. |
| `POST /v1/print-jobs`, `GET /v1/print-jobs/{id}` | Pengajuan job logis dan pembacaan status spool/driver. Retry dan reprint mengikuti bagian 6. |

Mulai dengan daftar aksi eksplisit yang dipetakan ke `pos.session.action_open`, `quote_v1`, `submit_v1`, `cash_movement_v1`, `close_v1`, `pos.order.refund_v1` dan `accept_late_v1`. Untuk metode record, kirim `ids:[id]`, company context dan argumen bernama sebagaimana dideklarasikan di server. Quote/submit memakai argumen `payload` berisi string JSON. Validasi bentuk request sesuai jenis aksi. Raw proxy menuju sembarang model/metode akan menghilangkan batas ini.

**Contoh.** Dua unit Rp50.000 dengan diskon demo Rp10.000 menghasilkan Rp90.000. Bekukan cart final, `expected_total:"90000"`, tender, `cart.key` serta UUID perintah sebelum kirim. Kirim UUID pada header `Idempotency-Key` untuk mutasi. Jika ERP membalas `paid`, simpan ID struk dan respons dulu, lalu jadwalkan cetak. Jika ACK hilang, kirim ulang UUID dan isi yang sama atas identitas awal sepanjang masa berlaku replay. Untuk struk, tersedia juga key bisnis pada shift asal. Untuk gerakan kas atau perintah lain tanpa key bisnis yang dapat dicari, pindahkan ke rekonsiliasi manual apabila masa replay berakhir dan hasil belum pasti. [Perilaku idempotensi JSON-2](development.md#retried-writes-idempotency-key)

## 4. Penyimpanan, state dan pemulihan

SQLite WAL mengizinkan satu penulis pada suatu waktu. Pada supermarket, penerimaan transaksi dari banyak register berjalan bersamaan dengan pembaruan inbox, pekerjaan cetak dan pemulihan antrean. Dengan PostgreSQL, daemon bisa memproses register berbeda secara paralel dan memberi urutan pada pekerjaan yang saling bergantung. Angka kapasitas harus diukur pada jalur kasir hingga ERP. [Konkurensi SQLite WAL](https://www.sqlite.org/wal.html#concurrency) · [Penguncian baris PostgreSQL](https://www.postgresql.org/docs/18/explicit-locking.html#LOCKING-ROWS)

| Entitas lokal | Identitas unik / data minimum | Invarian |
|---|---|---|
| `commands` | sumber, perusahaan, register, shift, operator, command ID, cart key jika ada, versi, fingerprint, payload final, status, waktu percobaan, hasil resmi | Commit intent sebelum ACK lokal. Bedakan status diterima lokal, sedang dikirim, hasil belum pasti, selesai, ditolak, dan perlu pemeriksaan. |
| `event_inbox`, `checkpoints` | sumber database, subscriber, register, event ID dan sequence | Deduplikasi inbox, pembaruan proyeksi dan checkpoint satu transaksi. ACK broker sesudah commit. |
| `catalog_snapshots` | sumber, register, shift, catalog ID, tanggal bisnis, mata uang dan versi format | Terapkan delta ke salinan baru lalu tukar pointer aktif secara atomik. Pertahankan snapshot yang masih dirujuk perintah. |
| `print_jobs`, `devices` | register, printer logis, ID dokumen, versi template, copy ID, hash, status dan respons driver | Satu intent cetak per tujuan. Rekam percobaan ulang dan siapa yang menyetujui salinan. |
| `terminal_bindings`, `audit` | ID terminal, izin, versi pairing, korelasi dan perubahan status | Pencabutan hak berlaku untuk operasi baru. Rekonsiliasi antrean tertunda mempertahankan atribusi kasir semula. |

Ambil lease untuk satu pengiriman, lalu lakukan HTTP di luar transaksi penyimpanan. Saat boot, ubah kiriman yang kehilangan lease menjadi **hasil belum pasti**. Timeout/5xx dan 429 memakai retry terbatas dengan backoff, jitter dan `Retry-After`. Untuk 409, bedakan benturan isi dengan transaksi masih berlangsung. 401 meminta autentikasi ulang, 403 menghentikan operasi, dan kesalahan bisnis 422 ditampilkan untuk koreksi. Simpan payload baru dengan identitas baru hanya sesudah status intent lama diketahui. Saat disk penuh atau rusak, blokir penerimaan uang baru jika intent belum bisa disimpan dan pertahankan akses ke riwayat pemulihan.

**Penulisan serentak.** Tetapkan constraint unik untuk identitas perintah dalam scope sumber/register dan cocokkan fingerprint pada setiap replay. Commit perintah beserta status antreannya secara atomik sebelum memberi HTTP 202, dengan `fsync` dan `synchronous_commit` aktif. Balasan 202 berarti tersimpan di gerai. Bukti pembayaran final berasal dari ERP. Worker mengklaim register yang siap melalui transaksi pendek dan `FOR UPDATE SKIP LOCKED`, kemudian mengambil kepala antrean sesuai urutan register/shift. Simpan token generasi pada lease dan wajibkan token itu saat menyimpan hasil. Bila hasil kiriman terdahulu masih ambigu, tahan operasi yang bergantung padanya, termasuk tutup shift. Register lain tetap berjalan. Retry ke ERP memakai key dan payload asal walau kepemilikan lease berganti. [Penguncian antrean PostgreSQL](https://www.postgresql.org/docs/18/sql-select.html#SQL-FOR-UPDATE-SHARE) · [Durabilitas commit](https://www.postgresql.org/docs/18/runtime-config-wal.html)

Indeks parsial untuk pekerjaan siap diproses dan indeks riwayat berdasarkan register, shift, waktu serta ID mendukung pengiriman dan pencarian struk. Batasi konkurensi replay dan polling monitor agar pool tetap mempunyai kapasitas untuk transaksi baru. Ukur waktu tunggu pool, durasi commit dan tunggu lock sebelum menambah koneksi. Saat PostgreSQL gerai tidak dapat mengonfirmasi commit, tampilkan status penyimpanan yang belum pasti, tahan penerimaan uang lewat middleware dan periksa kembali ID perintah semula.

Simpan backup beserta arsip WAL di luar host gerai. Ukur waktu pemulihan dan rentang data yang bisa hilang bila disk gerai rusak saat WAN terputus. Jika kasir harus tetap berjualan setelah satu host hilang dengan seluruh intent yang sudah diakui tetap utuh, rancang standby sinkron di gerai, cegah dua primary aktif dan uji alih peran. Sebelum mengirim antrean dari hasil restore, cocokkan struk dan status ambigu dengan ERP.

**Offline.** Izinkan draf, pencarian dan transaksi tunai yang bisa dihitung tepat dari snapshot shift yang masih sah. Kesetaraan kalkulator klien dengan fixture backend merupakan syarat aktivasi pembayaran offline. Sebelum itu, simpan draf dan lanjutkan bayar saat tersambung. Voucher bersama, redemption, retur, buka/tutup shift, uang masuk/keluar, submit pembayaran provider dan perubahan meja bersama memerlukan koneksi pada pilot. Struk terlambat yang masuk status `review` harus diperiksa manager di ERP. Tampilkan transaksi tertunda saat tutup shift. Perangkat yang offline tidak bisa membuktikan bahwa seluruh terminal lain telah mengirim antreannya.

## 5. Pengiriman event dan sinkronisasi

Pakai `pos.config.events_v1`, `after=0` untuk awal, `limit` 1–100, dan `next_cursor` dari respons. Event ritel v1 mencakup `shift.opened`, `shift.closed`, `cash.moved`, `receipt.review_required`, `receipt.paid`, dan `receipt.refunded`. Urutan bermakna per register. Timestamp dipakai untuk tampilan dan pengukuran. Pembaca kasir dapat melihat lompatan posisi karena scope shift. Detail sensitif hanya diambil lewat RPC berizin. Proyeksi untuk tiket dapur mengambil state serta revisi melalui kontrak restoran. Perubahan master data saat ini memakai snapshot/delta katalog.

Relay memakai exchange durable `erpforall.pos.v1`, routing key `<source-uuid>.<company>.<register>.<type>`, dan `message_id=<source-uuid>/<event_id>`. Contoh `receipt.paid` membawa model `pos.order` serta ID struk. Consumer menampilkan hasil atau menyegarkan tampilan. Hanya perintah kasir yang dapat memicu checkout. [Konfigurasi relay dan format pesan](../addons/point_of_sale/README.md#deliver-to-rabbitmq)

1. Sediakan antrean durable dan binding per subscriber. Kredensial publish dan consume dipisahkan. Simpan checkpoint relay di disk persisten dan satu worker aktif per langganan. Ketiadaan broker menahan pengiriman event dan membiarkan ERP menyimpan transaksi.
2. Consumer memvalidasi schema, sumber, perusahaan, register dan tipe sebelum menyimpan inbox. Untuk crash setelah commit tetapi sebelum ACK, event berikutnya dengan ID sama cukup di-ACK sesudah pembacaan inbox. Untuk urutan terbalik, tahan event di inbox, ambil halaman ERP setelah cursor aman dan majukan proyeksi dalam urutan hasil feed yang diizinkan. Jalankan rekonsiliasi berkala meski broker tampak sehat.
3. Pesan bermasalah memiliki jumlah retry terbatas, masuk antrean karantina dengan alasan serta ID korelasi, dan dapat diputar ulang sesudah perbaikan. Pantau binding setiap subscriber. Sukses publish ke salah satu antrean belum membuktikan bahwa semua subscriber menerima pesan.
4. Untuk memasang cabang pada ERP yang sudah memiliki transaksi, ambil watermark dari feed, bangun snapshot berizin, lalu mainkan perubahan setelah watermark dan segarkan record terdampak. Setelah database dibuat ulang atau dipulihkan ke masa sebelum cursor, gunakan UUID sumber baru, isolasi antrean lama dan rekonsiliasi intent finansial sebelum aktivasi. Riwayat sebelum upgrade POS 1.1.0 berasal dari dokumen bisnis yang tersedia.
5. Perluasan event wajib memiliki owner, contoh payload dan respons consumer lama terhadap perubahan. Perubahan yang mengubah arti field atau routing memakai versi baru dengan masa transisi. Pertahankan consumer lama selama antreannya masih berisi pesan.

## 6. Printer, scanner dan pembayaran

| Keadaan di gerai | Perilaku |
|---|---|
| Printer struk 58/80 mm, atau printer dapur per stasiun | Rute berdasarkan register dan tujuan logis. Uji profil lebar cetak, karakter, potong kertas, barcode/QR dan status driver. Sediakan preview serta cetak contoh berlabel TEST. Satu terminal bertanggung jawab atas auto-print untuk satu intent. |
| Kertas habis sebelum kirim | Job tetap antre dan bisa dilanjutkan setelah kasir mengisi kertas. Menutup layar bayar tidak membatalkan struk yang sah. |
| Printer putus setelah spool menerima job | Tampilkan **Hasil cetak belum pasti**. Kasir memeriksa keluaran lalu memilih cetak salinan berlabel DUPLIKAT. Reprint tidak membuka laci. Laci kas mengikuti aksi tunai berizin. |
| Keyboard-wedge, USB/HID atau Bluetooth | Satu jalur input aktif per scanner. Keyboard memakai terminator yang dikonfigurasi. Bridge memberi ID baru untuk tiap scan fisik. Pengulangan frame memakai ID lama. Pertahankan nol awal, mode barang/member/voucher, dan fokus input saat mengetik nominal. |
| EDC/QR pembayaran | Tambahkan adapter bila provider menyediakan otorisasi, inquiry status, pembatalan/retur dan referensi stabil. Saat hasil otorisasi ambigu, lakukan inquiry sebelum pembayaran berikutnya. Simpan referensi/token yang dibutuhkan untuk rekonsiliasi dan mask data sensitif. |

Bridge menerima job terstruktur untuk template/printer terdaftar. Pairing mengikat origin serta identitas terminal, situs, register dan perangkat. Batasi ukuran, perintah perangkat, masa sesi dan aksi manual. Sediakan prosedur ganti printer, rotasi kunci, cabut perangkat hilang dan revoke terminal tanpa membuang transaksi tertunda. Detail alur kasir dan matriks pengujian perangkat ada di [plan Neon](pos-web-neon-plan.md#printer-dan-barcode-scanner).

## 7. Operasi cabang, pilot dan serah terima

Panel operasional dipaketkan dan dilayani oleh **server middleware masing-masing gerai**. Frontend TypeScript memakai runtime Elang dan tema ERP yang dibundel lokal. Operator berizin membuka panel melalui loopback atau LAN yang dipasangkan untuk pairing, tes perangkat, cetak salinan dan pemulihan antrean. Di ERP pusat, menu usulan **POS → Monitoring Gerai** memakai list/form baca-saja. Daemon mengirim snapshot kesehatan dan heartbeat melalui koneksi HTTPS keluar beridentitas gerai. Pusat menyimpan waktu laporan dan menandai snapshot kedaluwarsa ketika kabar berhenti. Kredensial pengirim dibatasi ke ringkasan gerainya. Rancangan empat layar, batas aksi lokal dan alur saat WAN putus ada di [plan Neon](pos-web-neon-plan.md#panel-operasional-middleware).

Tampilkan satu panel yang membedakan koneksi ERP, broker dan masing-masing perangkat. Tampilkan umur perintah tertua, jumlah **hasil belum pasti**, umur katalog, selisih posisi relay/konsumen, pekerjaan karantina, cetakan tertunda, ruang disk, serta waktu sinkronisasi terakhir. Log memuat source, register, correlation ID, command/event/job ID dan perubahan state. Rahasia, payload finansial lengkap dan kode voucher dikeluarkan dari log. Supervisor bisa mencari struk, mencoba pengiriman yang aman, dan melihat alasan setiap tindakan. Rekonsiliasi harian membandingkan jumlah serta nominal struk per shift dan tender dengan ERP, berikut poin, pemakaian promo, kas fisik dan jurnal tutup shift.

| Tahap | Artefak yang diterima | Bukti penerimaan |
|---|---|---|
| 0. Kontrak | Schema lokal, contoh JSON untuk sukses/gagal/ambigu, versi yang didukung, peta hak kasir/manager/reader | Desktop dan web dapat membaca fixture terkait. API menolak register asing serta payload tak dikenal. |
| 1. Ritel online | Open → quote → submit → receipt → close, antrean persisten, status operator | Dataset IDR gerai Jakarta sejalan dengan plan Neon. Klik ganda, mati setelah kirim, dan retry mengembalikan satu struk dan satu efek finansial. |
| 2. Event dan operasi | Inbox, proyeksi, checkpoint dan panel rekonsiliasi | Gunakan dua register, lepas binding, matikan broker dan mulai ulang relay di antara confirm dan checkpoint. Subscriber membangun ulang hasil tanpa transaksi ganda atau lintas perusahaan. |
| 3. Perangkat | Satu printer struk, satu printer dapur, satu wedge dan satu scanner bridge yang telah dipasangkan | Verifikasi fisik dua lebar kertas, printer macet, duplikasi frame, pindah stasiun dan pencabutan pairing. Setiap model yang didukung mempunyai catatan kapabilitas. |
| 4. Offline dan kompatibilitas | Snapshot atomik, batas offline, migrasi data lokal, adapter desktop lama bila diperlukan | Upgrade software ketika masih ada intent tertunda, lalu lanjutkan dengan key asli. Uji kartu/voucher ambigu dan shift tutup sebelum sinkron. |
| 5. Pilot satu gerai | Paket berversi, konfigurasi per gerai, runbook backup/restore, pemeriksaan harian dan rollback | Mulai mode baca/banding, aktifkan satu terminal pengirim, baru tambah terminal setelah rekonsiliasi kasir dan Finance cocok. Pada rollback hentikan perintah baru, pertahankan inbox/outbox dan selesaikan intent lama memakai versi yang memahami skemanya. |

Target pilot yang harus diukur pada perangkat dan jaringan yang dicatat adalah nol struk ganda, nol intent yang sudah diterima lokal hilang setelah restart, pemindaian sampai item terlihat p95 ≤100 ms dari katalog hangat, dan konvergensi event p95 ≤5 detik pada koneksi sehat. Ukur juga backlog 1.000 event setelah putus, waktu drain, penggunaan disk dan tingkat karantina. Lampirkan hasil yang benar-benar dijalankan beserta versi backend, relay, middleware, klien dan firmware. Pengujian yang memerlukan PostgreSQL atau perangkat fisik dijadwalkan sesuai ketersediaan lingkungan pilot.

### Kapasitas supermarket dengan 50 kasir

Profil berikut adalah **asumsi untuk uji penerimaan**, yang perlu dikalibrasi dengan jumlah item per struk, jenis tender dan data jam sibuk gerai. Gunakan 50 terminal desktop pada 50 register dengan shift aktif agar semua kiriman melewati middleware. ERP mengurutkan event per register. Jika topologi toko menggunakan satu register bersama, ukur kontensinya dengan profil tersendiri. Ukur terminal web pada jalur langsung ke ERP secara terpisah. Sertakan satu printer per register atau simulator spool yang setara, pembaca event dan panel monitoring yang sedang dibuka. [Urutan event register](../addons/point_of_sale/src/events.rs)

| Skenario | Beban yang diberikan | Yang harus dibuktikan |
|---|---|---|
| Jam sibuk dan lonjakan pembayaran | Jalankan 60 menit pada 2 struk/menit/kasir, rata-rata 20 item/struk. Total 100 struk dan 2.000 item per menit. Tambahkan lonjakan 50 pembayaran serentak dengan produk terlaris dan promo yang sama. | Ukur p95/p99 terpisah untuk penyimpanan lokal hingga 202 dan checkout hingga ACK ERP. Sasaran awal p95 masing-masing ≤200 ms di LAN dan ≤2 detik online. Periksa juga efek pada stok bersama, poin dan penggunaan promo. |
| Lonjakan scan | Pada katalog hangat, pindai 2 item/detik/kasir secara serentak selama 10 detik, total 100 scan/detik. | Tampilan item p95 ≤100 ms. Ukur jumlah penulisan draf dan permintaan quote. Barcode dicari di katalog lokal dan hanya revisi keranjang terkini yang memerlukan quote. |
| WAN putus lalu pulih | Satu jam pada 100 struk/menit menghasilkan 6.000 intent. Gunakan fixture tunai yang layak offline, atau siapkan antrean sintetis selama fitur penerimaan tunai offline belum diaktifkan. Sesudah tersambung, lanjutkan kedatangan 100 struk baru/menit. | Untuk menghabiskan antrean lama dalam 30 menit dibutuhkan rata-rata **300 struk selesai/menit** hingga ACK ERP, termasuk 200 struk lama/menit. Ukur umur antrean per register, latensi penjualan baru dan pembatasan laju di ERP selama pemulihan. |
| Restart dan rekonsiliasi | Hentikan daemon setelah commit lokal dan setelah ERP menyimpan struk sebelum ACK diterima. Ulangi dengan printer terputus dan event duplikat. | Cocokkan seluruh key yang diterima dengan struk, total per tender, poin, efek stok, dan jurnal shift. Nol kehilangan intent setelah restart dan nol efek finansial ganda. |

Catat spesifikasi server, jenis disk, ukuran pool, versi ERP, RTT, p95/p99, penggunaan CPU, latensi disk/WAL, tunggu lock dan umur pekerjaan tertua. Ukur byte tabel, indeks dan WAL per jam sibuk untuk menentukan ruang antrean sesuai durasi gangguan yang disepakati. Kesiapan untuk 50 kasir memerlukan hasil pada perangkat representatif. Jalankan uji beban PostgreSQL tersebut setelah penahanan tes database dicabut.
