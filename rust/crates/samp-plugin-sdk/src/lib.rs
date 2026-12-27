//! SDK aman di atas ABI plugin Rust SA-MP v1 (Fase 8, batch P0).
//!
//! Penulis plugin hanya menyentuh crate ini:
//!
//! ```ignore
//! use samp_plugin_sdk::{export_plugin, Host, NativeCall, Plugin};
//!
//! #[derive(Default)]
//! struct MyPlugin;
//!
//! impl Plugin for MyPlugin {
//!     fn name(&self) -> &'static str { "my-plugin" }
//!     fn version(&self) -> &'static str { "0.1.0" }
//!     fn on_load(&mut self, host: &Host) -> Result<(), String> {
//!         host.register_native("MyNative", "i", |call: &mut NativeCall| {
//!             call.cell(0) + 1
//!         }).map_err(|e| format!("register MyNative gagal: {e}"))?;
//!         Ok(())
//!     }
//! }
//!
//! export_plugin!(MyPlugin);
//! ```
//!
//! Aturan thread (rencana §3.5 + kontrak ABI): `log`,
//! [`Host::post_main_thread`], [`Host::spawn_async`], dan
//! [`Host::tick_count`] aman dari thread mana pun; fungsi host lain
//! (termasuk [`Host::register_native`] dan [`Host::call_forward`])
//! hanya boleh dari main thread server. SDK tidak bisa membuktikan
//! thread pemanggil, jadi aturan itu adalah kontrak yang
//! didokumentasikan, bukan yang ditegakkan tipe.
//!
//! Panic di dalam native/callback plugin tidak pernah unwind melintasi
//! C ABI: semua trampolin membungkus `catch_unwind` (rencana §3.6).

use std::ffi::c_void;
use std::marker::PhantomData;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

pub use samp_plugin_abi as abi;
use samp_plugin_abi::{
    SampArg, SampHostApi, SampNativeCall, SampPlayerState, SampPluginCallbacks, SampPluginInfo,
    ARG_ARRAY, ARG_CELL, ARG_FLOAT, ARG_REF, ARG_STR, ERR_ABI, FWD_ALL, FWD_FILTERSCRIPTS,
    FWD_GAMEMODE, LOG_DEBUG, LOG_ERROR, LOG_INFO, LOG_WARN, SAMP_OK, SAMP_PLUGIN_ABI_MAJOR,
    SAMP_PLUGIN_ABI_MINOR,
};

/// Kode error SDK bila tabel host / fungsi host yang dibutuhkan tidak
/// tersedia (pointer null atau `None` di tabel). Kode error dari host
/// sendiri diteruskan apa adanya.
pub const ERR_HOST_UNAVAILABLE: i32 = -100;

// ---------------------------------------------------------------------------
// Trait Plugin
// ---------------------------------------------------------------------------

/// Satu plugin Rust. Instance dibuat lewat `Default` oleh
/// [`export_plugin!`] / [`plugin_init`]; jalur static-link integrator
/// memakai trait ini langsung.
pub trait Plugin: Send {
    fn name(&self) -> &'static str;
    fn version(&self) -> &'static str;
    /// Bitmask `CAP_*` dari crate ABI yang dipakai plugin ini.
    fn capabilities(&self) -> u64 {
        0
    }
    /// Dipanggil sekali saat plugin dimuat; daftarkan native di sini.
    /// `Err(msg)` = load gagal, pesan dicatat ke log host.
    fn on_load(&mut self, _host: &Host) -> Result<(), String> {
        Ok(())
    }
    /// Hanya saat shutdown server (tidak ada hot-reload di v1, §3.7).
    fn on_unload(&mut self) {}
    /// Tiap tick server (main thread), bila capability tick dinyatakan.
    fn on_tick(&mut self, _host: &Host, _dt_ms: u32) {}
    /// Script Pawn dimuat. `kind`: 0 = gamemode, 1 = filterscript
    /// (mengikuti `FWD_GAMEMODE`/`FWD_FILTERSCRIPTS`).
    fn on_script_load(&mut self, _host: &Host, _id: u32, _kind: u32) {}
    fn on_script_unload(&mut self, _host: &Host, _id: u32, _kind: u32) {}
}

// ---------------------------------------------------------------------------
// Value + ForwardTarget
// ---------------------------------------------------------------------------

/// Nilai yang dikirim ke forward Pawn lewat [`Host::call_forward`].
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Cell(i32),
    Float(f32),
    Str(String),
    Array(Vec<i32>),
}

impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Value::Cell(v)
    }
}
impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Cell(v as i32)
    }
}
impl From<f32> for Value {
    fn from(v: f32) -> Self {
        Value::Float(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::Str(v.to_owned())
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::Str(v)
    }
}
impl From<Vec<i32>> for Value {
    fn from(v: Vec<i32>) -> Self {
        Value::Array(v)
    }
}
impl From<&[i32]> for Value {
    fn from(v: &[i32]) -> Self {
        Value::Array(v.to_owned())
    }
}

/// Target [`Host::call_forward`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardTarget {
    Gamemode,
    Filterscripts,
    /// Filterscript dulu, lalu gamemode (urutan callback core).
    All,
}

impl ForwardTarget {
    pub fn as_abi(self) -> u32 {
        match self {
            ForwardTarget::Gamemode => FWD_GAMEMODE,
            ForwardTarget::Filterscripts => FWD_FILTERSCRIPTS,
            ForwardTarget::All => FWD_ALL,
        }
    }
}

/// Snapshot state pemain terhubung dari [`Host::player_state`]
/// (ABI minor 1). Snapshot boleh basi sampai satu tick server;
/// posisi kamera adalah aproksimasi host yang sama seperti native
/// `GetPlayerCameraPos` bila posisi kamera client persis tidak
/// diketahui.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerState {
    pub connected: bool,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub vw: i32,
    pub interior: i32,
    pub camera_x: f32,
    pub camera_y: f32,
    pub camera_z: f32,
}

