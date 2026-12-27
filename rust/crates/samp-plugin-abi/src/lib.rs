//! samp-plugin-abi — C ABI v1 untuk plugin Rust server SA-MP (Fase 8, P0).
//!
//! Crate ini hanya berisi definisi ABI: konstanta, tipe `#[repr(C)]`,
//! tipe fungsi `extern "C"`, parser signature native, dan helper kecil.
//! Tidak ada logika host/plugin di sini; host (server) dan plugin
//! (static-link maupun cdylib pihak ketiga) sama-sama bergantung pada
//! definisi ini agar layout dan semantiknya identik di kedua sisi.
//! Dokumentasi untuk penulis plugin pihak ketiga: `docs/plugin-abi-v1.md`.
//!
//! # Prinsip ABI
//!
//! - **C ABI, bukan Rust ABI.** Semua struct `#[repr(C)]`, semua fungsi
//!   `extern "C"`. Tidak ada `String`/`Vec`/trait object/`bool`/enum Rust
//!   yang melintasi batas; boolean dan enum dikirim sebagai `u32`/`i32`.
//! - **Berversi.** Setiap struct diawali `struct_size: u32`. Pihak yang
//!   mengisi struct wajib mengisinya dengan `size_of::<T>()` versinya;
//!   pihak yang membaca tidak boleh membaca field di luar `struct_size`
//!   yang dilaporkan. Minor baru hanya menambah field di akhir struct
//!   dan/atau capability bit baru; mayor baru boleh mengubah layout.
//! - **Cell tetap `i32`.** Nilai Pawn (termasuk bit `f32`) melintasi ABI
//!   sebagai `i32`. Plugin tidak pernah memegang pointer ke data segment
//!   AMX; string/array diserahkan host sebagai pointer + panjang, dan
//!   hasil string/array/reference ditulis balik lewat fungsi host
//!   `write_string_out` / `write_array_out` / `write_ref`.
//! - **String adalah UTF-8 + panjang eksplisit**, tidak pernah
//!   NUL-terminated. Pointer string boleh null hanya bila panjangnya 0.
//! - **Tidak ada unwind melintasi ABI.** Fungsi `extern "C"` di kedua sisi
//!   wajib menangkap panic/exception sendiri dan mengembalikan kode error.
//! - **Kepemilikan memori tidak berpindah.** Pointer yang diterima hanya
//!   valid selama panggilan berlangsung (kecuali dinyatakan lain per
//!   field); tidak ada pihak yang membebaskan memori pihak lain.
//! - **Thread.** Native Pawn, forward Pawn, dan callback plugin berjalan
//!   di main thread server. Kerja async memakai `spawn_async` host dan
//!   hasilnya dikirim balik lewat `post_main_thread`.
//!
//! # Keselamatan
//!
//! Hampir semua tipe di crate ini adalah definisi layout mentah: membuat
//! atau membaca nilainya dari pointer mentah adalah `unsafe` dan
//! invariansi per tipe didokumentasikan pada masing-masing item. Helper
//! aman yang tersedia hanya konstruktor [`SampArg::cell`],
//! [`SampArg::float`], [`SampArg::str`], dan parser [`parse_signature`].

use std::ffi::c_void;
use std::fmt;

// ---------------------------------------------------------------------------
// Versi ABI + entry point
// ---------------------------------------------------------------------------

/// Versi mayor ABI plugin yang didefinisikan crate ini.
///
/// Host menolak plugin yang melaporkan mayor berbeda dengan
/// [`ERR_ABI`]; layout struct boleh berubah antar-mayor.
pub const SAMP_PLUGIN_ABI_MAJOR: u32 = 1;

/// Versi minor ABI plugin yang didefinisikan crate ini.
///
/// Minor yang lebih baru hanya menambah field di akhir struct dan/atau
/// capability bit baru, jadi host minor lama tetap bisa memuat plugin
/// minor baru selama plugin memeriksa `struct_size` dan tidak memakai
/// capability yang tidak didukung host.
pub const SAMP_PLUGIN_ABI_MINOR: u32 = 1;

/// Nama simbol entry point yang wajib diekspor cdylib plugin.
///
/// Simbol ini bertipe [`SampPluginInitFn`]. Plugin static-link tidak
/// mengekspor simbol ini; ia mendaftarkan fungsi init yang sama langsung
/// ke registry host.
pub const SAMP_PLUGIN_INIT_SYMBOL: &str = "samp_rs_plugin_init";

// ---------------------------------------------------------------------------
// Capability bits (SampPluginInfo::capabilities)
// ---------------------------------------------------------------------------

/// Plugin memakai callback `on_tick` (dipanggil tiap tick main thread).
///
/// Tanpa bit ini host tidak memanggil `on_tick` walaupun field-nya terisi,
/// agar plugin yang tidak butuh tick tidak membebani loop server.
pub const CAP_TICK: u64 = 1 << 0;

/// Plugin memakai `spawn_async` / `post_main_thread` host.
pub const CAP_ASYNC: u64 = 1 << 1;

/// Plugin memakai `set_timer` / `cancel_timer` host.
pub const CAP_TIMER: u64 = 1 << 2;

/// Plugin memanggil forward/callback Pawn lewat `call_forward`.
pub const CAP_FORWARD: u64 = 1 << 3;

/// Plugin membaca state entitas server lewat API baca host
/// (`get_player_state`, ditambahkan minor 1) dan/atau memanggil
/// native core lewat `call_core_native` (minor 1).
///
/// Plugin yang memakai kedua fungsi itu wajib memeriksa
/// `SampHostApi::struct_size` mencakup field-nya (host minor 0 tidak
/// punya field tersebut) — SDK melakukannya.
pub const CAP_ENTITY_READ: u64 = 1 << 4;

/// Plugin mendaftarkan/menangani perintah RCON.
///
/// Sama seperti [`CAP_ENTITY_READ`], bit ini dicadangkan di v1.0 dan
/// fungsi registrasinya menyusul pada minor berikutnya.
pub const CAP_RCON: u64 = 1 << 5;

// ---------------------------------------------------------------------------
// Kode error (i32; 0 = sukses, negatif = error)
// ---------------------------------------------------------------------------

/// Sukses.
pub const SAMP_OK: i32 = 0;

/// Versi ABI tidak dikenal/tidak cocok, atau `struct_size` terlalu kecil
/// untuk field wajib.
pub const ERR_ABI: i32 = -1;

/// Nama native yang didaftarkan sudah dipakai plugin/core lain.
/// Registrasi duplikat tidak pernah menimpa native yang sudah ada.
pub const ERR_DUPLICATE_NATIVE: i32 = -2;

/// Signature native/forward tidak valid (lihat [`parse_signature`]) atau
/// tidak cocok dengan argumen yang diberikan.
pub const ERR_BAD_SIGNATURE: i32 = -3;

/// Panggilan yang hanya boleh dari main thread dilakukan dari thread lain.
/// Gunakan `post_main_thread` untuk memindahkan kerja ke main thread.
pub const ERR_NOT_MAIN_THREAD: i32 = -4;

/// Plugin sedang dinonaktifkan host (mis. sesudah panic berulang);
/// native-nya mengembalikan error ini sampai server restart.
pub const ERR_PLUGIN_DISABLED: i32 = -5;

