//! Test SDK melawan mock SampHostApi buatan sendiri: plugin contoh
//! memakai export_plugin!, init dipanggil langsung (tanpa cdylib),
//! native trampolin dipanggil dengan SampNativeCall buatan.

use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use samp_plugin_sdk::abi::{
    SampArg, SampHostApi, SampNativeCall, SampNativeFn, SampPluginInfo, SampTimerFn, ARG_ARRAY,
    ARG_ARRAY_OUT, ARG_CELL, ARG_FLOAT, ARG_REF, ARG_STR, ARG_STR_OUT, CAP_TICK, CAP_TIMER,
    ERR_ABI, FWD_ALL, LOG_WARN, SAMP_OK,
};
use samp_plugin_sdk::{export_plugin, ForwardTarget, Host, NativeCall, Plugin, Value};

// ---------------------------------------------------------------------------
// Mock host
// ---------------------------------------------------------------------------

struct ForwardRecord {
    target: u32,
    name: String,
    sig: String,
    args: Vec<(u32, i32, String)>,
}

struct Mock {
    logs: Vec<(u32, String)>,
    natives: Vec<(String, String, SampNativeFn, usize)>,
    forwards: Vec<ForwardRecord>,
    writes_str: Vec<(u32, String)>,
    writes_arr: Vec<(u32, Vec<i32>)>,
    writes_ref: Vec<(u32, i32)>,
    posted: usize,
    spawned: usize,
    timers: Vec<(u64, u32, u32, SampTimerFn, usize)>,
    cancelled: Vec<u64>,
    config: Vec<(String, String)>,
}

static MOCK: Mutex<Mock> = Mutex::new(Mock {
    logs: Vec::new(),
    natives: Vec::new(),
    forwards: Vec::new(),
    writes_str: Vec::new(),
    writes_arr: Vec::new(),
    writes_ref: Vec::new(),
    posted: 0,
    spawned: 0,
    timers: Vec::new(),
    cancelled: Vec::new(),
    config: Vec::new(),
});

unsafe fn read_str(p: *const u8, len: u32) -> String {
    if p.is_null() {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(p, len as usize) };
    String::from_utf8_lossy(bytes).into_owned()
}

unsafe extern "C" fn mock_log(_ctx: *mut c_void, level: u32, msg: *const u8, len: u32) {
    let msg = unsafe { read_str(msg, len) };
    MOCK.lock().unwrap().logs.push((level, msg));
}

unsafe extern "C" fn mock_register_native(
    _ctx: *mut c_void,
    name: *const u8,
    name_len: u32,
    sig: *const u8,
    sig_len: u32,
    func: SampNativeFn,
    user_data: *mut c_void,
) -> i32 {
    let name = unsafe { read_str(name, name_len) };
    let sig = unsafe { read_str(sig, sig_len) };
    MOCK.lock()
        .unwrap()
        .natives
        .push((name, sig, func, user_data as usize));
    SAMP_OK
}

unsafe extern "C" fn mock_call_forward(
    _ctx: *mut c_void,
    target: u32,
    name: *const u8,
    name_len: u32,
    sig: *const u8,
    sig_len: u32,
    args: *const SampArg,
    arg_count: u32,
    out_retval: *mut i32,
) -> i32 {
    let mut decoded = Vec::new();
    for i in 0..arg_count as usize {
        // SAFETY: args valid dari SDK selama panggilan.
        let a = unsafe { &*args.add(i) };
        let s = if a.kind == ARG_STR {
            unsafe { read_str(a.ptr, a.len) }
        } else {
            String::new()
        };
        decoded.push((a.kind, a.cell, s));
    }
    MOCK.lock().unwrap().forwards.push(ForwardRecord {
        target,
        name: unsafe { read_str(name, name_len) },
        sig: unsafe { read_str(sig, sig_len) },
        args: decoded,
    });
    if !out_retval.is_null() {
        // SAFETY: out_retval valid dari SDK.
        unsafe { *out_retval = 99 };
    }
    SAMP_OK
}

unsafe extern "C" fn mock_write_string_out(
    _call_ctx: *mut c_void,
    arg_index: u32,
    p: *const u8,
    len: u32,
) -> i32 {
    let s = unsafe { read_str(p, len) };
    MOCK.lock().unwrap().writes_str.push((arg_index, s));
    SAMP_OK
}

