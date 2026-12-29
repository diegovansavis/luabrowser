//! Atualizacao automatica delta silenciosa via releases do GitHub (WinHTTP).
//! Puxa somente os arquivos novos ou alterados (tamanho + SHA-256), valida
//! tudo antes de trocar e reabre sozinho na versao nova.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use windows::core::{w, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

const API_URL: &str = "https://api.github.com/repos/diegovansavis/velozbrowser/releases/latest";
const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestFile {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub exe: String,
    #[serde(default)]
    pub files: Vec<ManifestFile>,
}

#[derive(Debug, Clone)]
pub struct StagedUpdate {
    pub staging_dir: PathBuf,
    pub app_dir: PathBuf,
    pub exe_name: String,
    pub files_to_replace: Vec<String>,
}

static STAGED: std::sync::Mutex<Option<StagedUpdate>> = std::sync::Mutex::new(None);

pub fn take_staged() -> Option<StagedUpdate> {
    STAGED.lock().ok()?.take()
}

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

fn open_get(session: *mut core::ffi::c_void, url: &str) -> (*mut core::ffi::c_void, *mut core::ffi::c_void) {
    unsafe {
        let (host, port, path, secure) = split_url(url);
        let hw = wide_local(&host);
        let conn = WinHttpConnect(session, PCWSTR(hw.as_ptr()), port, 0);
        if conn.is_null() {
            return (std::ptr::null_mut(), std::ptr::null_mut());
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
            return (std::ptr::null_mut(), std::ptr::null_mut());
        }
        (conn, h)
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

fn get_bytes(url: &str, extra_headers: Option<&str>, max: usize) -> Result<Vec<u8>, String> {
    let session = http_session();
    if session.is_null() {
        return Err("WinHttpOpen".into());
    }
    let (conn, h) = open_get(session, url);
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
    if let Err(e) = res {
        unsafe { let _ = WinHttpCloseHandle(h); let _ = WinHttpCloseHandle(conn); let _ = WinHttpCloseHandle(session); }
        return Err(e.to_string());
    }
    let status = status_code(h);
    if !(200..300).contains(&status) {
        unsafe { let _ = WinHttpCloseHandle(h); let _ = WinHttpCloseHandle(conn); let _ = WinHttpCloseHandle(session); }
        return Err(format!("HTTP {status}"));
    }
    let mut out = Vec::new();
    unsafe {
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(h, &mut avail).is_err() || avail == 0 {
                break;
            }
            let mut buf = vec![0u8; avail.min(65536) as usize];
            let mut read = 0u32;
            if WinHttpReadData(h, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read).is_err() || read == 0 {
                break;
            }
            out.extend_from_slice(&buf[..read as usize]);
            if out.len() >= max {
                break;
            }
        }
        let _ = WinHttpCloseHandle(h);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);
    }
    Ok(out)
}