/// Argumen tidak valid: pointer null padahal panjang > 0, UTF-8 tidak
/// valid, indeks argumen di luar rentang, kapasitas tidak cukup, dsb.
pub const ERR_INVALID_ARG: i32 = -6;

/// Yang dicari tidak ditemukan: forward tidak ada di script tujuan,
/// timer id tidak dikenal, key config tidak ada, dsb.
pub const ERR_NOT_FOUND: i32 = -7;

// ---------------------------------------------------------------------------
// Level log (SampHostApi::log)
// ---------------------------------------------------------------------------

/// Log informasi biasa.
pub const LOG_INFO: u32 = 0;
/// Log peringatan: keadaan tidak ideal tetapi server tetap jalan.
pub const LOG_WARN: u32 = 1;
/// Log error: operasi gagal.
pub const LOG_ERROR: u32 = 2;
/// Log debug; host boleh membuangnya kecuali mode debug aktif.
pub const LOG_DEBUG: u32 = 3;

// ---------------------------------------------------------------------------
// Jenis script (on_script_load / on_script_unload)
// ---------------------------------------------------------------------------

/// Script adalah gamemode (tepat satu yang aktif pada satu waktu).
pub const SCRIPT_GAMEMODE: u32 = 0;
/// Script adalah filterscript (boleh banyak yang aktif bersamaan).
pub const SCRIPT_FILTERSCRIPT: u32 = 1;

// ---------------------------------------------------------------------------
// Target forward (SampHostApi::call_forward)
// ---------------------------------------------------------------------------

/// Panggil forward hanya di gamemode.
pub const FWD_GAMEMODE: u32 = 0;
/// Panggil forward di semua filterscript aktif.
pub const FWD_FILTERSCRIPTS: u32 = 1;
/// Panggil forward di semua filterscript dulu, lalu gamemode
/// (urutan yang sama dengan callback core server).
pub const FWD_ALL: u32 = 2;

// ---------------------------------------------------------------------------
// Jenis argumen (SampArg::kind)
// ---------------------------------------------------------------------------

/// Cell masuk: `cell` adalah nilai `i32` (termasuk handle/tag Pawn).
pub const ARG_CELL: u32 = 0;
/// Float masuk: `cell` adalah bit pattern `f32` (`f32::to_bits` sebagai
/// `i32`), persis representasi cell Pawn.
pub const ARG_FLOAT: u32 = 1;
/// String masuk: `ptr`/`len` adalah byte UTF-8 (tanpa NUL terminator).
pub const ARG_STR: u32 = 2;
/// Array masuk: `ptr` menunjuk `len` cell `i32` berurutan.
pub const ARG_ARRAY: u32 = 3;
/// String keluar: `len` adalah kapasitas buffer Pawn dalam cell
/// (termasuk tempat NUL terminator di sisi Pawn). Isi ditulis plugin
/// lewat `write_string_out`, bukan lewat `ptr`.
pub const ARG_STR_OUT: u32 = 4;
/// Array keluar: `len` adalah kapasitas buffer Pawn dalam cell.
/// Isi ditulis plugin lewat `write_array_out`, bukan lewat `ptr`.
pub const ARG_ARRAY_OUT: u32 = 5;
/// Reference cell in/out: `cell` adalah nilai awal; nilai akhir ditulis
/// plugin lewat `write_ref`.
pub const ARG_REF: u32 = 6;

// ---------------------------------------------------------------------------
// Signature native
// ---------------------------------------------------------------------------

/// Satu token signature native/forward.
///
/// Signature adalah string token satu karakter per argumen logis, mis.
/// `"isf"` = cell, string masuk, float. Token string/array keluar dan
/// array masuk mengonsumsi dua argumen Pawn (alamat + ukuran), sisanya
/// satu; lihat [`SigToken::pawn_arg_count`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SigToken {
    /// `i` — cell masuk (1 argumen Pawn), [`ARG_CELL`].
    Cell,
    /// `f` — float masuk (1 argumen Pawn), [`ARG_FLOAT`].
    Float,
    /// `s` — string masuk (1 argumen Pawn: alamat string),
    /// [`ARG_STR`]. Host yang membaca string dari memori script dan
    /// menyerahkannya sebagai UTF-8.
    StrIn,
    /// `S` — string keluar (2 argumen Pawn: alamat buffer + ukuran),
    /// [`ARG_STR_OUT`].
    StrOut,
    /// `a` — array masuk (2 argumen Pawn: alamat + ukuran),
    /// [`ARG_ARRAY`].
    ArrayIn,
    /// `A` — array keluar (2 argumen Pawn: alamat buffer + ukuran),
    /// [`ARG_ARRAY_OUT`].
    ArrayOut,
    /// `r` — reference cell in/out (1 argumen Pawn: alamat cell),
    /// [`ARG_REF`].
    Ref,
    /// `v` — variadic: sisa argumen Pawn, semuanya cell. Hanya boleh
    /// sebagai token terakhir. Tiap argumen sisa diserahkan sebagai
    /// [`SampArg`] terpisah berkind [`ARG_CELL`] sesudah argumen tetap.
    Variadic,
}

impl SigToken {
    /// Jumlah argumen Pawn tetap yang dikonsumsi token ini.
    ///
    /// [`SigToken::Variadic`] mengembalikan 0: jumlah argumen sisanya
    /// tidak tetap (boleh nol), jadi nilai ini adalah jumlah minimum
    /// argumen Pawn untuk signature yang memuat variadic.
    pub fn pawn_arg_count(self) -> usize {
        match self {
            SigToken::Cell | SigToken::Float | SigToken::StrIn | SigToken::Ref => 1,
            SigToken::StrOut | SigToken::ArrayIn | SigToken::ArrayOut => 2,
            SigToken::Variadic => 0,
        }
    }

    /// Nilai [`SampArg::kind`] yang diserahkan host untuk token ini.
    ///
    /// Untuk [`SigToken::Variadic`] ini adalah [`ARG_CELL`], kind tiap
    /// argumen sisa.
    pub fn arg_kind(self) -> u32 {
        match self {
            SigToken::Cell | SigToken::Variadic => ARG_CELL,
            SigToken::Float => ARG_FLOAT,
            SigToken::StrIn => ARG_STR,
            SigToken::ArrayIn => ARG_ARRAY,
            SigToken::StrOut => ARG_STR_OUT,
            SigToken::ArrayOut => ARG_ARRAY_OUT,
            SigToken::Ref => ARG_REF,
        }
    }
}

/// Error parsing signature; lihat [`parse_signature`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SigError {
    /// Karakter bukan token yang dikenal. `position` adalah indeks byte
    /// karakter tersebut di dalam string signature.
    UnknownToken {
        /// Karakter yang tidak dikenal.
        ch: char,
        /// Indeks byte `ch` di dalam signature.
        position: usize,
    },
    /// Token `v` (variadic) muncul bukan sebagai token terakhir.
    /// `position` adalah indeks byte token `v` tersebut.
    VariadicNotLast {
        /// Indeks byte token `v` di dalam signature.
        position: usize,
    },
}

impl fmt::Display for SigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            SigError::UnknownToken { ch, position } => {
                write!(f, "token signature tidak dikenal {ch:?} di byte {position}")
            }
            SigError::VariadicNotLast { position } => {
                write!(
                    f,
                    "token variadic 'v' di byte {position} bukan token terakhir"
                )
            }
        }
    }
}

impl std::error::Error for SigError {}

