#![windows_subsystem = "windows"]

use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PROXY_FILE: &str = "proxy.txt";
const POS_FILE: &str = "window_pos.txt";
const WIN_W: i32 = 400;
const WIN_H: i32 = 430;
const DEFAULT_PROTO: &str = "http";
const DEFAULT_ADDR: &str = "103.237.102.191:11111";
const REG_PATH: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";

const INDEX_HTML: &[u8] = include_bytes!("../assets/index.html");
const CUTIA_CSS: &[u8] = include_bytes!("../assets/cutia.css");
const ICONES_JS: &[u8] = include_bytes!("../assets/icones.js");
const FONT_SANS: &[u8] = include_bytes!("../assets/SchibstedGrotesk-latin.woff2");
const FONT_MONO: &[u8] = include_bytes!("../assets/JetBrainsMono-latin.woff2");
const FAVICON_ICO: &[u8] = include_bytes!("../assets/app.ico");

#[link(name = "wininet")]
extern "system" {
    fn InternetSetOptionW(
        hInternet: *mut core::ffi::c_void,
        dwOption: u32,
        lpBuffer: *mut core::ffi::c_void,
        dwBufferLength: u32,
    ) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn GetSystemMetrics(nIndex: i32) -> i32;
}

const INTERNET_OPTION_SETTINGS_CHANGED: u32 = 39;
const INTERNET_OPTION_REFRESH: u32 = 37;

fn initial_window_pos(pos_path: &Path) -> (i32, i32) {
    let sw = unsafe { GetSystemMetrics(0) }.max(800);
    let sh = unsafe { GetSystemMetrics(1) }.max(600);
    if let Ok(saved) = fs::read_to_string(pos_path) {
        if let Some((xs, ys)) = saved.trim().split_once(',') {
            if let (Ok(x), Ok(y)) = (xs.trim().parse::<i32>(), ys.trim().parse::<i32>()) {
                if x >= -WIN_W / 2 && y >= 0 && x < sw - 80 && y < sh - 80 {
                    return (x, y);
                }
            }
        }
    }
    ((sw - WIN_W) / 2, (sh - WIN_H) / 2)
}

fn notify_proxy_change() {
    unsafe {
        InternetSetOptionW(std::ptr::null_mut(), INTERNET_OPTION_SETTINGS_CHANGED, std::ptr::null_mut(), 0);
        InternetSetOptionW(std::ptr::null_mut(), INTERNET_OPTION_REFRESH, std::ptr::null_mut(), 0);
    }
}

#[derive(Clone, Default)]
struct PrevProxy {
    active: bool,
    enable: String,
    server: Option<String>,
}

fn read_reg_value(name: &str) -> Option<String> {
    let out = Command::new("reg")
        .args(["query", REG_PATH, "/v", name])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let txt = String::from_utf8_lossy(&out.stdout);
    txt.lines()
        .find(|l| l.contains(name))
        .and_then(|l| l.split_whitespace().last())
        .map(|s| s.to_string())
}