unsafe extern "C" fn mock_write_array_out(
    _call_ctx: *mut c_void,
    arg_index: u32,
    p: *const i32,
    count: u32,
) -> i32 {
    // SAFETY: p valid dari SDK selama panggilan.
    let cells = unsafe { std::slice::from_raw_parts(p, count as usize) }.to_vec();
    MOCK.lock().unwrap().writes_arr.push((arg_index, cells));
    SAMP_OK
}

unsafe extern "C" fn mock_write_ref(_call_ctx: *mut c_void, arg_index: u32, value: i32) -> i32 {
    MOCK.lock().unwrap().writes_ref.push((arg_index, value));
    SAMP_OK
}

unsafe extern "C" fn mock_post_main_thread(
    _ctx: *mut c_void,
    cb: samp_plugin_sdk::abi::SampCallbackFn,
    user_data: *mut c_void,
) -> i32 {
    MOCK.lock().unwrap().posted += 1;
    // Mock menjalankan closure langsung (di luar lock).
    // SAFETY: cb/user_data dari SDK.
    unsafe { cb(user_data) };
    SAMP_OK
}

unsafe extern "C" fn mock_spawn_async(
    _ctx: *mut c_void,
    cb: samp_plugin_sdk::abi::SampCallbackFn,
    user_data: *mut c_void,
) -> i32 {
    MOCK.lock().unwrap().spawned += 1;
    // SAFETY: cb/user_data dari SDK.
    unsafe { cb(user_data) };
    SAMP_OK
}

unsafe extern "C" fn mock_set_timer(
    _ctx: *mut c_void,
    interval_ms: u32,
    repeating: u32,
    cb: SampTimerFn,
    user_data: *mut c_void,
) -> u64 {
    MOCK.lock()
        .unwrap()
        .timers
        .push((42, interval_ms, repeating, cb, user_data as usize));
    42
}

unsafe extern "C" fn mock_cancel_timer(_ctx: *mut c_void, id: u64) -> i32 {
    MOCK.lock().unwrap().cancelled.push(id);
    SAMP_OK
}

unsafe extern "C" fn mock_config_get(
    _ctx: *mut c_void,
    key: *const u8,
    key_len: u32,
    out: *mut u8,
    cap: u32,
) -> i32 {
    let key = unsafe { read_str(key, key_len) };
    let mock = MOCK.lock().unwrap();
    match mock.config.iter().find(|(k, _)| *k == key) {
        Some((_, value)) => {
            let n = value.len().min(cap as usize);
            // SAFETY: out valid sebesar cap dari SDK.
            unsafe { ptr::copy_nonoverlapping(value.as_ptr(), out, n) };
            value.len() as i32
        }
        None => -1,
    }
}

unsafe extern "C" fn mock_tick_count(_ctx: *mut c_void) -> u32 {
    12345
}

unsafe extern "C" fn mock_max_players(_ctx: *mut c_void) -> u32 {
    1000
}

fn mock_host() -> SampHostApi {
    SampHostApi {
        struct_size: std::mem::size_of::<SampHostApi>() as u32,
        abi_major: 1,
        abi_minor: 0,
        ctx: ptr::null_mut(),
        log: Some(mock_log),
        register_native: Some(mock_register_native),
        call_forward: Some(mock_call_forward),
        write_string_out: Some(mock_write_string_out),
        write_array_out: Some(mock_write_array_out),
        write_ref: Some(mock_write_ref),
        post_main_thread: Some(mock_post_main_thread),
        spawn_async: Some(mock_spawn_async),
        set_timer: Some(mock_set_timer),
        cancel_timer: Some(mock_cancel_timer),
        config_get: Some(mock_config_get),
        tick_count: Some(mock_tick_count),
        max_players: Some(mock_max_players),
        call_core_native: None,
        get_player_state: None,
    }
}

// ---------------------------------------------------------------------------
// Plugin contoh
// ---------------------------------------------------------------------------

static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[derive(Default)]
struct TestPlugin;