/// Parse string signature native/forward menjadi daftar [`SigToken`].
///
/// Token yang dikenal: `i` cell, `f` float, `s` string masuk,
/// `S` string keluar, `a` array masuk, `A` array keluar,
/// `r` reference cell in/out, `v` variadic (hanya boleh terakhir).
/// Signature kosong valid dan berarti native tanpa argumen.
///
/// # Error
///
/// Mengembalikan [`SigError::UnknownToken`] untuk karakter lain apa pun
/// (termasuk spasi dan kurung siku gaya `.inc` seperti `s[128]` — ukuran
/// buffer bukan bagian signature ABI ini, ukuran datang dari argumen
/// Pawn saat runtime), dan [`SigError::VariadicNotLast`] bila `v` bukan
/// token terakhir.
pub fn parse_signature(sig: &str) -> Result<Vec<SigToken>, SigError> {
    let mut tokens = Vec::with_capacity(sig.len());
    let mut chars = sig.char_indices().peekable();
    while let Some((position, ch)) = chars.next() {
        let token = match ch {
            'i' => SigToken::Cell,
            'f' => SigToken::Float,
            's' => SigToken::StrIn,
            'S' => SigToken::StrOut,
            'a' => SigToken::ArrayIn,
            'A' => SigToken::ArrayOut,
            'r' => SigToken::Ref,
            'v' => {
                if chars.peek().is_some() {
                    return Err(SigError::VariadicNotLast { position });
                }
                SigToken::Variadic
            }
            _ => return Err(SigError::UnknownToken { ch, position }),
        };
        tokens.push(token);
    }
    Ok(tokens)
}

// ---------------------------------------------------------------------------
// Argumen
// ---------------------------------------------------------------------------

/// Satu argumen logis yang melintasi ABI (native maupun forward).
///
/// Satu `SampArg` per token signature (token variadic menghasilkan satu
/// `SampArg` per argumen sisa), bukan per argumen Pawn: token dua
/// argumen Pawn seperti `S` tetap satu `SampArg` dengan `len` =
/// kapasitas. Indeks `arg_index` pada `write_string_out` /
/// `write_array_out` / `write_ref` adalah indeks `SampArg` ini di dalam
/// [`SampNativeCall::args`], bukan indeks argumen Pawn.
///
/// # Invariansi
///
/// Field yang bermakna bergantung pada `kind` (konstanta `ARG_*`):
///
/// - [`ARG_CELL`] / [`ARG_FLOAT`] / [`ARG_REF`]: `cell` bermakna
///   (untuk float: bit pattern `f32`); `ptr` null dan `len` 0.
/// - [`ARG_STR`]: `ptr`/`len` menunjuk `len` byte UTF-8 valid tanpa NUL
///   terminator; `ptr` boleh null hanya bila `len == 0`. Byte hanya
///   valid selama panggilan yang menyerahkannya berlangsung.
/// - [`ARG_ARRAY`]: `ptr` menunjuk `len` cell `i32` berurutan dan
///   ter-align untuk `i32`; `ptr` boleh null hanya bila `len == 0`.
///   Hanya valid selama panggilan berlangsung.
/// - [`ARG_STR_OUT`] / [`ARG_ARRAY_OUT`]: `len` adalah kapasitas buffer
///   Pawn dalam cell; `ptr` null dan tidak boleh ditulis langsung —
///   hasil ditulis lewat fungsi host `write_*` dengan `call_ctx`
///   panggilan yang sedang berjalan.
/// - `kind` lain tidak dikenal penerima dan harus ditolak dengan
///   [`ERR_INVALID_ARG`], bukan ditebak.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct SampArg {
    /// Jenis argumen: salah satu konstanta `ARG_*`.
    pub kind: u32,
    /// Nilai cell untuk [`ARG_CELL`], bit `f32` untuk [`ARG_FLOAT`],
    /// nilai awal untuk [`ARG_REF`]; 0 untuk kind lain.
    pub cell: i32,
    /// Pointer data untuk [`ARG_STR`] (byte UTF-8) dan [`ARG_ARRAY`]
    /// (cell `i32`); null untuk kind lain.
    pub ptr: *const u8,
    /// Panjang byte untuk [`ARG_STR`], jumlah cell untuk [`ARG_ARRAY`],
    /// kapasitas cell untuk [`ARG_STR_OUT`]/[`ARG_ARRAY_OUT`]; 0 untuk
    /// kind lain.
    pub len: u32,
}

impl SampArg {
    /// Argumen cell masuk bernilai `value`.
    pub fn cell(value: i32) -> Self {
        SampArg {
            kind: ARG_CELL,
            cell: value,
            ptr: std::ptr::null(),
            len: 0,
        }
    }

    /// Argumen float masuk; bit pattern `f32` disimpan di `cell`
    /// persis seperti representasi cell Pawn.
    pub fn float(value: f32) -> Self {
        SampArg {
            kind: ARG_FLOAT,
            cell: value.to_bits() as i32,
            ptr: std::ptr::null(),
            len: 0,
        }
    }

    /// Argumen string masuk yang meminjam `s`.
    ///
    /// `ptr`/`len` menunjuk byte `s` tanpa NUL terminator; `s` harus
    /// tetap hidup dan tidak berubah selama `SampArg` ini dipakai
    /// panggilan ABI. Panjang di atas `u32::MAX` byte terpotong —
    /// string sebesar itu tidak realistis untuk native Pawn, dan
    /// pemanggil yang ragu wajib memeriksa panjangnya sendiri.
    pub fn str(s: &str) -> Self {
        SampArg {
            kind: ARG_STR,
            cell: 0,
            ptr: s.as_ptr(),
            len: u32::try_from(s.len()).unwrap_or(u32::MAX),
        }
    }
}

/// Baca string UTF-8 dari pasangan pointer + panjang gaya ABI.
///
/// Mengembalikan `None` bila `ptr` null dengan `len > 0`, atau byte-nya
/// bukan UTF-8 valid. `ptr` null dengan `len == 0` adalah string kosong.
///
/// # Safety
///
/// Pemanggil wajib menjamin: bila `len > 0`, `ptr` menunjuk `len` byte
/// yang terinisialisasi dan dapat dibaca; byte tersebut tidak diubah
/// pihak lain selama referensi hasil masih dipakai; dan total ukuran
/// tidak melebihi `isize::MAX` byte. Pelanggaran adalah UB, sama seperti
/// [`std::slice::from_raw_parts`].
pub unsafe fn str_from_raw<'a>(ptr: *const u8, len: u32) -> Option<&'a str> {
    if len == 0 {
        return Some("");
    }
    if ptr.is_null() {
        return None;
    }
    // SAFETY: pemanggil menjamin ptr/len valid dan stabil selama 'a,
    // sesuai kontrak fungsi ini.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
    std::str::from_utf8(bytes).ok()
}