/// Konversi `&[Value]` ke `Vec<SampArg>`; buffer string/array tetap
/// hidup di `values` selama panggilan host berlangsung.
fn values_to_args(values: &[Value]) -> Vec<SampArg> {
    values
        .iter()
        .map(|v| match v {
            Value::Cell(c) => SampArg::cell(*c),
            Value::Float(f) => SampArg::float(*f),
            Value::Str(s) => SampArg::str(s),
            Value::Array(a) => SampArg {
                kind: ARG_ARRAY,
                cell: 0,
                ptr: a.as_ptr() as *const u8,
                len: a.len() as u32,
            },
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Host
// ---------------------------------------------------------------------------

/// Pegangan murah (satu pointer, `Copy`) ke tabel fungsi host.
///
/// # Keamanan thread
/// `log_*`, `post_main_thread`, `spawn_async`, dan `tick_count` aman
/// dari thread mana pun; method lain (`register_native`,
/// `call_forward`, `call_core_native`, `player_state`, `set_timer`,
/// `cancel_timer`, `config_get`, `max_players`) hanya boleh dari
/// main thread server (rencana §3.5,
/// kontrak `SampHostApi`). SDK tidak bisa membuktikan thread
/// pemanggil; melanggar aturan itu adalah bug plugin dan host
/// mengembalikan `ERR_NOT_MAIN_THREAD`. Karena itu `Host` adalah
/// `Send + Sync` secara manual: closure async boleh membawanya ke
/// runtime bersama, lalu memakai `post_main_thread` untuk kembali ke
/// main thread sebelum menyentuh dunia Pawn.
#[derive(Clone, Copy)]
pub struct Host {
    api: *const SampHostApi,
}

// SAFETY: lihat dokumentasi tipe di atas — tabel host hidup selama
// plugin termuat; fungsi yang bebas thread memang thread-safe, yang
// main-thread-only adalah kontrak terdokumentasi pemanggil.
unsafe impl Send for Host {}
unsafe impl Sync for Host {}

impl Host {
    /// Bungkus pointer tabel host dari ABI.
    ///
    /// # Safety
    /// `api` harus null atau menunjuk `SampHostApi` valid yang hidup
    /// selama plugin termuat.
    pub unsafe fn from_raw(api: *const SampHostApi) -> Host {
        Host { api }
    }

    pub fn as_raw(&self) -> *const SampHostApi {
        self.api
    }

    pub fn is_available(&self) -> bool {
        !self.api.is_null()
    }

    fn api(&self) -> Option<&SampHostApi> {
        // SAFETY: kontrak from_raw / init; null dicek di sini.
        unsafe { self.api.as_ref() }
    }

    fn log(&self, level: u32, msg: &str) {
        if let Some(api) = self.api() {
            if let Some(log) = api.log {
                // SAFETY: ctx + ptr/len valid selama panggilan.
                unsafe { log(api.ctx, level, msg.as_ptr(), msg.len() as u32) }
            }
        }
    }

    pub fn log_info(&self, msg: &str) {
        self.log(LOG_INFO, msg);
    }
    pub fn log_warn(&self, msg: &str) {
        self.log(LOG_WARN, msg);
    }
    pub fn log_error(&self, msg: &str) {
        self.log(LOG_ERROR, msg);
    }
    pub fn log_debug(&self, msg: &str) {
        self.log(LOG_DEBUG, msg);
    }

    /// Daftarkan native Pawn. `sig` memakai token ABI: `i` cell,
    /// `f` float, `s` string masuk, `S` string keluar, `a` array
    /// masuk, `A` array keluar, `r` reference, `v` variadic
    /// (token terakhir; tiap argumen sisa by-reference menjadi satu
    /// indeks sesudah argumen tetap — baca dengan
    /// [`NativeCall::cell`]/[`NativeCall::string`]/
    /// [`NativeCall::array`], tulis dengan `write_ref`/
    /// `write_string`/`write_array` pada indeks yang sama).
    ///
    /// Hanya boleh dari main thread (biasanya di `on_load`). Closure
    /// disimpan host selama plugin termuat; panic di dalamnya
    /// ditangkap, dicatat ke log, dan native mengembalikan 0.
    pub fn register_native<F>(&self, name: &str, sig: &str, f: F) -> Result<(), i32>
    where
        F: Fn(&mut NativeCall) -> i32 + Send + Sync + 'static,
    {
        let api = self.api().ok_or(ERR_HOST_UNAVAILABLE)?;
        let register = api.register_native.ok_or(ERR_HOST_UNAVAILABLE)?;
        let boxed = Box::into_raw(Box::new(NativeClosure {
            host: *self,
            f: Box::new(f),
        }));
        // SAFETY: name/sig valid selama panggilan; boxed diserahkan ke
        // host sebagai user_data dan hanya dibebaskan lagi bila host
        // menolak registrasi (di bawah).
        let rc = unsafe {
            register(
                api.ctx,
                name.as_ptr(),
                name.len() as u32,
                sig.as_ptr(),
                sig.len() as u32,
                native_trampoline,
                boxed as *mut c_void,
            )
        };
        if rc == SAMP_OK {
            Ok(())
        } else {
            // SAFETY: host menolak, jadi tidak menyimpan user_data.
            drop(unsafe { Box::from_raw(boxed) });
            Err(rc)
        }
    }

    /// Panggil forward/callback Pawn. Hanya boleh dari main thread;
    /// dari thread lain bungkus dengan [`Host::post_main_thread`].
    /// `Ok(retval)` = nilai balik cell dari script.
    pub fn call_forward(
        &self,
        target: ForwardTarget,
        name: &str,
        sig: &str,
        args: &[Value],
    ) -> Result<i32, i32> {
        let api = self.api().ok_or(ERR_HOST_UNAVAILABLE)?;
        let call = api.call_forward.ok_or(ERR_HOST_UNAVAILABLE)?;
        let abi_args = values_to_args(args);
        let mut retval: i32 = 0;
        // SAFETY: semua ptr/len valid selama panggilan; buffer di
        // `args`/`abi_args` hidup sampai panggilan selesai.
        let rc = unsafe {
            call(
                api.ctx,
                target.as_abi(),
                name.as_ptr(),
                name.len() as u32,
                sig.as_ptr(),
                sig.len() as u32,
                abi_args.as_ptr(),
                abi_args.len() as u32,
                &mut retval,
            )
        };
        if rc == SAMP_OK {
            Ok(retval)
        } else {
            Err(rc)
        }
    }

    /// Panggil native core server (mis. `CreateObject`,
    /// `SetPlayerPos`) dengan argumen sesuai signature `sig`
    /// (token ABI yang sama seperti [`Host::register_native`]).
    /// Hanya boleh dari main thread; aman dari dalam native plugin
    /// yang sedang melayani script. `Some(retval)` = nilai balik
    /// cell native; `None` = host minor lama (field belum ada),
    /// native tidak dikenal / native plugin / stub belum
    /// terimplementasi, signature tidak cocok, atau bukan main
    /// thread.
    ///
    /// Batas minor 1: token keluar (`S`/`A`/`r`) ditolak host —
    /// hasil out-param tidak diserahkan; untuk state pemain pakai
    /// [`Host::player_state`]. Token variadic (`v`, terakhir)
    /// mengonsumsi sisa `args` yang harus semuanya
    /// [`Value::Cell`].
    pub fn call_core_native(&self, name: &str, sig: &str, args: &[Value]) -> Option<i32> {
        let api = self.api()?;
        // Guard struct_size: host minor 0 tidak punya field ini;
        // membacanya di luar struct_size adalah UB.
        let field_end =
            std::mem::offset_of!(SampHostApi, call_core_native) + std::mem::size_of::<usize>();
        if (api.struct_size as usize) < field_end {
            return None;
        }
        let call = api.call_core_native?;
        let abi_args = values_to_args(args);
        let mut retval: i32 = 0;
        // SAFETY: semua ptr/len valid selama panggilan; buffer di
        // `args`/`abi_args` hidup sampai panggilan selesai.
        let rc = unsafe {
            call(
                api.ctx,
                name.as_ptr(),
                name.len() as u32,
                sig.as_ptr(),
                sig.len() as u32,
                abi_args.as_ptr(),
                abi_args.len() as u32,
                &mut retval,
            )
        };
        if rc == SAMP_OK {
            Some(retval)
        } else {
            None
        }
    }

    /// Snapshot state pemain `id` (posisi, virtual world,
    /// interior, kamera). Hanya boleh dari main thread.
    /// `None` = host minor lama, slot kosong/tidak terhubung,
    /// atau bukan main thread.
    pub fn player_state(&self, id: i32) -> Option<PlayerState> {
        let api = self.api()?;
        let field_end =
            std::mem::offset_of!(SampHostApi, get_player_state) + std::mem::size_of::<usize>();
        if (api.struct_size as usize) < field_end {
            return None;
        }
        let get = api.get_player_state?;
        let mut out = SampPlayerState::empty();
        // SAFETY: ctx valid selama plugin termuat; out buffer lokal
        // dengan struct_size terisi.
        let rc = unsafe { get(api.ctx, id, &mut out) };
        if rc != SAMP_OK {
            return None;
        }
        Some(PlayerState {
            connected: out.connected != 0,
            x: out.x,
            y: out.y,
            z: out.z,
            vw: out.vw,
            interior: out.interior,
            camera_x: out.camera_x,
            camera_y: out.camera_y,
            camera_z: out.camera_z,
        })
    }

    /// Antrekan closure ke main thread server (dijalankan di tick).
    /// Bila host tidak tersedia closure dibuang tanpa dijalankan.
    pub fn post_main_thread<F>(&self, f: F)
    where
        F: FnOnce() + Send + 'static,
    {
        self.enqueue(true, f);
    }

    /// Jalankan closure di runtime async bersama milik host (§3.5).
    /// Plugin tidak membuat runtime sendiri. Bila host tidak tersedia
    /// closure dibuang tanpa dijalankan.
    pub fn spawn_async<F>(&self, f: F)
    where
        F: FnOnce() + Send + 'static,
    {
        self.enqueue(false, f);
    }

    fn enqueue<F>(&self, main_thread: bool, f: F)
    where
        F: FnOnce() + Send + 'static,
    {
        let boxed = Box::into_raw(Box::new(OnceClosure {
            f: Some(Box::new(f)),
        }));
        let rc = match self.api() {
            Some(api) => {
                let func = if main_thread {
                    api.post_main_thread
                } else {
                    api.spawn_async
                };
                match func {
                    // SAFETY: boxed diserahkan ke host; trampolin
                    // mengambil dan membebaskannya tepat sekali.
                    Some(func) => unsafe { func(api.ctx, once_trampoline, boxed as *mut c_void) },
                    None => ERR_HOST_UNAVAILABLE,
                }
            }
            None => ERR_HOST_UNAVAILABLE,
        };
        if rc != SAMP_OK {
            // SAFETY: host menolak/tidak ada, closure tidak akan jalan.
            drop(unsafe { Box::from_raw(boxed) });
        }
    }

    /// Pasang timer; callback jalan di main thread. Mengembalikan id
    /// timer, atau 0 bila host menolak/tidak tersedia. Timer dibatalkan
    /// otomatis saat plugin unload oleh host.
    pub fn set_timer<F>(&self, interval_ms: u32, repeating: bool, f: F) -> u64
    where
        F: Fn() + Send + Sync + 'static,
    {
        let boxed = Box::into_raw(Box::new(TimerClosure {
            host: *self,
            f: Box::new(f),
        }));
        let id = match self.api() {
            Some(api) => match api.set_timer {
                // SAFETY: boxed diserahkan ke host sebagai user_data.
                Some(set) => unsafe {
                    set(
                        api.ctx,
                        interval_ms,
                        repeating as u32,
                        timer_trampoline,
                        boxed as *mut c_void,
                    )
                },
                None => 0,
            },
            None => 0,
        };
        if id == 0 {
            // SAFETY: host menolak, callback tidak akan pernah jalan.
            drop(unsafe { Box::from_raw(boxed) });
        }
        // Timer yang diterima: closure sengaja tidak dibebaskan SDK
        // (host bisa memanggilnya sampai unload; tidak ada callback
        // "timer selesai" di ABI v1 untuk membebaskannya dengan aman).
        id
    }

    pub fn cancel_timer(&self, id: u64) -> bool {
        match self.api() {
            Some(api) => match api.cancel_timer {
                // SAFETY: ctx valid selama plugin termuat.
                Some(cancel) => unsafe { cancel(api.ctx, id) == SAMP_OK },
                None => false,
            },
            None => false,
        }
    }

    /// Baca var konfigurasi server (`server.cfg`). `None` bila key
    /// tidak ada / host tidak tersedia.
    pub fn config_get(&self, key: &str) -> Option<String> {
        let api = self.api()?;
        let get = api.config_get?;
        let mut cap = 256usize;
        loop {
            let mut buf = vec![0u8; cap];
            // SAFETY: buf valid sebesar cap selama panggilan.
            let rc = unsafe {
                get(
                    api.ctx,
                    key.as_ptr(),
                    key.len() as u32,
                    buf.as_mut_ptr(),
                    cap as u32,
                )
            };
            if rc < 0 {
                return None;
            }
            let needed = rc as usize;
            if needed > cap {
                // Host melaporkan panjang yang dibutuhkan; coba lagi.
                cap = needed;
                continue;
            }
            buf.truncate(needed);
            return Some(String::from_utf8_lossy(&buf).into_owned());
        }
    }

    /// Tick count server (ms, wrap u32), 0 bila tidak tersedia.
    pub fn tick_count(&self) -> u32 {
        match self.api() {
            Some(api) => match api.tick_count {
                // SAFETY: ctx valid selama plugin termuat.
                Some(f) => unsafe { f(api.ctx) },
                None => 0,
            },
            None => 0,
        }
    }

    pub fn max_players(&self) -> u32 {
        match self.api() {
            Some(api) => match api.max_players {
                // SAFETY: ctx valid selama plugin termuat.
                Some(f) => unsafe { f(api.ctx) },
                None => 0,
            },
            None => 0,
        }
    }
}

/// Argumen variadic hasil expand host: kind `ARG_CELL` (token `v`),
/// `cell` = nilai ter-dereference di alamat Pawn argumen itu, dan
/// `ptr`/`len` = snapshot cell dari alamat tersebut untuk baca
/// string/array. Argumen cell biasa (`i`) ptr-nya null, jadi
/// snapshot inilah penanda variadic yang bisa dibaca/ditulis
/// by-reference (write_* pada indeks itu menulis ke alamat asalnya).
fn is_variadic_snapshot(a: &SampArg) -> bool {
    a.kind == ARG_CELL && !a.ptr.is_null() && a.len > 0
}

/// Decode string Pawn dari snapshot cell: packed terdeteksi dari
/// cell pertama (`> 0x00FF_FFFF`, sama seperti `amx_GetString`),
/// selain itu unpacked satu char (byte rendah) per cell; berhenti
/// di NUL pertama atau akhir snapshot.
fn decode_pawn_string(cells: &[i32]) -> String {
    let mut bytes = Vec::new();
    if cells.first().is_some_and(|c| (*c as u32) > 0x00FF_FFFF) {
        'packed: for c in cells {
            for shift in [24u32, 16, 8, 0] {
                let b = ((c >> shift) & 0xFF) as u8;
                if b == 0 {
                    break 'packed;
                }
                bytes.push(b);
            }
        }
    } else {
        for c in cells {
            if *c == 0 {
                break;
            }
            bytes.push((c & 0xFF) as u8);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

// ---------------------------------------------------------------------------
// NativeCall
// ---------------------------------------------------------------------------

/// Satu panggilan native Pawn yang sedang dilayani closure plugin.
/// Indeks argumen 0-based mengikuti urutan signature. Getter dengan
/// indeks/kind yang salah mengembalikan nilai default (0 / kosong),
/// tidak panic — script Pawn bisa saja memanggil dengan argumen aneh.
pub struct NativeCall<'a> {
    call: *const SampNativeCall,
    host: Host,
    _marker: PhantomData<&'a ()>,
}

impl<'a> NativeCall<'a> {
    /// # Safety
    /// `call` harus menunjuk `SampNativeCall` valid selama `'a`.
    pub unsafe fn from_raw(call: *const SampNativeCall) -> NativeCall<'a> {
        let host = if call.is_null() {
            Host { api: ptr::null() }
        } else {
            // SAFETY: kontrak pemanggil.
            Host {
                api: unsafe { (*call).host },
            }
        };
        NativeCall {
            call,
            host,
            _marker: PhantomData,
        }
    }

    pub fn host(&self) -> Host {
        self.host
    }

    fn raw(&self) -> Option<&SampNativeCall> {
        // SAFETY: kontrak from_raw; null dicek di sini.
        unsafe { self.call.as_ref() }
    }

    pub fn arg_count(&self) -> usize {
        self.raw().map_or(0, |c| c.arg_count as usize)
    }

    fn arg(&self, i: usize) -> Option<&SampArg> {
        let call = self.raw()?;
        if i >= call.arg_count as usize || call.args.is_null() {
            return None;
        }
        // SAFETY: host menjamin args[0..arg_count] valid selama call.
        Some(unsafe { &*call.args.add(i) })
    }

    /// Nilai cell argumen `i` (0 bila tidak ada / bukan cell).
    pub fn cell(&self, i: usize) -> i32 {
        match self.arg(i) {
            Some(a) if a.kind == ARG_CELL || a.kind == ARG_REF => a.cell,
            _ => 0,
        }
    }

    /// Nilai float argumen `i` (bit cell ditafsirkan f32).
    pub fn float(&self, i: usize) -> f32 {
        match self.arg(i) {
            Some(a) if a.kind == ARG_FLOAT || a.kind == ARG_CELL => f32::from_bits(a.cell as u32),
            _ => 0.0,
        }
    }

    /// String masuk argumen `i` (UTF-8; byte tak valid diganti).
    ///
    /// Pada indeks variadic (`v`) ini membaca string Pawn di alamat
    /// argumen itu (format `s`): host menyerahkan snapshot cell dari
    /// alamat tersebut dan string di-decode dari snapshot itu
    /// (packed maupun unpacked, berhenti di NUL pertama).
    pub fn string(&self, i: usize) -> String {
        match self.arg(i) {
            Some(a) if a.kind == ARG_STR && !a.ptr.is_null() => {
                // SAFETY: host menjamin ptr[0..len] valid selama call.
                let bytes = unsafe { std::slice::from_raw_parts(a.ptr, a.len as usize) };
                String::from_utf8_lossy(bytes).into_owned()
            }
            Some(a) if is_variadic_snapshot(a) => {
                // SAFETY: host menjamin ptr menunjuk len cell valid.
                let cells =
                    unsafe { std::slice::from_raw_parts(a.ptr as *const i32, a.len as usize) };
                decode_pawn_string(cells)
            }
            _ => String::new(),
        }
    }

    /// Array cell masuk argumen `i`.
    ///
    /// Pada indeks variadic (`v`) ini membaca cell Pawn mulai alamat
    /// argumen itu (format `a`): yang dikembalikan snapshot host
    /// dari alamat tersebut sampai batas amannya, BUKAN persis
    /// ukuran array script (host tidak tahu ukuran itu) — potong
    /// sendiri ke ukuran yang diketahui format, mis. argumen ukuran
    /// sesudah `a`.
    pub fn array(&self, i: usize) -> Vec<i32> {
        match self.arg(i) {
            Some(a) if (a.kind == ARG_ARRAY || is_variadic_snapshot(a)) && !a.ptr.is_null() => {
                // SAFETY: host menjamin ptr menunjuk len cell valid.
                let cells =
                    unsafe { std::slice::from_raw_parts(a.ptr as *const i32, a.len as usize) };
                cells.to_vec()
            }
            _ => Vec::new(),
        }
    }

    /// Nilai awal argumen reference `i` (termasuk argumen variadic,
    /// yang by-reference: nilai ter-dereference di alamatnya).
    pub fn ref_value(&self, i: usize) -> i32 {
        match self.arg(i) {
            Some(a) if a.kind == ARG_REF || is_variadic_snapshot(a) => a.cell,
            _ => 0,
        }
    }

    /// Tulis string ke argumen keluar `S` indeks `i`, atau ke
    /// buffer string argumen variadic indeks `i` (kapasitas asli
    /// buffer tidak diketahui host; tulis dibatasi akhir data
    /// segment script, batas format plugin sendiri yang berlaku).
    pub fn write_string(&mut self, i: usize, s: &str) -> bool {
        let (Some(call), Some(api)) = (self.raw(), self.host.api()) else {
            return false;
        };
        match api.write_string_out {
            // SAFETY: call_ctx dari host; s valid selama panggilan.
            Some(f) => unsafe { f(call.call_ctx, i as u32, s.as_ptr(), s.len() as u32) == SAMP_OK },
            None => false,
        }
    }

    /// Tulis array cell ke argumen keluar `A` indeks `i`, atau ke
    /// array argumen variadic indeks `i` (batas sama seperti
    /// [`NativeCall::write_string`]).
    pub fn write_array(&mut self, i: usize, cells: &[i32]) -> bool {
        let (Some(call), Some(api)) = (self.raw(), self.host.api()) else {
            return false;
        };
        match api.write_array_out {
            // SAFETY: call_ctx dari host; cells valid selama panggilan.
            Some(f) => unsafe {
                f(call.call_ctx, i as u32, cells.as_ptr(), cells.len() as u32) == SAMP_OK
            },
            None => false,
        }
    }

    /// Tulis nilai ke argumen reference `r` indeks `i`, atau ke
    /// variabel argumen variadic indeks `i`.
    pub fn write_ref(&mut self, i: usize, value: i32) -> bool {
        let (Some(call), Some(api)) = (self.raw(), self.host.api()) else {
            return false;
        };
        match api.write_ref {
            // SAFETY: call_ctx dari host.
            Some(f) => unsafe { f(call.call_ctx, i as u32, value) == SAMP_OK },
            None => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Trampolin closure (native / once / timer)
// ---------------------------------------------------------------------------

struct NativeClosure {
    host: Host,
    f: Box<dyn Fn(&mut NativeCall) -> i32 + Send + Sync>,
}

unsafe extern "C" fn native_trampoline(user_data: *mut c_void, call: *const SampNativeCall) -> i32 {
    if user_data.is_null() {
        return 0;
    }
    // SAFETY: user_data adalah Box<NativeClosure> dari register_native,
    // hidup selama plugin termuat.
    let closure = unsafe { &*(user_data as *const NativeClosure) };
    // SAFETY: call valid selama panggilan host ini.
    let mut native_call = unsafe { NativeCall::from_raw(call) };
    if !native_call.host.is_available() {
        native_call.host = closure.host;
    }
    match catch_unwind(AssertUnwindSafe(|| (closure.f)(&mut native_call))) {
        Ok(retval) => retval,
        Err(_) => {
            closure
                .host
                .log_error("samp-plugin-sdk: panic di native plugin, mengembalikan 0");
            0
        }
    }
}

struct OnceClosure {
    f: Option<Box<dyn FnOnce() + Send>>,
}

unsafe extern "C" fn once_trampoline(user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    // SAFETY: user_data adalah Box<OnceClosure> dari enqueue; host
    // memanggil trampolin ini tepat sekali, jadi box diambil alih.
    let mut boxed = unsafe { Box::from_raw(user_data as *mut OnceClosure) };
    if let Some(f) = boxed.f.take() {
        // Panic tidak boleh unwind ke host; tidak ada Host di sini
        // untuk mencatatnya, jadi ditelan setelah catch_unwind.
        let _ = catch_unwind(AssertUnwindSafe(f));
    }
}

struct TimerClosure {
    host: Host,
    f: Box<dyn Fn() + Send + Sync>,
}

unsafe extern "C" fn timer_trampoline(user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    // SAFETY: user_data adalah Box<TimerClosure> dari set_timer.
    let closure = unsafe { &*(user_data as *const TimerClosure) };
    if catch_unwind(AssertUnwindSafe(|| (closure.f)())).is_err() {
        closure
            .host
            .log_error("samp-plugin-sdk: panic di callback timer plugin");
    }
}

// ---------------------------------------------------------------------------
// PluginState + trampolin trait + init (dipakai makro export_plugin!)
// ---------------------------------------------------------------------------

/// State plugin yang diserahkan ke host sebagai `user_data`.
/// Dibuat [`plugin_init`]; sengaja tidak dibebaskan saat `on_unload`
/// (unload hanya saat shutdown, §3.7, dan host tidak boleh memanggil
/// callback apa pun sesudahnya).
pub struct PluginState<P: Plugin> {
    pub plugin: P,
    pub host: Host,
}

/// Implementasi generik `samp_rs_plugin_init` untuk plugin `P`.
/// Makro [`export_plugin!`] membungkus ini jadi simbol cdylib;
/// test bisa memanggilnya langsung tanpa cdylib.
///
/// # Safety
/// `host`/`out_info` harus null atau pointer valid dari host.
pub unsafe fn plugin_init<P: Plugin + Default>(
    host: *const SampHostApi,
    out_info: *mut SampPluginInfo,
) -> i32 {
    if host.is_null() || out_info.is_null() {
        return ERR_ABI;
    }
    // SAFETY: kontrak pemanggil.
    let host_api = unsafe { &*host };
    if host_api.abi_major != SAMP_PLUGIN_ABI_MAJOR {
        return ERR_ABI;
    }
    let plugin = P::default();
    let name = plugin.name();
    let version = plugin.version();
    let capabilities = plugin.capabilities();
    let state = Box::into_raw(Box::new(PluginState {
        plugin,
        // SAFETY: host valid menurut kontrak pemanggil.
        host: unsafe { Host::from_raw(host) },
    }));
    // SAFETY: out_info valid menurut kontrak pemanggil.
    unsafe {
        *out_info = SampPluginInfo {
            struct_size: std::mem::size_of::<SampPluginInfo>() as u32,
            abi_major: SAMP_PLUGIN_ABI_MAJOR,
            abi_minor: SAMP_PLUGIN_ABI_MINOR,
            name_ptr: name.as_ptr(),
            name_len: name.len() as u32,
            version_ptr: version.as_ptr(),
            version_len: version.len() as u32,
            capabilities,
            user_data: state as *mut c_void,
            callbacks: SampPluginCallbacks {
                struct_size: std::mem::size_of::<SampPluginCallbacks>() as u32,
                on_load: Some(plugin_on_load::<P>),
                on_unload: Some(plugin_on_unload::<P>),
                on_tick: Some(plugin_on_tick::<P>),
                on_script_load: Some(plugin_on_script_load::<P>),
                on_script_unload: Some(plugin_on_script_unload::<P>),
            },
        };
    }
    SAMP_OK
}

fn state_mut<'a, P: Plugin>(user_data: *mut c_void) -> Option<&'a mut PluginState<P>> {
    if user_data.is_null() {
        return None;
    }
    // SAFETY: user_data adalah Box<PluginState<P>> dari plugin_init;
    // callback plugin berjalan serial di main thread.
    Some(unsafe { &mut *(user_data as *mut PluginState<P>) })
}

/// Trampolin `on_load`: `SAMP_OK` bila trait mengembalikan `Ok`,
/// negatif bila `Err`/panic (pesan dicatat ke log host).
///
/// # Safety
/// `user_data` harus berasal dari [`plugin_init`] untuk `P` yang sama.
pub unsafe extern "C" fn plugin_on_load<P: Plugin>(
    user_data: *mut c_void,
    host: *const SampHostApi,
) -> i32 {
    let Some(state) = state_mut::<P>(user_data) else {
        return ERR_ABI;
    };
    if !host.is_null() {
        // SAFETY: host valid menurut kontrak host.
        state.host = unsafe { Host::from_raw(host) };
    }
    let host = state.host;
    match catch_unwind(AssertUnwindSafe(|| state.plugin.on_load(&host))) {
        Ok(Ok(())) => SAMP_OK,
        Ok(Err(msg)) => {
            host.log_error(&format!("plugin on_load gagal: {msg}"));
            -1
        }
        Err(_) => {
            host.log_error("samp-plugin-sdk: panic di on_load plugin");
            -1
        }
    }
}

/// # Safety
/// `user_data` harus berasal dari [`plugin_init`] untuk `P` yang sama.
pub unsafe extern "C" fn plugin_on_unload<P: Plugin>(user_data: *mut c_void) {
    if let Some(state) = state_mut::<P>(user_data) {
        let _ = catch_unwind(AssertUnwindSafe(|| state.plugin.on_unload()));
    }
}

/// # Safety
/// `user_data` harus berasal dari [`plugin_init`] untuk `P` yang sama.
pub unsafe extern "C" fn plugin_on_tick<P: Plugin>(user_data: *mut c_void, dt_ms: u32) {
    if let Some(state) = state_mut::<P>(user_data) {
        let host = state.host;
        if catch_unwind(AssertUnwindSafe(|| state.plugin.on_tick(&host, dt_ms))).is_err() {
            host.log_error("samp-plugin-sdk: panic di on_tick plugin");
        }
    }
}

/// # Safety
/// `user_data` harus berasal dari [`plugin_init`] untuk `P` yang sama.
pub unsafe extern "C" fn plugin_on_script_load<P: Plugin>(
    user_data: *mut c_void,
    script_id: u32,
    kind: u32,
) {
    if let Some(state) = state_mut::<P>(user_data) {
        let host = state.host;
        let r = catch_unwind(AssertUnwindSafe(|| {
            state.plugin.on_script_load(&host, script_id, kind)
        }));
        if r.is_err() {
            host.log_error("samp-plugin-sdk: panic di on_script_load plugin");
        }
    }
}

/// # Safety
/// `user_data` harus berasal dari [`plugin_init`] untuk `P` yang sama.
pub unsafe extern "C" fn plugin_on_script_unload<P: Plugin>(
    user_data: *mut c_void,
    script_id: u32,
    kind: u32,
) {
    if let Some(state) = state_mut::<P>(user_data) {
        let host = state.host;
        let r = catch_unwind(AssertUnwindSafe(|| {
            state.plugin.on_script_unload(&host, script_id, kind)
        }));
        if r.is_err() {
            host.log_error("samp-plugin-sdk: panic di on_script_unload plugin");
        }
    }
}

/// Ekspor plugin sebagai cdylib: menghasilkan simbol wajib
/// `samp_rs_plugin_init`. Tipe plugin harus `Plugin + Default`.
#[macro_export]
macro_rules! export_plugin {
    ($ty:ty) => {
        #[no_mangle]
        pub unsafe extern "C" fn samp_rs_plugin_init(
            host: *const $crate::abi::SampHostApi,
            out_info: *mut $crate::abi::SampPluginInfo,
        ) -> i32 {
            // SAFETY: pointer diteruskan apa adanya dari host.
            unsafe { $crate::plugin_init::<$ty>(host, out_info) }
        }
    };
}
