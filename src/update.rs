//! Atualizacao automatica silenciosa via releases do GitHub (WinHTTP).
//! So registra erro de verdade no log; 404/sem release e silencio.

use windows::core::{w, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

const API_URL: &str = "https://api.github.com/repos/diegovansavis/velozbrowser/releases/latest";
const CURRENT: &str = env!("CARGO_PKG_VERSION");

fn wide_local(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn http_session() -> *mut core::ffi::c_void {
    unsafe {
        let ua = wide_local("VelozBrowser");
        let s = WinHttpOpen(PCWSTR(ua.as_ptr()), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        if !s.is_null() {
            let _ = WinHttpSetTimeouts(s, 8000, 8000, 20000, 20000);
        }
        s
    }
}

/// Quebra a URL em (host, porta, caminho). So http/https.
fn split_url(url: &str) -> (String, u16, String, bool) {
    let (secure, rest) = if let Some(r) = url.strip_prefix("https://") { (true, r) } else if let Some(r) = url.strip_prefix("http://") { (false, r) } else { (false, url) };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let host = authority.split('@').next_back().unwrap_or(authority);
    let (host, port) = match host.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h.to_string(), p.parse().unwrap_or(if secure { 443 } else { 80 })),
        _ => (host.to_string(), if secure { 443 } else { 80 }),
    };
    (host, port, path.to_string(), secure)
}

fn open_get(session: *mut core::ffi::c_void, url: &str) -> *mut core::ffi::c_void {
    unsafe {
        let (host, port, path, secure) = split_url(url);
        let hw = wide_local(&host);
        let conn = WinHttpConnect(session, PCWSTR(hw.as_ptr()), port, 0);
        if conn.is_null() {
            return std::ptr::null_mut();
        }
        let pw = wide_local(&path);
        let flags = if secure { WINHTTP_OPEN_REQUEST_FLAGS(WINHTTP_FLAG_SECURE.0) } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let h = WinHttpOpenRequest(
            conn,
            w!("GET"),
            PCWSTR(pw.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if h.is_null() {
            let _ = WinHttpCloseHandle(conn);
        }
        h
    }
}

fn status_code(h: *mut core::ffi::c_void) -> u32 {
    unsafe {
        let mut status = 0u32;
        let mut sz = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            h,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut sz,
            std::ptr::null_mut(),
        );
        status
    }
}

fn read_all(h: *mut core::ffi::c_void, max: usize, mut sink: impl FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
    unsafe {
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(h, &mut avail).is_err() || avail == 0 {
                break;
            }
            let mut buf = vec![0u8; avail.min(65536) as usize];
            let mut read = 0u32;
            WinHttpReadData(h, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read).map_err(|e| e.to_string())?;
            sink(&buf[..read as usize])?;
        }
        Ok(())
    }
    .map(|_| ())
    .or_else(|e| Err(e))
    .map(|_| {
        let _ = max;
    })
    .map_err(|e| e)
}

fn get_bytes(url: &str, extra_headers: Option<&str>, max: usize) -> Result<Vec<u8>, String> {
    let session = http_session();
    if session.is_null() {
        return Err("WinHttpOpen".into());
    }
    let h = open_get(session, url);
    if h.is_null() {
        unsafe { let _ = WinHttpCloseHandle(session); }
        return Err("WinHttpOpenRequest".into());
    }
    let hdrs = extra_headers.map(wide_local);
    let hdr_slice: Option<&[u16]> = hdrs.as_deref().map(|v| &v[..v.len() - 1]);
    let res = unsafe {
        WinHttpSendRequest(h, hdr_slice, None, 0, 0, 0)
            .and_then(|_| WinHttpReceiveResponse(h, std::ptr::null_mut()))
    };
    if res.is_err() {
        unsafe {
            let _ = WinHttpCloseHandle(h);
            let _ = WinHttpCloseHandle(session);
        }
        return Err("send/receive".into());
    }
    let status = status_code(h);
    if status != 200 {
        unsafe {
            let _ = WinHttpCloseHandle(h);
            let _ = WinHttpCloseHandle(session);
        }
        return Err(format!("HTTP {status}"));
    }
    let mut out = Vec::new();
    let r = read_all(h, max, |chunk| {
        if out.len() + chunk.len() > max {
            return Err("too big".into());
        }
        out.extend_from_slice(chunk);
        Ok(())
    });
    unsafe {
        let _ = WinHttpCloseHandle(h);
        let _ = WinHttpCloseHandle(session);
    }
    r?;
    Ok(out)
}

fn content_length(h: *mut core::ffi::c_void) -> Option<u64> {
    unsafe {
        let mut buf = [0u16; 64];
        let mut sz = (buf.len() * 2) as u32;
        let ok = WinHttpQueryHeaders(
            h,
            WINHTTP_QUERY_CONTENT_LENGTH,
            PCWSTR::null(),
            Some(buf.as_mut_ptr().cast()),
            &mut sz,
            std::ptr::null_mut(),
        );
        if ok.is_err() || sz < 4 {
            return None;
        }
        // sz volta em bytes; o texto pode ou nao trazer o nulo final
        let chars = (sz as usize / 2).min(buf.len());
        let end = buf[..chars].iter().position(|&c| c == 0).unwrap_or(chars);
        let s = String::from_utf16_lossy(&buf[..end]);
        s.trim().parse().ok()
    }
}

fn download_file(url: &str, dest: &std::path::Path) -> Result<(), String> {
    let session = http_session();
    if session.is_null() {
        return Err("WinHttpOpen".into());
    }
    let h = open_get(session, url);
    if h.is_null() {
        unsafe { let _ = WinHttpCloseHandle(session); }
        return Err("req".into());
    }
    let res = unsafe {
        WinHttpSendRequest(h, None, None, 0, 0, 0)
            .and_then(|_| WinHttpReceiveResponse(h, std::ptr::null_mut()))
    };
    if res.is_err() {
        unsafe {
            let _ = WinHttpCloseHandle(h);
            let _ = WinHttpCloseHandle(session);
        }
        return Err("download falhou".into());
    }
    let status = status_code(h);
    if status != 200 {
        unsafe {
            let _ = WinHttpCloseHandle(h);
            let _ = WinHttpCloseHandle(session);
        }
        return Err(format!("HTTP {status}"));
    }
    let expected = content_length(h);
    let mut f = std::fs::File::create(dest).map_err(|e| e.to_string())?;
    use std::io::Write;
    let r = read_all(h, usize::MAX, |chunk| f.write_all(chunk).map_err(|e| e.to_string()));
    unsafe {
        let _ = WinHttpCloseHandle(h);
        let _ = WinHttpCloseHandle(session);
    }
    r?;
    // confere se o instalador baixou inteiro antes de instalar
    let size = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        return Err("instalador vazio".into());
    }
    if let Some(e) = expected {
        if size != e {
            return Err(format!("instalador incompleto ({size}/{e} bytes)"));
        }
    }
    Ok(())
}