/// Konteks satu panggilan native Pawn ke plugin.
///
/// Host mengisi struct ini di stack-nya dan menyerahkan pointer-nya ke
/// [`SampNativeFn`] plugin. Plugin membaca `args`, menulis hasil
/// string/array/reference lewat fungsi `write_*` di `host` dengan
/// `call_ctx` ini, lalu mengembalikan nilai cell native sebagai `i32`
/// (nilai balik native, bukan kode error ABI; konvensi error per native
/// didokumentasikan plugin masing-masing).
///
/// # Invariansi
///
/// - `struct_size` adalah `size_of::<SampNativeCall>()` versi host;
///   plugin tidak membaca field di luar ukuran itu.
/// - `args` menunjuk `arg_count` [`SampArg`] berurutan (satu per token
///   signature, variadic di-expand), atau null hanya bila
///   `arg_count == 0`. Array dan data yang ditunjuknya hanya valid
///   selama panggilan native berlangsung.
/// - `host` menunjuk tabel [`SampHostApi`] host yang sama dengan yang
///   diterima saat init; valid selama plugin termuat.
/// - `call_ctx` opaque milik host: plugin hanya meneruskannya apa adanya
///   ke `write_string_out` / `write_array_out` / `write_ref` selama
///   panggilan ini berlangsung. Menyimpannya untuk dipakai sesudah
///   panggilan kembali, atau men-dereference-nya, adalah UB.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct SampNativeCall {
    /// Ukuran struct versi host dalam byte.
    pub struct_size: u32,
    /// Array `arg_count` argumen logis; null hanya bila `arg_count == 0`.
    pub args: *const SampArg,
    /// Jumlah elemen di `args`.
    pub arg_count: u32,
    /// Tabel fungsi host.
    pub host: *const SampHostApi,
    /// Konteks opaque host untuk `write_*`; hanya valid selama panggilan.
    pub call_ctx: *mut c_void,
}

// ---------------------------------------------------------------------------
// Tipe fungsi callback
// ---------------------------------------------------------------------------

/// Fungsi native Pawn yang didaftarkan plugin lewat `register_native`.
///
/// Dipanggil host di main thread tiap script memanggil native tersebut.
/// `user_data` adalah pointer yang diberikan plugin saat registrasi
/// (milik plugin; host tidak men-dereference maupun membebaskannya).
/// Nilai balik adalah nilai cell yang diterima script Pawn.
///
/// Implementasi wajib tidak unwind melintasi ABI: tangkap panic sendiri
/// dan kembalikan nilai error yang didokumentasikan native tersebut.
pub type SampNativeFn =
    unsafe extern "C" fn(user_data: *mut c_void, call: *const SampNativeCall) -> i32;

/// Callback sekali jalan untuk `post_main_thread` / `spawn_async`.
///
/// `user_data` milik plugin dan diteruskan apa adanya; plugin
/// bertanggung jawab atas masa hidupnya sampai callback terpanggil.
/// Host menjamin callback terpanggil tepat sekali selama plugin termuat
/// dan server belum shutdown; saat shutdown callback yang belum jalan
/// boleh dibuang tanpa dipanggil, jadi `user_data` tidak boleh
/// mengandalkan callback untuk membebaskan resource kritis.
pub type SampCallbackFn = unsafe extern "C" fn(user_data: *mut c_void);

/// Callback timer untuk `set_timer`; berjalan di main thread.
///
/// `user_data` milik plugin. Untuk timer berulang, callback terpanggil
/// tiap interval sampai `cancel_timer` atau plugin unload; plugin wajib
/// menjaga `user_data` tetap valid selama timer aktif.
pub type SampTimerFn = unsafe extern "C" fn(user_data: *mut c_void);

// ---------------------------------------------------------------------------
// Callback plugin (host memanggil plugin)
// ---------------------------------------------------------------------------

/// Tabel callback lifecycle plugin; diisi plugin di dalam
/// [`SampPluginInfo`] saat init.
///
/// Semua field boleh `None` bila plugin tidak membutuhkannya, kecuali
/// `on_load` yang praktis wajib untuk plugin yang mendaftarkan native.
/// Callback berjalan di main thread dan wajib tidak unwind melintasi ABI.
///
/// # Invariansi
///
/// - `struct_size` diisi plugin dengan `size_of::<SampPluginCallbacks>()`
///   versinya; host tidak membaca field di luar ukuran itu dan
///   menganggap field yang tidak tercakup sebagai `None`.
/// - `user_data` setiap callback adalah [`SampPluginInfo::user_data`]
///   milik plugin; host meneruskannya apa adanya.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct SampPluginCallbacks {
    /// Ukuran struct versi plugin dalam byte.
    pub struct_size: u32,
    /// Dipanggil sekali sesudah init berhasil, sebelum script pertama
    /// dimuat. Di sinilah plugin mendaftarkan native lewat
    /// `register_native` host. Mengembalikan [`SAMP_OK`] bila sukses;
    /// nilai negatif membatalkan pemuatan plugin.
    pub on_load:
        Option<unsafe extern "C" fn(user_data: *mut c_void, host: *const SampHostApi) -> i32>,
    /// Dipanggil sekali saat shutdown server (plugin tidak hot-reload
    /// di ABI v1). Sesudah ini host tidak memanggil callback/native
    /// plugin lagi dan cdylib boleh di-unload.
    pub on_unload: Option<unsafe extern "C" fn(user_data: *mut c_void)>,
    /// Dipanggil tiap tick server dengan `dt_ms` milidetik sejak tick
    /// sebelumnya. Hanya dipanggil bila plugin menyatakan [`CAP_TICK`].
    /// Wajib singkat: callback lama menahan tick server.
    pub on_tick: Option<unsafe extern "C" fn(user_data: *mut c_void, dt_ms: u32)>,
    /// Dipanggil sesudah script dimuat. `kind` adalah
    /// [`SCRIPT_GAMEMODE`] atau [`SCRIPT_FILTERSCRIPT`]; `script_id`
    /// unik selama script itu hidup dan dipakai plugin untuk state
    /// per-script.
    pub on_script_load:
        Option<unsafe extern "C" fn(user_data: *mut c_void, script_id: u32, kind: u32)>,
    /// Dipanggil sebelum script di-unload, dengan `script_id`/`kind`
    /// yang sama seperti `on_script_load`-nya. Plugin wajib membersihkan
    /// state per-script di sini; sesudah ini forward ke script tersebut
    /// gagal dengan [`ERR_NOT_FOUND`].
    pub on_script_unload:
        Option<unsafe extern "C" fn(user_data: *mut c_void, script_id: u32, kind: u32)>,
}

