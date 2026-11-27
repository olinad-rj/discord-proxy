#![windows_subsystem = "windows"]

use std::env;
use std::fs;
use std::io::{self, Read, Write};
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
const WIN_W: i32 = 420;
const WIN_H: i32 = 520;
const DEFAULT_PROTO: &str = "http";
const DEFAULT_ADDR: &str = "64.137.10.153:5803";
const DEFAULT_AUTH: &str = match option_env!("BUILTIN_AUTH") {
    Some(v) => v,
    None => "",
};

const INDEX_HTML: &[u8] = include_bytes!("../assets/index.html");
const CUTIA_CSS: &[u8] = include_bytes!("../assets/cutia.css");
const ICONES_JS: &[u8] = include_bytes!("../assets/icones.js");
const FONT_SANS: &[u8] = include_bytes!("../assets/SchibstedGrotesk-latin.woff2");
const FONT_MONO: &[u8] = include_bytes!("../assets/JetBrainsMono-latin.woff2");
const FAVICON_ICO: &[u8] = include_bytes!("../assets/app.ico");

#[link(name = "user32")]
extern "system" {
    fn GetSystemMetrics(nIndex: i32) -> i32;
}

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

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn pipe_bidirectional(mut a: TcpStream, mut b: TcpStream) {
    let Ok(mut a2) = a.try_clone() else { return };
    let Ok(mut b2) = b.try_clone() else { return };
    let t = thread::spawn(move || {
        let _ = io::copy(&mut a2, &mut b2);
        let _ = b2.shutdown(std::net::Shutdown::Write);
    });
    let _ = io::copy(&mut b, &mut a);
    let _ = a.shutdown(std::net::Shutdown::Write);
    let _ = t.join();
}

fn handle_http_relay(mut client: TcpStream, upstream_addr: &str, auth_b64: &str) {
    let _ = client.set_read_timeout(Some(Duration::from_secs(15)));
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let header_end;
    loop {
        let Ok(n) = client.read(&mut tmp) else { return };
        if n == 0 { return; }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if buf.len() > 32_768 { return; }
    }
    let _ = client.set_read_timeout(None);

    let Ok(mut upstream) = TcpStream::connect(upstream_addr) else {
        let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n");
        return;
    };

    let head = String::from_utf8_lossy(&buf[..header_end - 4]);
    let mut out = String::with_capacity(head.len() + 128);
    for (i, line) in head.split("\r\n").enumerate() {
        if i > 0 && line.to_ascii_lowercase().starts_with("proxy-authorization:") {
            continue;
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str(&format!("Proxy-Authorization: Basic {auth_b64}\r\n\r\n"));

    if upstream.write_all(out.as_bytes()).is_err() {
        return;
    }
    if buf.len() > header_end && upstream.write_all(&buf[header_end..]).is_err() {
        return;
    }
    pipe_bidirectional(client, upstream);
}

fn handle_socks5_relay(mut client: TcpStream, upstream_addr: &str, user: &str, pass: &str) {
    let _ = client.set_read_timeout(Some(Duration::from_secs(15)));
    let mut hdr = [0u8; 2];
    if client.read_exact(&mut hdr).is_err() || hdr[0] != 0x05 { return; }
    let mut methods = vec![0u8; hdr[1] as usize];
    if client.read_exact(&mut methods).is_err() { return; }
    if client.write_all(&[0x05, 0x00]).is_err() { return; }

    let mut req_head = [0u8; 4];
    if client.read_exact(&mut req_head).is_err() || req_head[0] != 0x05 { return; }
    let mut addr_buf = Vec::new();
    match req_head[3] {
        0x01 => {
            let mut b = [0u8; 6];
            if client.read_exact(&mut b).is_err() { return; }
            addr_buf.extend_from_slice(&b);
        }
        0x03 => {
            let mut len = [0u8; 1];
            if client.read_exact(&mut len).is_err() { return; }
            addr_buf.push(len[0]);
            let mut b = vec![0u8; len[0] as usize + 2];
            if client.read_exact(&mut b).is_err() { return; }
            addr_buf.extend_from_slice(&b);
        }
        0x04 => {
            let mut b = [0u8; 18];
            if client.read_exact(&mut b).is_err() { return; }
            addr_buf.extend_from_slice(&b);
        }
        _ => return,
    }
    let _ = client.set_read_timeout(None);

    let Ok(mut upstream) = TcpStream::connect(upstream_addr) else {
        let _ = client.write_all(&[0x05, 0x01, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);
        return;
    };

    // Autentica no SOCKS5 upstream (user/pass 0x02)
    if upstream.write_all(&[0x05, 0x01, 0x02]).is_err() { return; }
    let mut u_resp = [0u8; 2];
    if upstream.read_exact(&mut u_resp).is_err() || u_resp != [0x05, 0x02] { return; }

    let ub = user.as_bytes();
    let pb = pass.as_bytes();
    let mut auth_pkt = Vec::with_capacity(3 + ub.len() + pb.len());
    auth_pkt.push(0x01);
    auth_pkt.push(ub.len().min(255) as u8);
    auth_pkt.extend_from_slice(&ub[..ub.len().min(255)]);
    auth_pkt.push(pb.len().min(255) as u8);
    auth_pkt.extend_from_slice(&pb[..pb.len().min(255)]);
    if upstream.write_all(&auth_pkt).is_err() { return; }
    let mut a_resp = [0u8; 2];
    if upstream.read_exact(&mut a_resp).is_err() || a_resp != [0x01, 0x00] { return; }

    let mut full_req = Vec::with_capacity(4 + addr_buf.len());
    full_req.extend_from_slice(&req_head);
    full_req.extend_from_slice(&addr_buf);
    if upstream.write_all(&full_req).is_err() { return; }

    pipe_bidirectional(client, upstream);
}

#[derive(Clone, Default)]
struct RelayConfig {
    active: bool,
    proto: String,
    upstream: String,
    user: String,
    pass: String,
    auth_b64: String,
}

fn start_relay_server(relay_cfg: Arc<Mutex<RelayConfig>>) -> Option<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let cfg = relay_cfg.lock().unwrap().clone();
            if !cfg.active { continue; }
            thread::spawn(move || {
                if cfg.proto == "socks5" {
                    handle_socks5_relay(stream, &cfg.upstream, &cfg.user, &cfg.pass);
                } else {
                    handle_http_relay(stream, &cfg.upstream, &cfg.auth_b64);
                }
            });
        }
    });
    Some(port)
}