/// GET simples reutilizavel (adblock, sugestoes etc). Devolve o corpo.
pub fn http_get(url: &str, max: usize) -> Result<Vec<u8>, String> {
    get_bytes(url, Some("User-Agent: VelozBrowser\r\n"), max)
}

fn parse_version(tag: &str) -> Vec<u64> {
    tag.trim_start_matches('v')
        .split('.')
        .filter_map(|p| p.trim().parse().ok())
        .collect()
}

fn is_newer(a: &str, b: &str) -> bool {
    let pa = parse_version(a);
    let pb = parse_version(b);
    for i in 0..3 {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        if x != y {
            return x > y;
        }
    }
    false
}

/// Instalador baixado e verificado, esperando a janela principal fechar
/// com sessao salva antes de rodar. A thread de update nao tem acesso ao
/// Browser, entao ela so avisa a UI pelo WM_VZ_UPDATE.
static PENDING: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

pub fn take_pending() -> Option<std::path::PathBuf> {
    PENDING.lock().ok()?.take()
}

fn note_err(e: &str) {
    // so registra quando o erro muda: offline nao pode encher o log
    static LAST: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    if let Ok(mut g) = LAST.lock() {
        if g.as_deref() == Some(e) {
            return;
        }
        *g = Some(e.to_string());
    }
    crate::log_error(&format!("update: {e}"));
}

/// Roda em thread separada: checa release nova, baixa, verifica e avisa a
/// janela principal para salvar a sessao e instalar em silencio.
pub fn check_and_update(hwnd: isize) {
    let raw = match get_bytes(API_URL, Some("User-Agent: VelozBrowser\r\nAccept: application/vnd.github+json\r\n"), 1 << 20) {
        Ok(r) => r,
        Err(e) => {
            if e != "HTTP 404" && e != "HTTP 403" {
                note_err(&e);
            }
            return;
        }
    };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&raw) else {
        note_err("JSON invalido");
        return;
    };
    let tag = json["tag_name"].as_str().unwrap_or("");
    let version = parse_version(tag).iter().map(|n| n.to_string()).collect::<Vec<_>>().join(".");
    if version.is_empty() || !is_newer(&version, CURRENT) {
        return;
    }
    let assets = json["assets"].as_array().cloned().unwrap_or_default();
    let asset_name = format!("VelozBrowser-Setup-{version}.exe");
    let asset = assets
        .iter()
        .find(|a| a["name"].as_str().map(|n| n.eq_ignore_ascii_case(&asset_name)).unwrap_or(false))
        .or_else(|| {
            assets.iter().find(|a| {
                a["name"].as_str().map(|n| n.starts_with("VelozBrowser-Setup-") && n.ends_with(".exe")).unwrap_or(false)
            })
        });
    let Some(asset) = asset else { return };
    let url = asset["browser_download_url"].as_str().unwrap_or("").to_string();
    if url.is_empty() {
        return;
    }

    let tmp = std::env::temp_dir().join(format!("VelozBrowser-Setup-{version}.exe"));
    match download_file(&url, &tmp) {
        Ok(()) => {
            // espera downloads em andamento terminarem antes de fechar;
            // teto de 20 min para um download travado nao bloquear sempre
            let mut waited = 0u32;
            while crate::store::dl_active_count() > 0 && waited < 600 {
                if waited == 0 {
                    crate::log_error("update: aguardando downloads em andamento");
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
                waited += 1;
            }
            if waited >= 600 {
                crate::log_error("update: download ativo ha mais de 20min, atualizando mesmo assim");
            }
            if let Ok(mut g) = PENDING.lock() {
                *g = Some(tmp);
            }
            unsafe {
                use windows::Win32::Foundation::HWND;
                use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
                let _ = PostMessageW(Some(HWND(hwnd as *mut core::ffi::c_void)), crate::WM_VZ_UPDATE, windows::Win32::Foundation::WPARAM(0), windows::Win32::Foundation::LPARAM(0));
            }
        }
        Err(e) => note_err(&format!("download: {e}")),
    }
}