/// Identitas + kemampuan plugin; diisi plugin saat init.
///
/// Host menyediakan `out_info` yang sudah di-nol-kan, plugin mengisi
/// semua field termasuk `struct_size`, lalu mengembalikan [`SAMP_OK`].
/// Host menyalin isi struct ini; pointer nama/versi harus tetap valid
/// selama plugin termuat (praktiknya string statis).
///
/// # Invariansi
///
/// - `struct_size` = `size_of::<SampPluginInfo>()` versi plugin; host
///   menolak nilai yang lebih kecil dari ukuran minimum v1.0 dengan
///   [`ERR_ABI`] dan tidak membaca field di luar ukuran yang dilaporkan
///   (termasuk `callbacks` utuh — plugin minor lama yang struct-nya
///   lebih kecil tetap harus mencakup field v1.0).
/// - `abi_major`/`abi_minor` adalah versi ABI yang diminta plugin;
///   host menolak mayor yang tidak dikenal dengan [`ERR_ABI`].
/// - `name_ptr`/`name_len` dan `version_ptr`/`version_len` adalah UTF-8
///   tanpa NUL terminator, valid selama plugin termuat. Nama dipakai
///   host untuk log dan diagnostik; versi adalah string bebas
///   (disarankan semver).
/// - `capabilities` adalah bitmask `CAP_*` yang benar-benar dipakai
///   plugin; host boleh menolak capability yang tidak didukungnya.
/// - `user_data` milik plugin, diteruskan apa adanya ke semua callback
///   lifecycle; host tidak men-dereference maupun membebaskannya.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct SampPluginInfo {
    /// Ukuran struct versi plugin dalam byte.
    pub struct_size: u32,
    /// Versi mayor ABI yang diminta plugin.
    pub abi_major: u32,
    /// Versi minor ABI yang diminta plugin.
    pub abi_minor: u32,
    /// Nama plugin, UTF-8 `name_len` byte tanpa NUL terminator.
    pub name_ptr: *const u8,
    /// Panjang `name_ptr` dalam byte.
    pub name_len: u32,
    /// Versi plugin, UTF-8 `version_len` byte tanpa NUL terminator.
    pub version_ptr: *const u8,
    /// Panjang `version_ptr` dalam byte.
    pub version_len: u32,
    /// Bitmask `CAP_*` yang dipakai plugin.
    pub capabilities: u64,
    /// Pointer state plugin, diteruskan ke callback lifecycle.
    pub user_data: *mut c_void,
    /// Tabel callback lifecycle plugin.
    pub callbacks: SampPluginCallbacks,
}

// ---------------------------------------------------------------------------
// State pemain (SampHostApi::get_player_state, minor 1)
// ---------------------------------------------------------------------------

/// Snapshot state satu pemain yang terhubung (minor 1).
///
/// Diisi host lewat `get_player_state`; plugin menyediakan buffer
/// dengan `struct_size` = `size_of::<SampPlayerState>()` versinya.
/// Host hanya menulis field yang utuh tercakup `struct_size` itu
/// (minor mendatang boleh menambah field di akhir); `struct_size`
/// yang tidak mencakup `connected` ditolak [`ERR_ABI`].
///
/// Semantik nilai mengikuti pool dunia server: `x`/`y`/`z` posisi
/// pemain, `vw` virtual world, `interior` interior, dan
/// `camera_x`/`camera_y`/`camera_z` posisi kamera (aproksimasi
/// host bila posisi kamera client persis tidak diketahui — sama
/// seperti native `GetPlayerCameraPos`). Snapshot boleh basi
/// sampai satu tick server.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampPlayerState {
    /// Ukuran struct versi plugin dalam byte (diisi plugin).
    pub struct_size: u32,
    /// 1 bila pemain terhubung, 0 bila tidak.
    pub connected: u32,
    /// Posisi X pemain.
    pub x: f32,
    /// Posisi Y pemain.
    pub y: f32,
    /// Posisi Z pemain.
    pub z: f32,
    /// Virtual world pemain.
    pub vw: i32,
    /// Interior pemain.
    pub interior: i32,
    /// Posisi kamera X.
    pub camera_x: f32,
    /// Posisi kamera Y.
    pub camera_y: f32,
    /// Posisi kamera Z.
    pub camera_z: f32,
}

impl SampPlayerState {
    /// Nilai kosong dengan `struct_size` versi ini, siap diserahkan
    /// sebagai out-param `get_player_state`.
    pub fn empty() -> Self {
        SampPlayerState {
            struct_size: std::mem::size_of::<Self>() as u32,
            connected: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            vw: 0,
            interior: 0,
            camera_x: 0.0,
            camera_y: 0.0,
            camera_z: 0.0,
        }
    }
}

// ---------------------------------------------------------------------------
// Tabel fungsi host (plugin memanggil host)
// ---------------------------------------------------------------------------