impl Plugin for TestPlugin {
    fn name(&self) -> &'static str {
        "test-plugin"
    }
    fn version(&self) -> &'static str {
        "1.2.3"
    }
    fn capabilities(&self) -> u64 {
        CAP_TICK | CAP_TIMER
    }
    fn on_load(&mut self, host: &Host) -> Result<(), String> {
        host.log_info("test plugin load");
        host.register_native("TestNative", "isSr", |call: &mut NativeCall| {
            let cell = call.cell(0);
            let text = call.string(1);
            assert!(call.write_string(2, &format!("jawab:{text}")));
            assert!(call.write_ref(3, call.ref_value(3) + cell));
            cell + 1
        })
        .map_err(|e| format!("TestNative: {e}"))?;
        host.register_native("ArrNative", "afA", |call: &mut NativeCall| {
            let arr = call.array(0);
            let doubled: Vec<i32> = arr.iter().map(|v| v * 2).collect();
            assert!(call.write_array(2, &doubled));
            arr.iter().sum::<i32>() + call.float(1) as i32
        })
        .map_err(|e| format!("ArrNative: {e}"))?;
        host.register_native("PanicNative", "v", |_call: &mut NativeCall| {
            panic!("ledakan disengaja untuk test");
        })
        .map_err(|e| format!("PanicNative: {e}"))?;
        EVENTS.lock().unwrap().push("on_load".to_string());
        Ok(())
    }
    fn on_unload(&mut self) {
        EVENTS.lock().unwrap().push("on_unload".to_string());
    }
    fn on_tick(&mut self, _host: &Host, dt_ms: u32) {
        EVENTS.lock().unwrap().push(format!("on_tick:{dt_ms}"));
    }
    fn on_script_load(&mut self, _host: &Host, id: u32, kind: u32) {
        EVENTS
            .lock()
            .unwrap()
            .push(format!("on_script_load:{id}:{kind}"));
    }
    fn on_script_unload(&mut self, _host: &Host, id: u32, kind: u32) {
        EVENTS
            .lock()
            .unwrap()
            .push(format!("on_script_unload:{id}:{kind}"));
    }
}

export_plugin!(TestPlugin);

// ---------------------------------------------------------------------------
// Test
// ---------------------------------------------------------------------------

#[test]
fn value_and_target_conversions() {
    assert_eq!(Value::from(7), Value::Cell(7));
    assert_eq!(Value::from(true), Value::Cell(1));
    assert_eq!(Value::from(1.5f32), Value::Float(1.5));
    assert_eq!(Value::from("x"), Value::Str("x".to_string()));
    assert_eq!(Value::from(vec![1, 2]), Value::Array(vec![1, 2]));
    assert_eq!(Value::from(&[3][..]), Value::Array(vec![3]));
    assert_eq!(ForwardTarget::All.as_abi(), FWD_ALL);
}

#[test]
fn host_unavailable_defaults() {
    // SAFETY: null memang diizinkan from_raw.
    let host = unsafe { Host::from_raw(ptr::null()) };
    assert!(!host.is_available());
    host.log_info("tidak ke mana-mana");
    assert_eq!(host.tick_count(), 0);
    assert_eq!(host.max_players(), 0);
    assert_eq!(host.config_get("hostname"), None);
    assert!(host
        .call_forward(ForwardTarget::All, "OnX", "", &[])
        .is_err());
    assert!(host.register_native("X", "", |_| 0).is_err());
    assert_eq!(host.set_timer(100, false, || {}), 0);
    assert!(!host.cancel_timer(1));
    let ran = Arc::new(AtomicBool::new(false));
    let flag = ran.clone();
    host.post_main_thread(move || flag.store(true, Ordering::SeqCst));
    assert!(!ran.load(Ordering::SeqCst), "closure dibuang, bukan jalan");
}