fn enable_temp_system_proxy(proto: &str, addr: &str) -> PrevProxy {
    let prev = PrevProxy {
        active: true,
        enable: read_reg_value("ProxyEnable").unwrap_or_else(|| "0".to_string()),
        server: read_reg_value("ProxyServer"),
    };

    let proxy_val = if proto == "socks5" {
        format!("socks={addr}")
    } else {
        addr.to_string()
    };

    let _ = Command::new("reg")
        .args(["add", REG_PATH, "/v", "ProxyServer", "/t", "REG_SZ", "/d", &proxy_val, "/f"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let _ = Command::new("reg")
        .args(["add", REG_PATH, "/v", "ProxyEnable", "/t", "REG_DWORD", "/d", "1", "/f"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    notify_proxy_change();
    prev
}

fn restore_system_proxy(state: &Arc<Mutex<PrevProxy>>) {
    let mut guard = state.lock().unwrap();
    if !guard.active {
        return;
    }
    guard.active = false;

    let enable_val = if guard.enable == "0x1" || guard.enable == "1" { "1" } else { "0" };
    let _ = Command::new("reg")
        .args(["add", REG_PATH, "/v", "ProxyEnable", "/t", "REG_DWORD", "/d", enable_val, "/f"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();

    if let Some(ref srv) = guard.server {
        let _ = Command::new("reg")
            .args(["add", REG_PATH, "/v", "ProxyServer", "/t", "REG_SZ", "/d", srv, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    notify_proxy_change();
}

fn running_discord_exe() -> Option<PathBuf> {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-Command", "(Get-Process Discord -ErrorAction SilentlyContinue | Select-Object -First 1).Path"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if p.is_empty() {
        None
    } else {
        let pb = PathBuf::from(p);
        pb.is_file().then_some(pb)
    }
}

fn find_discord_exe() -> Option<PathBuf> {
    if let Some(running) = running_discord_exe() {
        return Some(running);
    }

    let mut roots = Vec::new();
    for var in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(p) = env::var_os(var) {
            roots.push(PathBuf::from(p).join("Discord"));
        }
    }
    if let Some(pd) = env::var_os("PROGRAMDATA") {
        if let Some(user) = env::var_os("USERNAME") {
            roots.push(PathBuf::from(&pd).join(user).join("Discord"));
        }
        roots.push(PathBuf::from(pd).join("Discord"));
    }

    for base in roots {
        let Ok(entries) = fs::read_dir(&base) else {
            continue;
        };
        let mut apps: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.is_dir()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|s| s.starts_with("app-"))
                        .unwrap_or(false)
            })
            .collect();

        apps.sort();
        if let Some(exe) = apps
            .into_iter()
            .rev()
            .map(|dir| dir.join("Discord.exe"))
            .find(|exe| exe.is_file())
        {
            return Some(exe);
        }
    }
    None
}

fn find_msedge_exe() -> Option<PathBuf> {
    let candidates = [
        env::var_os("ProgramFiles(x86)").map(|p| PathBuf::from(p).join("Microsoft/Edge/Application/msedge.exe")),
        env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join("Microsoft/Edge/Application/msedge.exe")),
        env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Microsoft/Edge/Application/msedge.exe")),
    ];
    candidates.into_iter().flatten().find(|p| p.is_file())
}

fn is_discord_running() -> bool {
    let Ok(out) = Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq Discord.exe", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return false;
    };
    String::from_utf8_lossy(&out.stdout).contains("Discord.exe")
}

fn kill_discord() {
    let _ = Command::new("taskkill")
        .args(["/F", "/IM", "Discord.exe"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let deadline = Instant::now() + Duration::from_secs(2);
    while is_discord_running() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(100));
    }
}

fn launch_discord(proto: &str, addr: &str, state: &Arc<Mutex<PrevProxy>>) -> Result<(), String> {
    let exe = find_discord_exe().ok_or_else(|| "Discord não encontrado no PC.".to_string())?;
    kill_discord();
    let prev = enable_temp_system_proxy(proto, addr);
    *state.lock().unwrap() = prev;

    Command::new(&exe)
        .spawn()
        .map(|_| ())
        .map_err(|e| {
            restore_system_proxy(state);
            format!("Falha ao abrir o Discord: {e}")
        })
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut raw = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let header_end;

    loop {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&tmp[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if raw.len() > 32_768 {
            return None;
        }
    }

    let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();

    let content_len = lines
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            if k.eq_ignore_ascii_case("content-length") {
                v.trim().parse::<usize>().ok()
            } else {
                None
            }
        })
        .unwrap_or(0)
        .min(65_536);

    while raw.len() < header_end + content_len {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&tmp[..n]);
    }

    let body_end = (header_end + content_len).min(raw.len());
    let body = raw[header_end..body_end].to_vec();
    Some((method, path, body))
}

fn send_response(mut stream: TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
}

fn parse_saved_proxy(raw: &str) -> (String, String) {
    let s = raw.trim();
    if let Some((p, a)) = s.split_once("://") {
        (p.to_lowercase(), a.to_string())
    } else if !s.is_empty() {
        (DEFAULT_PROTO.to_string(), s.to_string())
    } else {
        (DEFAULT_PROTO.to_string(), DEFAULT_ADDR.to_string())
    }
}

struct AppState {
    config_path: PathBuf,
    pos_path: PathBuf,
    proxy_state: Arc<Mutex<PrevProxy>>,
    last_ping: Mutex<Instant>,
    client_seen: AtomicBool,
    should_quit: AtomicBool,
}