fn running_discord_exe() -> Option<PathBuf> {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-Command", "(Get-Process Discord -ErrorAction SilentlyContinue | Select-Object -First 1).Path"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if p.is_empty() { None } else {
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
        let Ok(entries) = fs::read_dir(&base) else { continue };
        let mut apps: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()).map(|s| s.starts_with("app-")).unwrap_or(false))
            .collect();
        apps.sort();
        if let Some(exe) = apps.into_iter().rev().map(|d| d.join("Discord.exe")).find(|e| e.is_file()) {
            return Some(exe);
        }
    }
    None
}

fn find_msedge_exe() -> Option<PathBuf> {
    [
        env::var_os("ProgramFiles(x86)").map(|p| PathBuf::from(p).join("Microsoft/Edge/Application/msedge.exe")),
        env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join("Microsoft/Edge/Application/msedge.exe")),
        env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Microsoft/Edge/Application/msedge.exe")),
    ].into_iter().flatten().find(|p| p.is_file())
}

fn is_discord_running() -> bool {
    let Ok(out) = Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq Discord.exe", "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output() else { return false };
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

fn resolve_credentials(addr: &str, use_auth: bool, user: &str, pass: &str) -> Option<(String, String)> {
    if use_auth && !user.is_empty() {
        return Some((user.to_string(), pass.to_string()));
    }
    if addr == DEFAULT_ADDR {
        if let Some((du, dp)) = DEFAULT_AUTH.trim().split_once(':') {
            return Some((du.to_string(), dp.to_string()));
        }
    }
    None
}

fn launch_discord(
    proto: &str,
    addr: &str,
    force_udp: bool,
    creds: Option<(String, String)>,
    relay_cfg: &Arc<Mutex<RelayConfig>>,
    relay_port: u16,
) -> Result<(), String> {
    let exe = find_discord_exe().ok_or_else(|| "Discord não encontrado no PC.".to_string())?;
    kill_discord();

    let proxy_flag = if let Some((u, p)) = creds {
        let b64 = base64_encode(format!("{u}:{p}").as_bytes());
        *relay_cfg.lock().unwrap() = RelayConfig {
            active: true,
            proto: proto.to_string(),
            upstream: addr.to_string(),
            user: u,
            pass: p,
            auth_b64: b64,
        };
        format!("--proxy-server={proto}://127.0.0.1:{relay_port}")
    } else {
        relay_cfg.lock().unwrap().active = false;
        format!("--proxy-server={proto}://{addr}")
    };

    let mut cmd = Command::new(&exe);
    cmd.arg(&proxy_flag);
    if force_udp {
        cmd.arg("--force-webrtc-ip-handling-policy=disable_non_proxied_udp");
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Falha ao abrir o Discord: {e}"))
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
        if n == 0 { return None; }
        raw.extend_from_slice(&tmp[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if raw.len() > 32_768 { return None; }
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
            if k.eq_ignore_ascii_case("content-length") { v.trim().parse::<usize>().ok() } else { None }
        })
        .unwrap_or(0)
        .min(65_536);
    while raw.len() < header_end + content_len {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 { break; }
        raw.extend_from_slice(&tmp[..n]);
    }
    Some((method, path, raw[header_end..(header_end + content_len).min(raw.len())].to_vec()))
}

fn send_response(mut stream: TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
}

fn parse_saved_proxy(raw: &str) -> (String, String, bool, bool, String) {
    let mut parts = raw.trim().split('|');
    let first = parts.next().unwrap_or("");
    let force_udp = parts.next().unwrap_or("0") == "1";
    let use_auth = parts.next().unwrap_or("0") == "1";
    let user = parts.next().unwrap_or("").to_string();
    if let Some((p, a)) = first.split_once("://") {
        (p.to_lowercase(), a.to_string(), force_udp, use_auth, user)
    } else if !first.is_empty() {
        (DEFAULT_PROTO.to_string(), first.to_string(), force_udp, use_auth, user)
    } else {
        (DEFAULT_PROTO.to_string(), DEFAULT_ADDR.to_string(), force_udp, false, String::new())
    }
}

struct AppState {
    config_path: PathBuf,
    pos_path: PathBuf,
    relay_cfg: Arc<Mutex<RelayConfig>>,
    relay_port: u16,
    last_ping: Mutex<Instant>,
    client_seen: AtomicBool,
    should_quit: AtomicBool,
}

fn handle_client(mut stream: TcpStream, state: &Arc<AppState>) {
    let Some((method, path, body)) = read_http_request(&mut stream) else { return };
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
            let (proto, addr, force_udp, use_auth, user) = parse_saved_proxy(&saved);
            let resp = format!(
                "{{\"proto\":\"{}\",\"addr\":\"{}\",\"force_udp\":{},\"use_auth\":{},\"user\":\"{}\",\"running\":{}}}",
                json_escape(&proto),
                json_escape(&addr),
                force_udp,
                use_auth,
                json_escape(&user),
                is_discord_running()
            );
            send_response(stream, "200 OK", "application/json; charset=utf-8", resp.as_bytes());
        }
        ("POST", "/api/launch") => {
            let raw_body = String::from_utf8_lossy(&body);
            let mut parts = raw_body.trim().split('|');
            let proto = parts.next().unwrap_or(DEFAULT_PROTO);
            let addr = parts.next().unwrap_or("").trim().trim_start_matches("socks5://").trim_start_matches("http://");
            let force_udp = parts.next().unwrap_or("0") == "1";
            let use_auth = parts.next().unwrap_or("0") == "1";
            let user = parts.next().unwrap_or("").trim();
            let pass = parts.next().unwrap_or("");
            if addr.is_empty() {
                send_response(stream, "400 Bad Request", "application/json", r#"{"ok":false,"error":"Endereço vazio."}"#.as_bytes());
                return;
            }
            if use_auth {
                let _ = fs::write(&state.config_path, format!("{proto}://{addr}|{}|1|{user}", if force_udp { "1" } else { "0" }));
            } else {
                let _ = fs::write(&state.config_path, format!("{proto}://{addr}|{}|0|", if force_udp { "1" } else { "0" }));
            }
            let creds = resolve_credentials(addr, use_auth, user, pass);
            let resp = match launch_discord(proto, addr, force_udp, creds, &state.relay_cfg, state.relay_port) {
                Ok(()) => r#"{"ok":true}"#.to_string(),
                Err(e) => format!("{{\"ok\":false,\"error\":\"{}\"}}", json_escape(&e)),
            };
            send_response(stream, "200 OK", "application/json; charset=utf-8", resp.as_bytes());
        }
        ("POST", "/api/stop") => {
            kill_discord();
            send_response(stream, "200 OK", "application/json", br#"{"ok":true}"#);
        }
        ("POST", "/api/pos") => {
            let raw_body = String::from_utf8_lossy(&body);
            let _ = fs::write(&state.pos_path, raw_body.trim());
            send_response(stream, "200 OK", "application/json", br#"{"ok":true}"#);
        }
        ("POST", "/api/quit") => {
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

    let relay_cfg = Arc::new(Mutex::new(RelayConfig::default()));
    let Some(relay_port) = start_relay_server(relay_cfg.clone()) else {
        std::process::exit(1);
    };

    let Ok(listener) = TcpListener::bind("127.0.0.1:0") else {
        std::process::exit(1);
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    let url = format!("http://127.0.0.1:{port}");

    let state = Arc::new(AppState {
        config_path,
        pos_path,
        relay_cfg,
        relay_port,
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

    let _ = fs::remove_dir_all(&profile_dir);
}