/// Tabel fungsi yang disediakan host untuk plugin.
///
/// Host mengisi struct ini sebelum memanggil entry point plugin dan
/// menjaganya tetap valid selama plugin termuat. Plugin menyalin
/// pointer-nya (atau isi struct-nya) saat init.
///
/// # Invariansi
///
/// - `struct_size` = `size_of::<SampHostApi>()` versi host; plugin
///   tidak membaca/memanggil field di luar ukuran itu. Field fungsi
///   boleh `None` bila host tidak menyediakan kemampuan tersebut
///   (mis. capability tidak dinyatakan plugin) — plugin wajib memeriksa
///   `Option` sebelum memanggil, bukan mengasumsikan selalu terisi.
/// - `abi_major`/`abi_minor` adalah versi ABI host.
/// - `ctx` opaque milik host: diteruskan apa adanya sebagai argumen
///   pertama fungsi host yang memintanya; plugin tidak men-dereference.
/// - Kecuali dinyatakan lain per fungsi, fungsi host hanya boleh
///   dipanggil dari main thread; panggilan dari thread lain
///   mengembalikan [`ERR_NOT_MAIN_THREAD`]. Pengecualian yang aman dari
///   thread mana pun: `log`, `post_main_thread`, `spawn_async`,
///   `tick_count`.
/// - String yang diserahkan ke host adalah UTF-8 + panjang eksplisit
///   tanpa NUL terminator dan hanya perlu valid selama panggilan.
/// - Fungsi host tidak unwind melintasi ABI; kegagalan dilaporkan
///   sebagai kode error negatif (konstanta `ERR_*`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct SampHostApi {
    /// Ukuran struct versi host dalam byte.
    pub struct_size: u32,
    /// Versi mayor ABI host.
    pub abi_major: u32,
    /// Versi minor ABI host.
    pub abi_minor: u32,
    /// Konteks opaque host, diteruskan ke fungsi host di bawah.
    pub ctx: *mut c_void,

    /// Tulis baris log server. `level` salah satu `LOG_*`; `msg`
    /// UTF-8 `len` byte. Aman dipanggil dari thread mana pun.
    /// Secret (token, key) tidak boleh pernah di-log.
    pub log: Option<unsafe extern "C" fn(ctx: *mut c_void, level: u32, msg: *const u8, len: u32)>,

    /// Daftarkan native Pawn bernama `name` (UTF-8) dengan signature
    /// `sig` (format [`parse_signature`]). Hanya boleh dari main thread,
    /// praktisnya di dalam `on_load`. `user_data` diteruskan ke `func`
    /// tiap panggilan dan milik plugin.
    ///
    /// Mengembalikan [`SAMP_OK`], [`ERR_DUPLICATE_NATIVE`] bila nama
    /// sudah dipakai (native lama tidak ditimpa),
    /// [`ERR_BAD_SIGNATURE`] bila signature tidak valid, atau
    /// [`ERR_INVALID_ARG`] untuk nama kosong/bukan UTF-8.
    pub register_native: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            name: *const u8,
            name_len: u32,
            sig: *const u8,
            sig_len: u32,
            func: SampNativeFn,
            user_data: *mut c_void,
        ) -> i32,
    >,

    /// Panggil forward/callback Pawn bernama `name` dengan argumen
    /// sesuai signature `sig`. `target` salah satu `FWD_*`
    /// ([`FWD_ALL`] = filterscript dulu, lalu gamemode). `args` berisi
    /// satu [`SampArg`] per token signature; token keluar
    /// (`S`/`A`/`r`) tidak bermakna untuk forward dan ditolak dengan
    /// [`ERR_BAD_SIGNATURE`]. Bila `out_retval` tidak null, host menulis
    /// nilai balik cell forward ke sana (untuk [`FWD_ALL`]/
    ///    /// [`FWD_FILTERSCRIPTS`]: nilai balik panggilan terakhir).
    /// Hanya main thread.
    ///
    /// Mengembalikan [`SAMP_OK`], [`ERR_NOT_FOUND`] bila tidak ada
    /// script tujuan yang punya forward itu, [`ERR_BAD_SIGNATURE`],
    /// atau [`ERR_NOT_MAIN_THREAD`].
    pub call_forward: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            target: u32,
            name: *const u8,
            name_len: u32,
            sig: *const u8,
            sig_len: u32,
            args: *const SampArg,
            arg_count: u32,
            out_retval: *mut i32,
        ) -> i32,
    >,

    /// Tulis string hasil ke argumen [`ARG_STR_OUT`] indeks `arg_index`
    /// pada panggilan native yang sedang berjalan (`call_ctx` dari
    /// [`SampNativeCall`]). `ptr`/`len` UTF-8 tanpa NUL terminator;
    /// host mengurus konversi packed/unpacked Pawn dan memotong ke
    /// kapasitas buffer. Hanya valid selama panggilan native itu, di
    /// main thread.
    ///
    /// Mengembalikan [`SAMP_OK`] atau [`ERR_INVALID_ARG`] (indeks di
    /// luar rentang, argumen bukan string keluar, UTF-8 tidak valid).
    pub write_string_out: Option<
        unsafe extern "C" fn(
            call_ctx: *mut c_void,
            arg_index: u32,
            ptr: *const u8,
            len: u32,
        ) -> i32,
    >,

    /// Tulis `count` cell dari `ptr` ke argumen [`ARG_ARRAY_OUT`] indeks
    /// `arg_index` pada panggilan native yang sedang berjalan; host
    /// memotong ke kapasitas buffer Pawn. Hanya valid selama panggilan
    /// native itu, di main thread.
    pub write_array_out: Option<
        unsafe extern "C" fn(
            call_ctx: *mut c_void,
            arg_index: u32,
            ptr: *const i32,
            count: u32,
        ) -> i32,
    >,

    /// Tulis nilai akhir argumen [`ARG_REF`] indeks `arg_index` pada
    /// panggilan native yang sedang berjalan. Hanya valid selama
    /// panggilan native itu, di main thread.
    pub write_ref:
        Option<unsafe extern "C" fn(call_ctx: *mut c_void, arg_index: u32, value: i32) -> i32>,

    /// Antrekan `cb` untuk dijalankan di main thread pada tick
    /// berikutnya (dengan anggaran waktu per tick). Aman dipanggil dari
    /// thread mana pun; ini jalur wajib untuk mengembalikan hasil kerja
    /// async ke dunia Pawn.
    ///
    /// Mengembalikan [`SAMP_OK`], [`ERR_PLUGIN_DISABLED`], atau
    /// [`ERR_INVALID_ARG`].
    pub post_main_thread: Option<
        unsafe extern "C" fn(ctx: *mut c_void, cb: SampCallbackFn, user_data: *mut c_void) -> i32,
    >,

    /// Jalankan `cb` di runtime async bersama milik server (bukan main
    /// thread). Plugin tidak membuat runtime/thread pool sendiri.
    /// Hasil yang menyentuh Pawn wajib dikirim balik lewat
    /// `post_main_thread`. Aman dipanggil dari thread mana pun.
    ///
    /// Mengembalikan [`SAMP_OK`], [`ERR_PLUGIN_DISABLED`], atau
    /// [`ERR_INVALID_ARG`].
    pub spawn_async: Option<
        unsafe extern "C" fn(ctx: *mut c_void, cb: SampCallbackFn, user_data: *mut c_void) -> i32,
    >,

    /// Buat timer yang memanggil `cb` di main thread sesudah
    /// `interval_ms` milidetik; `repeating != 0` berarti berulang tiap
    /// interval sampai dibatalkan. Timer dibatalkan otomatis saat
    /// plugin unload. Hanya main thread.
    ///
    /// Mengembalikan id timer bukan-nol, atau 0 bila gagal (mis.
    /// capability [`CAP_TIMER`] tidak dinyatakan).
    pub set_timer: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            interval_ms: u32,
            repeating: u32,
            cb: SampTimerFn,
            user_data: *mut c_void,
        ) -> u64,
    >,

    /// Batalkan timer `timer_id` dari `set_timer`. Hanya main thread.
    /// Mengembalikan [`SAMP_OK`] atau [`ERR_NOT_FOUND`] bila id tidak
    /// dikenal/sudah dibatalkan.
    pub cancel_timer: Option<unsafe extern "C" fn(ctx: *mut c_void, timer_id: u64) -> i32>,

    /// Baca variabel config server (`server.cfg`) bernama `key` (UTF-8)
    /// sebagai string UTF-8 ke buffer `out` berkapasitas `out_cap`
    /// byte, tanpa NUL terminator.
    ///
    /// Mengembalikan panjang byte nilai yang dibutuhkan: bila nilai
    /// kembali `<= out_cap`, `out` berisi nilai utuh; bila lebih besar,
    /// buffer terlalu kecil dan tidak ada yang ditulis utuh — panggil
    /// lagi dengan buffer sebesar nilai kembali. Nilai negatif adalah
    /// kode error ([`ERR_NOT_FOUND`] bila key tidak ada,
    /// [`ERR_INVALID_ARG`] untuk argumen tidak valid).
    pub config_get: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            key: *const u8,
            key_len: u32,
            out: *mut u8,
            out_cap: u32,
        ) -> i32,
    >,

    /// Jumlah tick server sejak start (membungkus sesudah `u32::MAX`).
    /// Aman dipanggil dari thread mana pun.
    pub tick_count: Option<unsafe extern "C" fn(ctx: *mut c_void) -> u32>,

    /// Batas maksimum pemain server (slot pemain, bukan yang online).
    pub max_players: Option<unsafe extern "C" fn(ctx: *mut c_void) -> u32>,

    /// Panggil native core server bernama `name` (UTF-8) dengan
    /// argumen sesuai signature `sig` (format [`parse_signature`];
    /// minor 1, field sesudah `max_players` — plugin wajib
    /// memeriksa `struct_size` mencakup field ini sebelum membaca).
    /// `args` berisi satu [`SampArg`] per token tetap; token
    /// variadic (`v`, hanya terakhir) mengonsumsi sisa `args` yang
    /// semuanya harus [`ARG_CELL`]. Token keluar (`S`/`A`/`r`)
    /// ditolak [`ERR_BAD_SIGNATURE`]: hasil out-param native tidak
    /// diserahkan ke plugin pada minor ini (pakai `get_player_state`
    /// untuk state pemain). Native plugin (dynamic) dan native
    /// core yang belum terimplementasi (stub) tidak dipanggil:
    /// keduanya [`ERR_NOT_FOUND`], sama seperti nama tak dikenal.
    /// Bila `out_retval` tidak null, host menulis nilai balik cell
    /// native ke sana. Hanya main thread; aman dipanggil dari
    /// dalam native plugin yang sedang melayani script.
    ///
    /// Mengembalikan [`SAMP_OK`], [`ERR_NOT_FOUND`],
    /// [`ERR_BAD_SIGNATURE`], [`ERR_INVALID_ARG`], atau
    /// [`ERR_NOT_MAIN_THREAD`].
    pub call_core_native: Option<
        unsafe extern "C" fn(
            ctx: *mut c_void,
            name: *const u8,
            name_len: u32,
            sig: *const u8,
            sig_len: u32,
            args: *const SampArg,
            arg_count: u32,
            out_retval: *mut i32,
        ) -> i32,
    >,

    /// Baca snapshot state pemain `playerid` ke `out` (minor 1,
    /// field terakhir; plugin wajib memeriksa `struct_size` tabel
    /// mencakup field ini, dan mengisi `out.struct_size`).
    /// Hanya main thread. Mengembalikan [`SAMP_OK`] untuk pemain
    /// terhubung, [`ERR_NOT_FOUND`] bila slot kosong/tidak
    /// terhubung (host menulis `connected = 0` bila tercakup
    /// `out.struct_size`), [`ERR_ABI`] bila `out.struct_size`
    /// tidak mencakup `connected`, [`ERR_INVALID_ARG`] bila `out`
    /// null, atau [`ERR_NOT_MAIN_THREAD`].
    pub get_player_state: Option<
        unsafe extern "C" fn(ctx: *mut c_void, playerid: i32, out: *mut SampPlayerState) -> i32,
    >,
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Tipe entry point plugin: simbol [`SAMP_PLUGIN_INIT_SYMBOL`] pada
/// cdylib, atau fungsi yang didaftarkan langsung pada static-link.
///
/// Host memanggilnya sekali saat memuat plugin, di main thread, dengan
/// `host` terisi dan `out_info` ter-nol-kan. Plugin mengisi `out_info`
/// (termasuk `struct_size` dan versi ABI yang diminta) dan
/// mengembalikan [`SAMP_OK`]; nilai negatif membatalkan pemuatan dan
/// host tidak memanggil callback apa pun. Registrasi native dilakukan
/// di `on_load`, bukan di sini.
///
/// Implementasi wajib tidak unwind melintasi ABI.
pub type SampPluginInitFn =
    unsafe extern "C" fn(host: *const SampHostApi, out_info: *mut SampPluginInfo) -> i32;