fn handle_client(mut stream: TcpStream, state: &Arc<AppState>) {
    let Some((method, path, body)) = read_http_request(&mut stream) else {
        return;
    };

    *state.last_ping.lock().unwrap() = Instant::now();

    match (method.as_str(), path.as_str()) {
        ("GET", "/") => {
            state.client_seen.store(true, Ordering::Relaxed);
            send_response(stream, "200 OK", "text/html; charset=utf-8", INDEX_HTML);
        }
        ("GET", "/favicon.ico") => send_response(stream, "200 OK", "image/x-icon", FAVICON_ICO),
        ("GET", "/dist/cutia.css") => send_response(stream, "200 OK", "text/css; charset=utf-8", CUTIA_CSS),
        ("GET", "/referencia/icones.js") => send_response(stream, "200 OK", "application/javascript; charset=utf-8", ICONES_JS),
        ("GET", "/fonts/SchibstedGrotesk-latin.woff2") => send_response(stream, "200 OK", "font/woff2", FONT_SANS),
        ("GET", "/fonts/JetBrainsMono-latin.woff2") => send_response(stream, "200 OK", "font/woff2", FONT_MONO),
        ("GET", "/api/ping") => {
            state.client_seen.store(true, Ordering::Relaxed);
            send_response(stream, "200 OK", "text/plain", b"ok");
        }
        ("GET", "/api/status") => {
            let saved = fs::read_to_string(&state.config_path).unwrap_or_default();
            let (proto, addr) = parse_saved_proxy(&saved);
            let resp = format!(
                "{{\"proto\":\"{}\",\"addr\":\"{}\"}}",
                json_escape(&proto),
                json_escape(&addr)
            );
            send_response(stream, "200 OK", "application/json; charset=utf-8", resp.as_bytes());
        }
        ("POST", "/api/launch") => {
            let raw_body = String::from_utf8_lossy(&body);
            let (proto, addr) = raw_body.trim().split_once('|').unwrap_or((DEFAULT_PROTO, raw_body.trim()));
            let addr = addr.trim().trim_start_matches("socks5://").trim_start_matches("http://");
            if addr.is_empty() {
                send_response(stream, "400 Bad Request", "application/json", r#"{"ok":false,"error":"Endereço vazio."}"#.as_bytes());
                return;
            }
            let _ = fs::write(&state.config_path, format!("{proto}://{addr}"));
            let resp = match launch_discord(proto, addr, &state.proxy_state) {
                Ok(()) => r#"{"ok":true}"#.to_string(),
                Err(e) => format!("{{\"ok\":false,\"error\":\"{}\"}}", json_escape(&e)),
            };
            send_response(stream, "200 OK", "application/json; charset=utf-8", resp.as_bytes());
        }
        ("POST", "/api/pos") => {
            let raw_body = String::from_utf8_lossy(&body);
            let _ = fs::write(&state.pos_path, raw_body.trim());
            send_response(stream, "200 OK", "application/json", br#"{"ok":true}"#);
        }
        ("POST", "/api/finish") | ("POST", "/api/quit") => {
            restore_system_proxy(&state.proxy_state);
            state.should_quit.store(true, Ordering::Relaxed);
            send_response(stream, "200 OK", "application/json", br#"{"ok":true}"#);
        }
        _ => send_response(stream, "404 Not Found", "text/plain", b"Not Found"),
    }
}

fn main() {
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    let config_path = exe_dir.join(PROXY_FILE);
    let pos_path = exe_dir.join(POS_FILE);
    let (win_x, win_y) = initial_window_pos(&pos_path);

    let Ok(listener) = TcpListener::bind("127.0.0.1:0") else {
        std::process::exit(1);
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    let url = format!("http://127.0.0.1:{port}");

    let state = Arc::new(AppState {
        config_path,
        pos_path,
        proxy_state: Arc::new(Mutex::new(PrevProxy::default())),
        last_ping: Mutex::new(Instant::now()),
        client_seen: AtomicBool::new(false),
        should_quit: AtomicBool::new(false),
    });

    let srv_state = state.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let st = srv_state.clone();
            thread::spawn(move || handle_client(stream, &st));
        }
    });

    let profile_dir = env::temp_dir().join(format!("cutia-discord-proxy-{}", std::process::id()));
    if let Some(edge) = find_msedge_exe() {
        let _ = Command::new(edge)
            .args([
                &format!("--app={url}"),
                &format!("--window-size={WIN_W},{WIN_H}"),
                &format!("--window-position={win_x},{win_y}"),
                &format!("--user-data-dir={}", profile_dir.display()),
            ])
            .spawn();
    } else {
        let _ = Command::new("cmd")
            .args(["/C", "start", "", &url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }

    // Mantém servidor vivo enquanto a UI estiver aberta (via heartbeat), independente do processo pai do Edge
    let start = Instant::now();
    loop {
        thread::sleep(Duration::from_millis(500));
        if state.should_quit.load(Ordering::Relaxed) {
            break;
        }
        let elapsed_since_ping = state.last_ping.lock().unwrap().elapsed();
        let seen = state.client_seen.load(Ordering::Relaxed);
        if (seen && elapsed_since_ping > Duration::from_secs(6))
            || (!seen && start.elapsed() > Duration::from_secs(20))
        {
            break;
        }
    }

    restore_system_proxy(&state.proxy_state);
    let _ = fs::remove_dir_all(&profile_dir);
}