fn download_verified_file(url: &str, dest: &Path, expected_size: u64, expected_sha256: &str) -> Result<(), String> {
    let session = http_session();
    if session.is_null() {
        return Err("WinHttpOpen".into());
    }
    let (conn, h) = open_get(session, url);
    if h.is_null() {
        unsafe { let _ = WinHttpCloseHandle(session); }
        return Err("WinHttpOpenRequest".into());
    }
    let hdrs = wide_local("User-Agent: VelozBrowser\r\n");
    let hdr_slice = &hdrs[..hdrs.len() - 1];
    let res = unsafe {
        WinHttpSendRequest(h, Some(hdr_slice), None, 0, 0, 0)
            .and_then(|_| WinHttpReceiveResponse(h, std::ptr::null_mut()))
    };
    if let Err(e) = res {
        unsafe { let _ = WinHttpCloseHandle(h); let _ = WinHttpCloseHandle(conn); let _ = WinHttpCloseHandle(session); }
        return Err(e.to_string());
    }
    let status = status_code(h);
    if !(200..300).contains(&status) {
        unsafe { let _ = WinHttpCloseHandle(h); let _ = WinHttpCloseHandle(conn); let _ = WinHttpCloseHandle(session); }
        return Err(format!("HTTP {status}"));
    }
    let mut f = fs::File::create(dest).map_err(|e| e.to_string())?;
    use std::io::Write;
    let mut write_err = None;
    unsafe {
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(h, &mut avail).is_err() || avail == 0 {
                break;
            }
            let mut buf = vec![0u8; avail.min(65536) as usize];
            let mut read = 0u32;
            if let Err(e) = WinHttpReadData(h, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read) {
                write_err = Some(e.to_string());
                break;
            }
            if read == 0 {
                break;
            }
            if let Err(e) = f.write_all(&buf[..read as usize]) {
                write_err = Some(e.to_string());
                break;
            }
        }
        let _ = WinHttpCloseHandle(h);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);
    }
    drop(f);
    if let Some(e) = write_err {
        let _ = fs::remove_file(dest);
        return Err(e);
    }
    let (actual_size, actual_hash) = crate::sha256::hash_file_hex(dest).map_err(|e| {
        let _ = fs::remove_file(dest);
        e
    })?;
    if actual_size != expected_size || !actual_hash.eq_ignore_ascii_case(expected_sha256) {
        let _ = fs::remove_file(dest);
        return Err(format!("integridade falhou ({actual_size}/{expected_size})"));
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

fn note_err(e: &str) {
    static LAST: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    if let Ok(mut g) = LAST.lock() {
        if g.as_deref() == Some(e) {
            return;
        }
        *g = Some(e.to_string());
    }
    crate::log_error(&format!("update: {e}"));
}

/// Roda em thread separada: checa release nova, baixa somente arquivos alterados,
/// verifica tamanho + SHA-256 e avisa a janela principal para salvar a sessao e reiniciar.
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
    let Some(manifest_asset) = assets.iter().find(|a| {
        a["name"].as_str().map(|n| n.eq_ignore_ascii_case("manifest.json")).unwrap_or(false)
    }) else {
        return;
    };
    let manifest_url = manifest_asset["browser_download_url"].as_str().unwrap_or("").to_string();
    if manifest_url.is_empty() {
        return;
    }
    let manifest_bytes = match get_bytes(&manifest_url, Some("User-Agent: VelozBrowser\r\n"), 512 * 1024) {
        Ok(b) => b,
        Err(e) => {
            note_err(&format!("manifest: {e}"));
            return;
        }
    };
    let Ok(manifest) = serde_json::from_slice::<Manifest>(&manifest_bytes) else {
        note_err("manifest.json invalido");
        return;
    };
    if manifest.files.is_empty() {
        return;
    }

    let Ok(current_exe) = std::env::current_exe() else { return };
    let Some(app_dir) = current_exe.parent().map(|p| p.to_path_buf()) else { return };
    let exe_name = if manifest.exe.is_empty() {
        current_exe.file_name().and_then(|n| n.to_str()).unwrap_or("velozbrowser.exe").to_string()
    } else {
        manifest.exe.clone()
    };

    let staging_dir = crate::store::data_dir().join("update_staging");
    let _ = fs::remove_dir_all(&staging_dir);
    if fs::create_dir_all(&staging_dir).is_err() {
        return;
    }

    let mut files_to_replace = Vec::new();
    for f in &manifest.files {
        let local_path = app_dir.join(&f.name);
        let up_to_date = match crate::sha256::hash_file_hex(&local_path) {
            Ok((sz, h)) => sz == f.size && h.eq_ignore_ascii_case(&f.sha256),
            Err(_) => false,
        };
        if up_to_date {
            continue;
        }
        let staged_path = staging_dir.join(&f.name);
        if let Some(parent) = staged_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(e) = download_verified_file(&f.url, &staged_path, f.size, &f.sha256) {
            let _ = fs::remove_dir_all(&staging_dir);
            note_err(&format!("download {}: {e}", f.name));
            return;
        }
        files_to_replace.push(f.name.clone());
    }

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

    if let Ok(mut g) = STAGED.lock() {
        *g = Some(StagedUpdate {
            staging_dir,
            app_dir,
            exe_name,
            files_to_replace,
        });
    }
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
        let _ = PostMessageW(
            Some(HWND(hwnd as *mut core::ffi::c_void)),
            crate::WM_VZ_UPDATE,
            windows::Win32::Foundation::WPARAM(0),
            windows::Win32::Foundation::LPARAM(0),
        );
    }
}

pub fn spawn_apply_and_restart(staged: StagedUpdate) {
    let pid = std::process::id();
    let script_path = crate::store::data_dir().join("apply_update.ps1");
    let mut lines = Vec::new();
    lines.push(format!("$pidToWait = {pid}"));
    lines.push("for ($i = 0; $i -lt 60; $i++) { if (-not (Get-Process -Id $pidToWait -ErrorAction SilentlyContinue)) { break }; Start-Sleep -Milliseconds 250 }".to_string());
    for name in &staged.files_to_replace {
        let src = staged.staging_dir.join(name);
        let dst = staged.app_dir.join(name);
        lines.push(format!(
            "Copy-Item -LiteralPath '{}' -Destination '{}' -Force",
            src.to_string_lossy().replace('\'', "''"),
            dst.to_string_lossy().replace('\'', "''")
        ));
    }
    lines.push(format!(
        "Remove-Item -LiteralPath '{}' -Recurse -Force -ErrorAction SilentlyContinue",
        staged.staging_dir.to_string_lossy().replace('\'', "''")
    ));
    let exe_full = staged.app_dir.join(&staged.exe_name);
    lines.push(format!(
        "Start-Process -FilePath '{}'",
        exe_full.to_string_lossy().replace('\'', "''")
    ));

    if fs::write(&script_path, lines.join("\r\n")).is_ok() {
        let _ = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
                &script_path.to_string_lossy(),
            ])
            .spawn();
    }
}