// ---------------------------------------------------------------------------
// Test
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn konstanta_versi_dan_entry() {
        assert_eq!(SAMP_PLUGIN_ABI_MAJOR, 1);
        assert_eq!(SAMP_PLUGIN_ABI_MINOR, 1);
        assert_eq!(SAMP_PLUGIN_INIT_SYMBOL, "samp_rs_plugin_init");
    }

    #[test]
    fn konstanta_capability() {
        assert_eq!(CAP_TICK, 1 << 0);
        assert_eq!(CAP_ASYNC, 1 << 1);
        assert_eq!(CAP_TIMER, 1 << 2);
        assert_eq!(CAP_FORWARD, 1 << 3);
        assert_eq!(CAP_ENTITY_READ, 1 << 4);
        assert_eq!(CAP_RCON, 1 << 5);
        // Semua bit berbeda dan tidak tumpang tindih.
        let all = CAP_TICK | CAP_ASYNC | CAP_TIMER | CAP_FORWARD | CAP_ENTITY_READ | CAP_RCON;
        assert_eq!(all.count_ones(), 6);
    }

    #[test]
    fn konstanta_kode_error() {
        assert_eq!(SAMP_OK, 0);
        assert_eq!(ERR_ABI, -1);
        assert_eq!(ERR_DUPLICATE_NATIVE, -2);
        assert_eq!(ERR_BAD_SIGNATURE, -3);
        assert_eq!(ERR_NOT_MAIN_THREAD, -4);
        assert_eq!(ERR_PLUGIN_DISABLED, -5);
        assert_eq!(ERR_INVALID_ARG, -6);
        assert_eq!(ERR_NOT_FOUND, -7);
    }

    #[test]
    fn konstanta_kind_dan_target() {
        assert_eq!(
            (
                ARG_CELL,
                ARG_FLOAT,
                ARG_STR,
                ARG_ARRAY,
                ARG_STR_OUT,
                ARG_ARRAY_OUT,
                ARG_REF
            ),
            (0, 1, 2, 3, 4, 5, 6)
        );
        assert_eq!((LOG_INFO, LOG_WARN, LOG_ERROR, LOG_DEBUG), (0, 1, 2, 3));
        assert_eq!((SCRIPT_GAMEMODE, SCRIPT_FILTERSCRIPT), (0, 1));
        assert_eq!((FWD_GAMEMODE, FWD_FILTERSCRIPTS, FWD_ALL), (0, 1, 2));
    }

    #[test]
    fn signature_semua_token_valid() {
        let tokens = parse_signature("ifsSaArv").unwrap();
        assert_eq!(
            tokens,
            vec![
                SigToken::Cell,
                SigToken::Float,
                SigToken::StrIn,
                SigToken::StrOut,
                SigToken::ArrayIn,
                SigToken::ArrayOut,
                SigToken::Ref,
                SigToken::Variadic,
            ]
        );
    }

    #[test]
    fn signature_kosong_valid() {
        assert_eq!(parse_signature("").unwrap(), Vec::<SigToken>::new());
    }

    #[test]
    fn signature_pawn_arg_count() {
        assert_eq!(SigToken::Cell.pawn_arg_count(), 1);
        assert_eq!(SigToken::Float.pawn_arg_count(), 1);
        assert_eq!(SigToken::StrIn.pawn_arg_count(), 1);
        assert_eq!(SigToken::StrOut.pawn_arg_count(), 2);
        assert_eq!(SigToken::ArrayIn.pawn_arg_count(), 2);
        assert_eq!(SigToken::ArrayOut.pawn_arg_count(), 2);
        assert_eq!(SigToken::Ref.pawn_arg_count(), 1);
        // Variadic: nol argumen tetap, sisanya tidak tetap.
        assert_eq!(SigToken::Variadic.pawn_arg_count(), 0);

        // "isS" = cell + string masuk + string keluar(addr+size) = 4 arg Pawn.
        let total: usize = parse_signature("isS")
            .unwrap()
            .iter()
            .map(|t| t.pawn_arg_count())
            .sum();
        assert_eq!(total, 4);
    }

    #[test]
    fn signature_arg_kind() {
        assert_eq!(SigToken::Cell.arg_kind(), ARG_CELL);
        assert_eq!(SigToken::Float.arg_kind(), ARG_FLOAT);
        assert_eq!(SigToken::StrIn.arg_kind(), ARG_STR);
        assert_eq!(SigToken::StrOut.arg_kind(), ARG_STR_OUT);
        assert_eq!(SigToken::ArrayIn.arg_kind(), ARG_ARRAY);
        assert_eq!(SigToken::ArrayOut.arg_kind(), ARG_ARRAY_OUT);
        assert_eq!(SigToken::Ref.arg_kind(), ARG_REF);
        assert_eq!(SigToken::Variadic.arg_kind(), ARG_CELL);
    }

    #[test]
    fn signature_token_tidak_dikenal_error() {
        assert_eq!(
            parse_signature("ixf"),
            Err(SigError::UnknownToken {
                ch: 'x',
                position: 1
            })
        );
        // Gaya .inc dengan ukuran buffer bukan signature ABI ini.
        assert_eq!(
            parse_signature("s[128]"),
            Err(SigError::UnknownToken {
                ch: '[',
                position: 1
            })
        );
        assert_eq!(
            parse_signature("i f"),
            Err(SigError::UnknownToken {
                ch: ' ',
                position: 1
            })
        );
        assert_eq!(
            parse_signature("I"),
            Err(SigError::UnknownToken {
                ch: 'I',
                position: 0
            })
        );
    }

    #[test]
    fn signature_variadic_harus_terakhir() {
        assert_eq!(parse_signature("iv").unwrap().len(), 2);
        assert_eq!(parse_signature("v").unwrap(), vec![SigToken::Variadic]);
        assert_eq!(
            parse_signature("vi"),
            Err(SigError::VariadicNotLast { position: 0 })
        );
        assert_eq!(
            parse_signature("ivf"),
            Err(SigError::VariadicNotLast { position: 1 })
        );
        assert_eq!(
            parse_signature("vv"),
            Err(SigError::VariadicNotLast { position: 0 })
        );
    }

    #[test]
    fn helper_samp_arg() {
        let c = SampArg::cell(-42);
        assert_eq!((c.kind, c.cell, c.len), (ARG_CELL, -42, 0));
        assert!(c.ptr.is_null());

        let f = SampArg::float(1.5);
        assert_eq!(f.kind, ARG_FLOAT);
        assert_eq!(f32::from_bits(f.cell as u32), 1.5);
        assert!(f.ptr.is_null());

        let s = SampArg::str("halo");
        assert_eq!((s.kind, s.len), (ARG_STR, 4));
        // SAFETY: s meminjam literal "halo" yang hidup selama test ini.
        assert_eq!(unsafe { str_from_raw(s.ptr, s.len) }, Some("halo"));
    }

    #[test]
    fn str_from_raw_kasus_tepi() {
        // SAFETY: semua pointer di bawah menunjuk data yang hidup
        // selama panggilan, atau null dengan len 0.
        unsafe {
            assert_eq!(str_from_raw(std::ptr::null(), 0), Some(""));
            assert_eq!(str_from_raw(std::ptr::null(), 3), None);
            assert_eq!(str_from_raw("".as_ptr(), 0), Some(""));
            let invalid = [0xff_u8, 0xfe];
            assert_eq!(str_from_raw(invalid.as_ptr(), 2), None);
        }
    }

    #[test]
    fn layout_struct_size_di_offset_nol() {
        assert_eq!(offset_of!(SampNativeCall, struct_size), 0);
        assert_eq!(offset_of!(SampPluginCallbacks, struct_size), 0);
        assert_eq!(offset_of!(SampPluginInfo, struct_size), 0);
        assert_eq!(offset_of!(SampHostApi, struct_size), 0);
        assert_eq!(offset_of!(SampArg, kind), 0);
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn layout_64bit_stabil() {
        // SampArg: kind u32 @0, cell i32 @4, ptr @8, len u32 @16,
        // padding ekor sampai align 8 => 24 byte.
        assert_eq!(size_of::<SampArg>(), 24);
        assert_eq!(align_of::<SampArg>(), 8);
        assert_eq!(offset_of!(SampArg, cell), 4);
        assert_eq!(offset_of!(SampArg, ptr), 8);
        assert_eq!(offset_of!(SampArg, len), 16);

        // SampNativeCall: u32 + padding + ptr + u32 + padding + ptr + ptr.
        assert_eq!(size_of::<SampNativeCall>(), 40);
        assert_eq!(offset_of!(SampNativeCall, args), 8);
        assert_eq!(offset_of!(SampNativeCall, arg_count), 16);
        assert_eq!(offset_of!(SampNativeCall, host), 24);
        assert_eq!(offset_of!(SampNativeCall, call_ctx), 32);

        // SampPluginCallbacks: u32 + padding + 5 fn pointer.
        assert_eq!(size_of::<SampPluginCallbacks>(), 48);
        assert_eq!(offset_of!(SampPluginCallbacks, on_load), 8);
        assert_eq!(offset_of!(SampPluginCallbacks, on_unload), 16);
        assert_eq!(offset_of!(SampPluginCallbacks, on_tick), 24);
        assert_eq!(offset_of!(SampPluginCallbacks, on_script_load), 32);
        assert_eq!(offset_of!(SampPluginCallbacks, on_script_unload), 40);

        // SampPluginInfo: 3xu32 + padding, ptr+u32, ptr+u32, u64, ptr,
        // callbacks(48).
        assert_eq!(size_of::<SampPluginInfo>(), 112);
        assert_eq!(offset_of!(SampPluginInfo, abi_major), 4);
        assert_eq!(offset_of!(SampPluginInfo, abi_minor), 8);
        assert_eq!(offset_of!(SampPluginInfo, name_ptr), 16);
        assert_eq!(offset_of!(SampPluginInfo, name_len), 24);
        assert_eq!(offset_of!(SampPluginInfo, version_ptr), 32);
        assert_eq!(offset_of!(SampPluginInfo, version_len), 40);
        assert_eq!(offset_of!(SampPluginInfo, capabilities), 48);
        assert_eq!(offset_of!(SampPluginInfo, user_data), 56);
        assert_eq!(offset_of!(SampPluginInfo, callbacks), 64);

        // SampHostApi: 3xu32 + padding, ctx, lalu 15 fn pointer
        // (13 v1.0 + call_core_native/get_player_state minor 1 di akhir).
        assert_eq!(size_of::<SampHostApi>(), 144);
        assert_eq!(offset_of!(SampHostApi, abi_major), 4);
        assert_eq!(offset_of!(SampHostApi, abi_minor), 8);
        assert_eq!(offset_of!(SampHostApi, ctx), 16);
        assert_eq!(offset_of!(SampHostApi, log), 24);
        assert_eq!(offset_of!(SampHostApi, register_native), 32);
        assert_eq!(offset_of!(SampHostApi, call_forward), 40);
        assert_eq!(offset_of!(SampHostApi, write_string_out), 48);
        assert_eq!(offset_of!(SampHostApi, write_array_out), 56);
        assert_eq!(offset_of!(SampHostApi, write_ref), 64);
        assert_eq!(offset_of!(SampHostApi, post_main_thread), 72);
        assert_eq!(offset_of!(SampHostApi, spawn_async), 80);
        assert_eq!(offset_of!(SampHostApi, set_timer), 88);
        assert_eq!(offset_of!(SampHostApi, cancel_timer), 96);
        assert_eq!(offset_of!(SampHostApi, config_get), 104);
        assert_eq!(offset_of!(SampHostApi, tick_count), 112);
        assert_eq!(offset_of!(SampHostApi, max_players), 120);
        assert_eq!(offset_of!(SampHostApi, call_core_native), 128);
        assert_eq!(offset_of!(SampHostApi, get_player_state), 136);

        // SampPlayerState: struct_size+connected, xyz, vw+interior,
        // camera xyz = 40 byte tanpa padding.
        assert_eq!(size_of::<SampPlayerState>(), 40);
        assert_eq!(offset_of!(SampPlayerState, struct_size), 0);
        assert_eq!(offset_of!(SampPlayerState, connected), 4);
        assert_eq!(offset_of!(SampPlayerState, x), 8);
        assert_eq!(offset_of!(SampPlayerState, vw), 20);
        assert_eq!(offset_of!(SampPlayerState, interior), 24);
        assert_eq!(offset_of!(SampPlayerState, camera_x), 28);
        assert_eq!(offset_of!(SampPlayerState, camera_z), 36);
        assert_eq!(SampPlayerState::empty().struct_size, 40);
    }
}