#[test]
fn sdk_end_to_end_against_mock_host() {
    {
        let mut mock = MOCK.lock().unwrap();
        mock.config = vec![
            ("hostname".to_string(), "Test Server".to_string()),
            ("long".to_string(), "x".repeat(300)),
        ];
    }
    let host_api = mock_host();

    // ABI mayor salah ditolak.
    let mut bad_host = mock_host();
    bad_host.abi_major = 2;
    let mut info: SampPluginInfo = unsafe { std::mem::zeroed() };
    let rc = unsafe { samp_rs_plugin_init(&bad_host, &mut info) };
    assert_eq!(rc, ERR_ABI);
    let rc = unsafe { samp_rs_plugin_init(ptr::null(), &mut info) };
    assert_eq!(rc, ERR_ABI);

    // Init sukses + info terisi.
    let rc = unsafe { samp_rs_plugin_init(&host_api, &mut info) };
    assert_eq!(rc, SAMP_OK);
    assert_eq!(info.abi_major, 1);
    assert_eq!(info.abi_minor, 1);
    assert_eq!(info.capabilities, CAP_TICK | CAP_TIMER);
    assert!(!info.user_data.is_null());
    let name = unsafe { read_str(info.name_ptr, info.name_len) };
    let version = unsafe { read_str(info.version_ptr, info.version_len) };
    assert_eq!(name, "test-plugin");
    assert_eq!(version, "1.2.3");
    assert!(info.callbacks.on_load.is_some());
    assert!(info.callbacks.on_unload.is_some());
    assert!(info.callbacks.on_tick.is_some());
    assert!(info.callbacks.on_script_load.is_some());
    assert!(info.callbacks.on_script_unload.is_some());

    // on_load: registrasi native + log.
    let on_load = info.callbacks.on_load.unwrap();
    let rc = unsafe { on_load(info.user_data, &host_api) };
    assert_eq!(rc, SAMP_OK);
    {
        let mock = MOCK.lock().unwrap();
        let names: Vec<&str> = mock.natives.iter().map(|n| n.0.as_str()).collect();
        assert_eq!(names, ["TestNative", "ArrNative", "PanicNative"]);
        assert_eq!(mock.natives[0].1, "isSr");
        assert!(mock
            .logs
            .iter()
            .any(|(_, m)| m.contains("test plugin load")));
    }

    // Panggil native trampolin: cell + string in, string out, ref out.
    let (func, user_data) = {
        let mock = MOCK.lock().unwrap();
        (mock.natives[0].2, mock.natives[0].3 as *mut c_void)
    };
    let text = "halo".to_string();
    let args = vec![
        SampArg {
            kind: ARG_CELL,
            cell: 41,
            ptr: ptr::null(),
            len: 0,
        },
        SampArg {
            kind: ARG_STR,
            cell: 0,
            ptr: text.as_ptr(),
            len: text.len() as u32,
        },
        SampArg {
            kind: ARG_STR_OUT,
            cell: 0,
            ptr: ptr::null(),
            len: 128,
        },
        SampArg {
            kind: ARG_REF,
            cell: 7,
            ptr: ptr::null(),
            len: 0,
        },
    ];
    let call = SampNativeCall {
        struct_size: std::mem::size_of::<SampNativeCall>() as u32,
        args: args.as_ptr(),
        arg_count: args.len() as u32,
        host: &host_api,
        call_ctx: ptr::null_mut(),
    };
    let retval = unsafe { func(user_data, &call) };
    assert_eq!(retval, 42);
    {
        let mock = MOCK.lock().unwrap();
        assert_eq!(mock.writes_str, [(2, "jawab:halo".to_string())]);
        assert_eq!(mock.writes_ref, [(3, 48)]);
    }

    // Native array + float in, array out.
    let (func, user_data) = {
        let mock = MOCK.lock().unwrap();
        (mock.natives[1].2, mock.natives[1].3 as *mut c_void)
    };
    let cells = vec![1, 2, 3];
    let args = vec![
        SampArg {
            kind: ARG_ARRAY,
            cell: 0,
            ptr: cells.as_ptr() as *const u8,
            len: cells.len() as u32,
        },
        SampArg {
            kind: ARG_FLOAT,
            cell: 2.5f32.to_bits() as i32,
            ptr: ptr::null(),
            len: 0,
        },
        SampArg {
            kind: ARG_ARRAY_OUT,
            cell: 0,
            ptr: ptr::null(),
            len: 16,
        },
    ];
    let call = SampNativeCall {
        struct_size: std::mem::size_of::<SampNativeCall>() as u32,
        args: args.as_ptr(),
        arg_count: args.len() as u32,
        host: &host_api,
        call_ctx: ptr::null_mut(),
    };
    let retval = unsafe { func(user_data, &call) };
    assert_eq!(retval, 8);
    {
        let mock = MOCK.lock().unwrap();
        assert_eq!(mock.writes_arr, [(2, vec![2, 4, 6])]);
    }

    // Panic di native tidak unwind keluar: return 0 + log error.
    let (func, user_data) = {
        let mock = MOCK.lock().unwrap();
        (mock.natives[2].2, mock.natives[2].3 as *mut c_void)
    };
    let call = SampNativeCall {
        struct_size: std::mem::size_of::<SampNativeCall>() as u32,
        args: ptr::null(),
        arg_count: 0,
        host: &host_api,
        call_ctx: ptr::null_mut(),
    };
    let retval = unsafe { func(user_data, &call) };
    assert_eq!(retval, 0);
    {
        let mock = MOCK.lock().unwrap();
        assert!(mock.logs.iter().any(|(_, m)| m.contains("panic")));
    }

    // Host langsung: log, config, tick, max_players.
    // SAFETY: host_api hidup selama test.
    let host = unsafe { Host::from_raw(&host_api) };
    host.log_warn("peringatan");
    assert_eq!(host.tick_count(), 12345);
    assert_eq!(host.max_players(), 1000);
    assert_eq!(host.config_get("hostname").as_deref(), Some("Test Server"));
    assert_eq!(host.config_get("long").map(|s| s.len()), Some(300));
    assert_eq!(host.config_get("tidak-ada"), None);
    {
        let mock = MOCK.lock().unwrap();
        assert!(mock
            .logs
            .iter()
            .any(|(level, m)| *level == LOG_WARN && m == "peringatan"));
    }

    // call_forward: konversi Value -> SampArg.
    let retval = host
        .call_forward(
            ForwardTarget::All,
            "OnTest",
            "isf",
            &[Value::from(7), Value::from("teks"), Value::from(0.5f32)],
        )
        .expect("call_forward sukses");
    assert_eq!(retval, 99);
    {
        let mock = MOCK.lock().unwrap();
        assert_eq!(mock.forwards.len(), 1);
        let fwd = &mock.forwards[0];
        assert_eq!(fwd.target, FWD_ALL);
        assert_eq!(fwd.name, "OnTest");
        assert_eq!(fwd.sig, "isf");
        assert_eq!(
            fwd.args,
            vec![
                (ARG_CELL, 7, String::new()),
                (ARG_STR, 0, "teks".to_string()),
                (ARG_FLOAT, 0.5f32.to_bits() as i32, String::new()),
            ]
        );
    }

    // post_main_thread + spawn_async: mock menjalankan closure.
    let posted = Arc::new(AtomicBool::new(false));
    let flag = posted.clone();
    host.post_main_thread(move || flag.store(true, Ordering::SeqCst));
    assert!(posted.load(Ordering::SeqCst));
    let spawned = Arc::new(AtomicBool::new(false));
    let flag = spawned.clone();
    host.spawn_async(move || flag.store(true, Ordering::SeqCst));
    assert!(spawned.load(Ordering::SeqCst));
    {
        let mock = MOCK.lock().unwrap();
        assert_eq!(mock.posted, 1);
        assert_eq!(mock.spawned, 1);
    }

    // Timer: pasang, picu manual dua kali, batalkan.
    let counter = Arc::new(AtomicU32::new(0));
    let c = counter.clone();
    let id = host.set_timer(500, true, move || {
        c.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(id, 42);
    let (cb, user_data) = {
        let mock = MOCK.lock().unwrap();
        assert_eq!(mock.timers.len(), 1);
        assert_eq!(mock.timers[0].1, 500);
        assert_eq!(mock.timers[0].2, 1);
        (mock.timers[0].3, mock.timers[0].4 as *mut c_void)
    };
    unsafe { cb(user_data) };
    unsafe { cb(user_data) };
    assert_eq!(counter.load(Ordering::SeqCst), 2);
    assert!(host.cancel_timer(id));
    {
        let mock = MOCK.lock().unwrap();
        assert_eq!(mock.cancelled, [42]);
    }

    // Callback lifecycle lain lewat tabel callbacks.
    let on_tick = info.callbacks.on_tick.unwrap();
    unsafe { on_tick(info.user_data, 16) };
    let on_script_load = info.callbacks.on_script_load.unwrap();
    unsafe { on_script_load(info.user_data, 3, 1) };
    let on_script_unload = info.callbacks.on_script_unload.unwrap();
    unsafe { on_script_unload(info.user_data, 3, 1) };
    let on_unload = info.callbacks.on_unload.unwrap();
    unsafe { on_unload(info.user_data) };
    let events = EVENTS.lock().unwrap().clone();
    assert_eq!(
        events,
        [
            "on_load",
            "on_tick:16",
            "on_script_load:3:1",
            "on_script_unload:3:1",
            "on_unload"
        ]
    );
}
