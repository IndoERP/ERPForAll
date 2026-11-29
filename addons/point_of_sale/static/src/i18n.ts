/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
/**
 * Indonesian (`id_ID`) translations for POS Web terminal & promotion rejection explanations.
 */
import { registerTranslations, t } from "@erpforall/client";
import type { PromotionRejection } from "./wire.js";

const ID_CATALOG: Readonly<Record<string, string>> = {
  // Navigation & header
  "POS Terminal": "Terminal POS",
  "Registers & Shifts": "Gerai & Shift",
  "Sell": "Jual",
  "Payment": "Bayar",
  "Receipt": "Struk",
  "Returns": "Retur",
  "Cash & Close": "Kas & Tutup Shift",
  "Sync Queue": "Antrean Sinkronisasi",
  "Devices": "Perangkat",
  "Diagnostics": "Diagnostik",
  "Restaurant": "Restoran",
  "Back to Registers": "Kembali ke Gerai",
  "Back to ERP": "Keluar ke ERP",
  "Fullscreen": "Layar Penuh",
  "Exit Fullscreen": "Keluar Layar Penuh",
  "Install POS App": "Pasang Aplikasi POS",

  // Register & shift selector
  "Choose a register and shift": "Pilih gerai dan shift",
  "Open Shift": "Buka Shift",
  "Resume Shift": "Lanjutkan Shift",
  "Schedule Shift": "Jadwalkan Shift",
  "Manage Shifts": "Kelola Shift",
  "No shifts assigned to your account for this register.": "Belum ada shift yang ditugaskan ke akun Anda di gerai ini.",
  "Opening cash": "Kas awal",
  "Scheduled": "Terjadwal",
  "Open": "Terbuka",
  "Closed": "Tertutup",
  "Cashier": "Kasir",
  "Company": "Perusahaan",
  "Local queue pending: {count}": "Antrean lokal tertunda: {count}",
  "Online": "Terhubung",
  "Offline": "Offline",
  "Updating prices…": "Memperbarui harga…",

  // Sell screen
  "Products": "Produk",
  "Cart ({count})": "Keranjang ({count})",
  "Scan barcode or search product…": "Pindai barcode atau cari produk…",
  "Scan mode": "Mode pindai",
  "Item": "Barang",
  "Member Card": "Kartu Member",
  "Voucher": "Voucher",
  "Hold Draft": "Tahan Draf",
  "Held Drafts ({count})": "Draf Tertahan ({count})",
  "Held drafts are stored on this device only.": "Draf tertahan hanya tersimpan di perangkat ini.",
  "Resume": "Lanjutkan",
  "Discard": "Hapus",
  "Clear Cart": "Kosongkan",
  "Promo code": "Kode promo",
  "Apply": "Terapkan",
  "Remove": "Hapus",
  "Customer & Member": "Pelanggan & Member",
  "Find member card or customer…": "Cari kartu member atau pelanggan…",
  "Posted points": "Poin dibukukan",
  "Estimated earn": "Estimasi poin",
  "Gift": "Hadiah",
  "Subtotal": "Subtotal",
  "Discount": "Diskon",
  "Tax": "Pajak",
  "Total": "Total",
  "Pay {amount}": "Bayar {amount}",
  "No matching products.": "Produk tidak ditemukan.",
  "Cart is empty. Scan a barcode or pick a product.": "Keranjang kosong. Pindai barcode atau pilih produk.",
  "Gift-only items are added automatically by promotions.": "Item hadiah hanya ditambahkan otomatis oleh promosi.",
  "Member card belongs to {owner}. Replace current customer?": "Kartu member milik {owner}. Ganti pelanggan saat ini?",
  "Replace customer": "Ganti pelanggan",
  "Keep current": "Pertahankan",
  "Redeem Points": "Tukar Poin",
  "Refresh Balance": "Segarkan Saldo",

  // Payment screen
  "Amount due": "Sisa bayar",
  "Total paid": "Total dibayar",
  "Change": "Kembalian",
  "Cash": "Tunai",
  "Bank": "Bank",
  "Issue customer invoice": "Terbitkan faktur pelanggan",
  "Select a customer before requesting an invoice.": "Pilih pelanggan sebelum meminta faktur.",
  "Receive {amount}": "Terima {amount}",
  "Submitting…": "Mengirim…",
  "Exact": "Pas",
  "Add Tender": "Tambah Tender",
  "Voucher code": "Kode voucher",
  "Voucher amount": "Nominal voucher",
  "Reserve Voucher": "Reservasi Voucher",
  "Release Voucher": "Lepaskan Voucher",
  "Vouchers require an online connection.": "Voucher memerlukan koneksi internet.",
  "Back to Cart": "Kembali ke Keranjang",
  "Offline mode: cash only": "Mode offline: hanya tunai",
  "Offline payment blocked": "Pembayaran offline diblokir",

  // Receipt & returns
  "Print": "Cetak",
  "Reprint": "Cetak Ulang",
  "DUPLICATE": "DUPLIKAT",
  "Pending sync": "Menunggu sinkronisasi",
  "Awaiting manager review": "Menunggu verifikasi manajer",
  "Next Transaction": "Transaksi Berikutnya",
  "Paper width": "Lebar kertas",
  "Return Items": "Retur Barang",
  "Original receipt": "Struk asli",
  "Refund reason": "Alasan retur",
  "Return quantity": "Jumlah retur",
  "Refund method": "Metode pengembalian",
  "Issue refund voucher": "Terbitkan voucher retur",
  "Process Refund": "Proses Retur",
  "Lookup Receipt": "Cari Struk",

  // Cash & shift close
  "Cash In / Out": "Kas Masuk / Keluar",
  "Cash In": "Kas Masuk",
  "Cash Out": "Kas Keluar",
  "Amount": "Nominal",
  "Reason": "Alasan",
  "Record Movement": "Catat Gerakan Kas",
  "Close Shift": "Tutup Shift",
  "Expected cash": "Kas seharusnya",
  "Counted cash": "Hitungan fisik kas",
  "Variance": "Selisih kas",
  "Closing note": "Catatan penutupan",
  "Variance exceeds tolerance. A Retail Manager must authorize closing with a note.": "Selisih melampaui toleransi. Manajer Retail harus mengotorisasi penutupan dengan catatan.",
  "View Closing Journal": "Lihat Jurnal Penutupan",
  "Open Shift Summary": "Ringkasan Shift",

  // Sync queue statuses
  "Saved on device": "Tersimpan di perangkat",
  "Awaiting server confirmation": "Menunggu kepastian server",
  "Accepted": "Diterima",
  "Needs manager review": "Perlu tinjauan manajer",
  "Rejected": "Ditolak",
  "Check Status": "Periksa Status",
  "Accept Late Receipt": "Terima Struk Terlambat",
  "Reload Quote": "Perbarui Penawaran",
  "No queued transactions on this device.": "Tidak ada antrean transaksi di perangkat ini.",

  // Devices & diagnostics
  "Receipt Printer": "Printer Struk",
  "Kitchen Printers": "Printer Dapur",
  "Barcode Scanner": "Pemindai Barcode",
  "Test Print": "Cetak Contoh",
  "Test Scan": "Uji Pindai",
  "Register Events": "Jurnal Event Gerai",
  "Poll Events": "Muat Event",
  "Catalog age": "Usia katalog",
  "Queue depth": "Jumlah antrean",
  "Last ACK latency": "Latensi ACK terakhir",
  "Last Request ID": "ID Permintaan terakhir",
  "Pause new sales (drain mode)": "Hentikan penjualan baru (mode kuras)",
  "Resume sales": "Lanjutkan penjualan",

  // Promotion rejection reasons
  "Requires an online connection to verify shared promotion quota.": "Memerlukan koneksi online untuk memeriksa kuota promo bersama.",
  "Attach an eligible member card to unlock this offer.": "Pasang kartu member yang sesuai untuk menggunakan promo ini.",
  "Enter the required promotion code to activate this offer.": "Masukkan kode promo yang sesuai untuk mengaktifkan penawaran ini.",
  "This promotion's quota has been exhausted.": "Kuota promo ini sudah habis.",
  "Cart items or minimum spend/quantity threshold not yet met.": "Syarat produk atau batas minimum belanja/jumlah belum terpenuhi.",
  "Pay with an eligible payment method to apply this offer.": "Gunakan metode pembayaran yang memenuhi syarat untuk promo ini.",
  "No eligible payment amount or remaining subtotal for this offer.": "Belum ada nominal pembayaran atau subtotal yang memenuhi syarat promo ini.",
  "Offer did not produce a discount or gift for this basket.": "Promo tidak menghasilkan potongan atau hadiah untuk keranjang ini.",
};

let registered = false;
export function ensurePosTranslations(): void {
  if (registered) return;
  registered = true;
  registerTranslations("id_ID", ID_CATALOG);
}

export function describeRejectionReason(rejection: PromotionRejection): string {
  switch (rejection.reason) {
    case "online_quota_required":
      return t("Requires an online connection to verify shared promotion quota.");
    case "member_required":
      return t("Attach an eligible member card to unlock this offer.");
    case "code_required":
      return t("Enter the required promotion code to activate this offer.");
    case "quota_exhausted":
      return t("This promotion's quota has been exhausted.");
    case "target_or_threshold_not_met":
      return t("Cart items or minimum spend/quantity threshold not yet met.");
    case "eligible_payment_required":
      return t("Pay with an eligible payment method to apply this offer.");
    case "no_eligible_payment_or_subtotal":
      return t("No eligible payment amount or remaining subtotal for this offer.");
    case "no_reward":
      return t("Offer did not produce a discount or gift for this basket.");
    default:
      return rejection.reason;
  }
}
