//! Atualização automática delta bloqueante via manifesto direto da release.
//! 1. Consulta direta ao `manifest.json` da release mais nova, sem API do
//!    GitHub (a API tem limite de requisições e o 403 calado travava a
//!    atualização sem ninguém saber).
//! 2. Confere ao abrir (sem espera), a cada 30s e ao voltar para a janela.
//!    O manifesto é pequeno e o PC fica na energia: checagem leve.
//! 3. Achou versão nova: aviso bloqueante com notas numeradas e botão
//!    "Atualizar agora", sem botão Depois. Nada baixa nem reinicia sozinho
//!    no meio do uso.
//! 4. Só depois do clique baixa os arquivos novos/alterados, com até 3
//!    tentativas por arquivo, progresso real e conferência de tamanho +
//!    SHA-256 antes e depois da troca, com volta atrás se algo falhar.
//!    Abas, favoritos, histórico e configurações são preservados.

use serde::{Deserialize, Serialize};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

const MANIFEST_URL: &str =
    "https://github.com/diegovansavis/luabrowser/releases/latest/download/manifest.json";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Checagem leve e frequente: PC fica na energia, manifesto é pequeno.
pub const CHECK_INTERVAL_SECS: u64 = 30;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const REQUIRED_FILES: [&str; 2] = ["velozbrowser.exe", "WebView2Loader.dll"];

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
    pub notes: String,
    #[serde(default)]
    pub files: Vec<ManifestFile>,
}

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub version: String,
    pub notes: String,
    pub manifest: Manifest,
}

#[derive(Debug, Clone)]
pub struct StagedUpdate {
    pub staging_dir: PathBuf,
    pub app_dir: PathBuf,
    pub exe_name: String,
    /// (nome, sha256 esperado) de cada arquivo trocado, para conferir
    /// depois da cópia e voltar atrás se qualquer troca falhar.
    pub files_to_replace: Vec<(String, String)>,
}

static AVAILABLE: std::sync::Mutex<Option<UpdateInfo>> = std::sync::Mutex::new(None);
static STAGED: std::sync::Mutex<Option<StagedUpdate>> = std::sync::Mutex::new(None);
static LAST_ERR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static NOTIFIED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static LAST_CHECK: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
static PROGRESS: std::sync::Mutex<(u8, String)> = std::sync::Mutex::new((0, String::new()));
static LAST_ERROR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn get_available() -> Option<UpdateInfo> {
    AVAILABLE.lock().ok()?.clone()
}

pub fn take_staged() -> Option<StagedUpdate> {
    STAGED.lock().ok()?.take()
}

pub fn progress() -> (u8, String) {
    PROGRESS.lock().map(|g| g.clone()).unwrap_or((0, String::new()))
}

pub fn last_error() -> Option<String> {
    LAST_ERROR.lock().ok()?.clone()
}

pub fn set_last_error(e: Option<String>) {
    if let Ok(mut g) = LAST_ERROR.lock() {
        *g = e;
    }
}

fn set_progress(pct: u8, label: &str) {
    if let Ok(mut g) = PROGRESS.lock() {
        *g = (pct, label.to_string());
    }
}

fn wide_local(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn http_session() -> *mut core::ffi::c_void {
    unsafe {
        let ua = wide_local("Lua Browser");
        let s = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if !s.is_null() {
            let _ = WinHttpSetTimeouts(s, 7000, 7000, 30000, 30000);
            // o link "latest" redireciona para a release: seguir sempre
            let mut redir = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
            let _ = WinHttpSetOption(
                Some(s),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(std::slice::from_raw_parts(
                    (&mut redir as *mut u32).cast::<u8>(),
                    std::mem::size_of::<u32>(),
                )),
            );
        }
        s
    }
}

fn split_url(url: &str) -> (String, u16, String, bool) {
    let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        (false, url)
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let host = authority.split('@').next_back().unwrap_or(authority);
    let (host, port) = match host.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (
            h.to_string(),
            p.parse().unwrap_or(if secure { 443 } else { 80 }),
        ),
        _ => (host.to_string(), if secure { 443 } else { 80 }),
    };
    (host, port, path.to_string(), secure)
}

fn open_get(
    session: *mut core::ffi::c_void,
    url: &str,
) -> (*mut core::ffi::c_void, *mut core::ffi::c_void) {
    unsafe {
        let (host, port, path, secure) = split_url(url);
        let hw = wide_local(&host);
        let conn = WinHttpConnect(session, PCWSTR(hw.as_ptr()), port, 0);
        if conn.is_null() {
            return (std::ptr::null_mut(), std::ptr::null_mut());
        }
        let pw = wide_local(&path);
        let flags = if secure {
            WINHTTP_OPEN_REQUEST_FLAGS(WINHTTP_FLAG_SECURE.0 | WINHTTP_FLAG_REFRESH.0)
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(WINHTTP_FLAG_REFRESH.0)
        };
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

fn close3(
    h: *mut core::ffi::c_void,
    conn: *mut core::ffi::c_void,
    session: *mut core::ffi::c_void,
) {
    unsafe {
        let _ = WinHttpCloseHandle(h);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);
    }
}

pub struct HttpResponse {
    pub status: u32,
    pub location: Option<String>,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

fn query_header(h: *mut core::ffi::c_void, query: u32) -> Option<String> {
    unsafe {
        let mut buf = vec![0u16; 8192];
        let mut sz = (buf.len() * 2) as u32;
        WinHttpQueryHeaders(
            h,
            query,
            PCWSTR::null(),
            Some(buf.as_mut_ptr().cast()),
            &mut sz,
            std::ptr::null_mut(),
        )
        .ok()?;
        let len = (sz as usize / 2).min(buf.len());
        let text = String::from_utf16_lossy(&buf[..len]);
        let text = text.trim_end_matches('\0').trim().to_string();
        (!text.is_empty()).then_some(text)
    }
}

fn get_response(
    url: &str,
    extra_headers: Option<&str>,
    max: usize,
    follow_redirects: bool,
) -> Result<HttpResponse, String> {
    let session = http_session();
    if session.is_null() {
        return Err("WinHttpOpen".into());
    }
    let (conn, h) = open_get(session, url);
    if h.is_null() {
        unsafe {
            let _ = WinHttpCloseHandle(session);
        }
        return Err("WinHttpOpenRequest".into());
    }
    if !follow_redirects {
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        unsafe {
            let _ = WinHttpSetOption(
                Some(h),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(std::slice::from_raw_parts(
                    (&policy as *const u32).cast::<u8>(),
                    std::mem::size_of::<u32>(),
                )),
            );
        }
    }
    let hdrs = extra_headers.map(wide_local);
    let hdr_slice: Option<&[u16]> = hdrs.as_deref().map(|v| &v[..v.len() - 1]);
    let res = unsafe {
        WinHttpSendRequest(h, hdr_slice, None, 0, 0, 0)
            .and_then(|_| WinHttpReceiveResponse(h, std::ptr::null_mut()))
    };
    if let Err(e) = res {
        close3(h, conn, session);
        return Err(e.to_string());
    }
    let status = status_code(h);
    let location = query_header(h, WINHTTP_QUERY_LOCATION);
    let content_type = query_header(h, WINHTTP_QUERY_CONTENT_TYPE);
    if follow_redirects && !(200..300).contains(&status) {
        close3(h, conn, session);
        return Err(format!("HTTP {status}"));
    }
    let mut out = Vec::new();
    let mut read_err: Option<String> = None;
    unsafe {
        loop {
            let mut avail = 0u32;
            if let Err(e) = WinHttpQueryDataAvailable(h, &mut avail) {
                read_err = Some(e.to_string());
                break;
            }
            if avail == 0 {
                break;
            }
            let mut buf = vec![0u8; avail.min(65536) as usize];
            let mut read = 0u32;
            if let Err(e) =
                WinHttpReadData(h, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read)
            {
                read_err = Some(e.to_string());
                break;
            }
            if read == 0 {
                break;
            }
            out.extend_from_slice(&buf[..read as usize]);
            if out.len() > max {
                read_err = Some("resposta grande demais".into());
                break;
            }
        }
    }
    close3(h, conn, session);
    // leitura cortada no meio não vira resposta parcial aceita
    if let Some(e) = read_err {
        return Err(e);
    }
    Ok(HttpResponse { status, location, content_type, body: out })
}

fn get_bytes(url: &str, extra_headers: Option<&str>, max: usize) -> Result<Vec<u8>, String> {
    Ok(get_response(url, extra_headers, max, true)?.body)
}

/// GET sem seguir redirect: quem chama resolve `Location` contra a URL
/// atual e sabe a URL final (favicon declarado relativo, base href etc.).
pub fn http_get_response(url: &str, headers: &str, max: usize) -> Result<HttpResponse, String> {
    get_response(url, Some(headers), max, false)
}

fn download_verified_file(
    url: &str,
    dest: &Path,
    expected_size: u64,
    expected_sha256: &str,
    mut on_part: impl FnMut(u64),
) -> Result<(), String> {
    let session = http_session();
    if session.is_null() {
        return Err("WinHttpOpen".into());
    }
    let (conn, h) = open_get(session, url);
    if h.is_null() {
        unsafe {
            let _ = WinHttpCloseHandle(session);
        }
        return Err("WinHttpOpenRequest".into());
    }
    let hdrs = wide_local("User-Agent: Lua Browser\r\n");
    let hdr_slice = &hdrs[..hdrs.len() - 1];
    let res = unsafe {
        WinHttpSendRequest(h, Some(hdr_slice), None, 0, 0, 0)
            .and_then(|_| WinHttpReceiveResponse(h, std::ptr::null_mut()))
    };
    if let Err(e) = res {
        close3(h, conn, session);
        return Err(e.to_string());
    }
    let status = status_code(h);
    if !(200..300).contains(&status) {
        close3(h, conn, session);
        return Err(format!("HTTP {status}"));
    }
    // baixa para .part e só vira o arquivo final depois de conferir
    let part = dest.with_extension("part");
    let mut f = fs::File::create(&part).map_err(|e| e.to_string())?;
    use std::io::Write;
    let mut received: u64 = 0;
    let mut write_err: Option<String> = None;
    unsafe {
        loop {
            let mut avail = 0u32;
            if let Err(e) = WinHttpQueryDataAvailable(h, &mut avail) {
                write_err = Some(e.to_string());
                break;
            }
            if avail == 0 {
                break;
            }
            let mut buf = vec![0u8; avail.min(65536) as usize];
            let mut read = 0u32;
            if let Err(e) =
                WinHttpReadData(h, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read)
            {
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
            received += read as u64;
            on_part(received);
        }
    }
    close3(h, conn, session);
    drop(f);
    if let Some(e) = write_err {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    let (actual_size, actual_hash) = crate::sha256::hash_file_hex(&part).map_err(|e| {
        let _ = fs::remove_file(&part);
        e
    })?;
    if actual_size != expected_size || !actual_hash.eq_ignore_ascii_case(expected_sha256) {
        let _ = fs::remove_file(&part);
        return Err(format!("integridade falhou ({actual_size}/{expected_size})"));
    }
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(&part, dest).map_err(|e| format!("mover arquivo baixado: {e}"))?;
    Ok(())
}

/// GET simples reutilizável (adblock, sugestões etc). Devolve o corpo.
pub fn http_get(url: &str, max: usize) -> Result<Vec<u8>, String> {
    get_bytes(url, Some("User-Agent: Lua Browser\r\n"), max)
}


/// JSON autenticado da Conta Lua. Retorna (status, corpo) sem mascarar erro do servidor.
pub fn http_json(method:&str,url:&str,body:Option<&str>,token:Option<&str>)->Result<(u32,String),String>{
 let session=http_session();if session.is_null(){return Err("sem conexão".into());}
 let (host,port,path,secure)=split_url(url);let hw=wide_local(&host);
 let conn=unsafe{WinHttpConnect(session,PCWSTR(hw.as_ptr()),port,0)};
 if conn.is_null(){unsafe{let _=WinHttpCloseHandle(session);}return Err("sem conexão".into());}
 let pw=wide_local(&path);let mw=wide_local(method);
 let flags=if secure{WINHTTP_OPEN_REQUEST_FLAGS(WINHTTP_FLAG_SECURE.0|WINHTTP_FLAG_REFRESH.0)}else{WINHTTP_OPEN_REQUEST_FLAGS(WINHTTP_FLAG_REFRESH.0)};
 let h=unsafe{WinHttpOpenRequest(conn,PCWSTR(mw.as_ptr()),PCWSTR(pw.as_ptr()),PCWSTR::null(),PCWSTR::null(),std::ptr::null(),flags)};
 if h.is_null(){close3(h,conn,session);return Err("sem conexão".into());}
 let mut headers="Content-Type: application/json\r\nUser-Agent: Lua Browser\r\n".to_string();
 if let Some(t)=token{if !t.is_empty(){headers.push_str(&format!("Authorization: Bearer {t}\r\n"));}}
 let hdrs=wide_local(&headers);let hdr=&hdrs[..hdrs.len()-1];
 let payload=body.unwrap_or("").as_bytes();
 let res=unsafe{WinHttpSendRequest(h,Some(hdr),Some(payload.as_ptr() as *const core::ffi::c_void),payload.len() as u32,payload.len() as u32,0).and_then(|_|WinHttpReceiveResponse(h,std::ptr::null_mut()))};
 if let Err(e)=res{close3(h,conn,session);return Err(e.to_string());}
 let status=status_code(h);let mut out=Vec::new();let mut err=None;
 unsafe{loop{let mut avail=0u32;if let Err(e)=WinHttpQueryDataAvailable(h,&mut avail){err=Some(e.to_string());break;}if avail==0{break;}let mut buf=vec![0u8;avail.min(65536)as usize];let mut read=0u32;if let Err(e)=WinHttpReadData(h,buf.as_mut_ptr().cast(),buf.len()as u32,&mut read){err=Some(e.to_string());break;}if read==0{break;}out.extend_from_slice(&buf[..read as usize]);if out.len()>4_000_000{err=Some("resposta grande demais".into());break;}}}
 close3(h,conn,session);if let Some(e)=err{return Err(e);}
 Ok((status,String::from_utf8_lossy(&out).to_string()))
}

fn parse_version(tag: &str) -> Vec<u64> {
    tag.trim_start_matches(['v', 'V'])
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()
        .unwrap_or("")
        .split('.')
        .map(|p| p.parse::<u64>().unwrap_or(0))
        .collect()
}

pub fn is_newer(a: &str, b: &str) -> bool {
    let pa = parse_version(a);
    let pb = parse_version(b);
    for i in 0..pa.len().max(pb.len()) {
        let x = pa.get(i).copied().unwrap_or(0);
        let y = pb.get(i).copied().unwrap_or(0);
        if x != y {
            return x > y;
        }
    }
    false
}

/// Log só de erros: falha de verdade uma vez só, sem repetir a mesma.
/// Resposta esperada (404 sem release, 403/429 de limite) não entra.
fn note_err(e: &str) {
    if e == "HTTP 404" || e == "HTTP 403" || e == "HTTP 429" {
        return;
    }
    if let Ok(mut g) = LAST_ERR.lock() {
        if g.as_deref() == Some(e) {
            return;
        }
        *g = Some(e.to_string());
    }
    crate::log_error(&format!("update: {e}"));
}

fn manifest_url_no_cache() -> String {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{MANIFEST_URL}?check={stamp}")
}

/// Manifesto válido: só os arquivos esperados, com tamanho, SHA-256 e
/// endereço da release deste programa. Nome fora da lista não entra,
/// então nada escreve fora da pasta do programa.
fn validate_manifest(manifest: &Manifest) -> Result<(), String> {
    if manifest.files.len() != REQUIRED_FILES.len() {
        return Err("manifest.json com quantidade de arquivos inesperada".into());
    }
    for req in REQUIRED_FILES {
        let Some(f) = manifest
            .files
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(req))
        else {
            return Err(format!("manifest.json sem {req}"));
        };
        if f.size == 0
            || f.sha256.len() != 64
            || !f.sha256.chars().all(|c| c.is_ascii_hexdigit())
            || !(f
                .url
                .starts_with("https://github.com/diegovansavis/luabrowser/releases/download/")
                || f.url.starts_with(
                    "https://github.com/diegovansavis/velozbrowser/releases/download/",
                ))
        {
            return Err(format!("manifest.json inválido para {req}"));
        }
    }
    Ok(())
}

/// Dispara a checagem em thread separada (volta para a janela, reconectar).
/// Carência de 10s para focar/desfocar não virar enxurrada de pedidos.
pub fn spawn_check(hwnd_raw: isize) {
    {
        let mut last = match LAST_CHECK.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if let Some(t) = *last {
            if t.elapsed() < std::time::Duration::from_secs(10) {
                return;
            }
        }
        *last = Some(std::time::Instant::now());
    }
    std::thread::spawn(move || check_available(hwnd_raw));
}

/// Confere se há versão nova e avisa a janela principal para mostrar o
/// aviso bloqueante. Roda em thread separada; nunca baixa nem reinicia.
pub fn check_available(hwnd_raw: isize) {
    if let Ok(mut last) = LAST_CHECK.lock() {
        *last = Some(std::time::Instant::now());
    }
    let bytes = match get_bytes(
        &manifest_url_no_cache(),
        Some("User-Agent: Lua Browser\r\nCache-Control: no-cache\r\n"),
        512 * 1024,
    ) {
        Ok(b) => b,
        Err(e) => {
            note_err(&format!("manifest: {e}"));
            return;
        }
    };
    let clean = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    let manifest: Manifest = match serde_json::from_slice(clean) {
        Ok(m) => m,
        Err(_) => {
            note_err("manifest.json inválido");
            return;
        }
    };
    let version = parse_version(&manifest.version)
        .iter()
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(".");
    if version.is_empty() || !is_newer(&version, CURRENT_VERSION) {
        return;
    }
    if let Err(e) = validate_manifest(&manifest) {
        note_err(&e);
        return;
    }
    let notes = if manifest.notes.trim().is_empty() {
        // Manifesto gerado pela automação antiga não traz notas: busca as
        // notas numeradas da etiqueta exata da versão, sem API do GitHub.
        let notes_url = format!(
            "https://raw.githubusercontent.com/diegovansavis/luabrowser/v{version}/Installer/release-notes.md"
        );
        get_bytes(
            &notes_url,
            Some("User-Agent: Lua Browser\r\nCache-Control: no-cache\r\n"),
            64 * 1024,
        )
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| s.starts_with("1."))
        .unwrap_or_else(|| "1. Atualização obrigatória com melhorias e correções.".to_string())
    } else {
        manifest.notes.trim().to_string()
    };
    if let Ok(mut g) = AVAILABLE.lock() {
        *g = Some(UpdateInfo {
            version: version.clone(),
            notes,
            manifest,
        });
    }
    // avisa uma vez por versão: o aviso bloqueante já fica na tela,
    // repetir a cada 30s só empilharia janela
    if let Ok(mut g) = NOTIFIED.lock() {
        if g.as_deref() == Some(version.as_str()) {
            return;
        }
        *g = Some(version);
    }
    unsafe {
        let _ = PostMessageW(
            Some(HWND(hwnd_raw as *mut core::ffi::c_void)),
            crate::WM_VZ_UPDATE_AVAILABLE,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

/// Baixa somente os arquivos novos/alterados para a pasta staging, com
/// até 3 tentativas por arquivo, progresso real e conferência de
/// tamanho + SHA-256. Chamado só depois do clique em "Atualizar agora".
/// Download do usuário em andamento nunca é interrompido: espera terminar.
pub fn download_available(hwnd_raw: isize) -> Result<(), String> {
    let info = get_available().ok_or_else(|| "Nenhuma atualização pendente.".to_string())?;
    let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let app_dir = current_exe
        .parent()
        .ok_or_else(|| "Pasta do programa não encontrada.".to_string())?
        .to_path_buf();
    let exe_name = "velozbrowser.exe".to_string();

    let staging_dir = crate::store::data_dir().join("update_staging");
    let _ = fs::remove_dir_all(&staging_dir);
    fs::create_dir_all(&staging_dir).map_err(|e| e.to_string())?;

    let mut pending: Vec<ManifestFile> = Vec::new();
    let mut total_bytes: u64 = 0;
    for f in &info.manifest.files {
        let local_path = app_dir.join(&f.name);
        let up_to_date = match crate::sha256::hash_file_hex(&local_path) {
            Ok((sz, h)) => sz == f.size && h.eq_ignore_ascii_case(&f.sha256),
            Err(_) => false,
        };
        if !up_to_date {
            total_bytes += f.size;
            pending.push(f.clone());
        }
    }

    let post_progress = |pct: u8, label: &str| {
        set_progress(pct, label);
        unsafe {
            let _ = PostMessageW(
                Some(HWND(hwnd_raw as *mut core::ffi::c_void)),
                crate::WM_VZ_UPDATE_PROGRESS,
                WPARAM(0),
                LPARAM(0),
            );
        }
    };

    let mut done_before: u64 = 0;
    let mut files_to_replace: Vec<(String, String)> = Vec::new();
    for f in &pending {
        let staged_path = staging_dir.join(&f.name);
        let mut last_err = String::new();
        let mut ok = false;
        for attempt in 1..=3 {
            let base = done_before;
            let total = total_bytes.max(1);
            let name = f.name.clone();
            match download_verified_file(&f.url, &staged_path, f.size, &f.sha256, |part| {
                let pct = (((base + part) * 100) / total).min(99) as u8;
                post_progress(pct, &format!("Baixando {name}... {pct}%"));
            }) {
                Ok(()) => {
                    ok = true;
                    break;
                }
                Err(e) => last_err = e,
            }
            if attempt < 3 {
                std::thread::sleep(std::time::Duration::from_millis(800));
            }
        }
        if !ok {
            let _ = fs::remove_dir_all(&staging_dir);
            note_err(&format!("download {}: {last_err}", f.name));
            return Err(format!(
                "Não foi possível baixar {} ({last_err}). Confira a internet e tente de novo.",
                f.name
            ));
        }
        done_before += f.size;
        files_to_replace.push((f.name.clone(), f.sha256.clone()));
    }

    // nunca fechar no meio de um download do usuário
    while crate::store::dl_active_count() > 0 {
        post_progress(99, "Esperando o download em andamento terminar...");
        std::thread::sleep(std::time::Duration::from_secs(1));
    }

    post_progress(100, "Instalando...");
    if let Ok(mut g) = STAGED.lock() {
        *g = Some(StagedUpdate {
            staging_dir,
            app_dir,
            exe_name,
            files_to_replace,
        });
    }
    unsafe {
        let _ = PostMessageW(
            Some(HWND(hwnd_raw as *mut core::ffi::c_void)),
            crate::WM_VZ_UPDATE,
            WPARAM(0),
            LPARAM(0),
        );
    }
    Ok(())
}

/// Inicia a troca em script oculto (sem janela preta): espera o processo
/// sair, troca cada arquivo com novas tentativas, confere o SHA-256
/// depois de copiar e volta atrás se qualquer troca falhar, reabrindo
/// sempre o programa (novo se deu certo, antigo se voltou atrás).
pub fn spawn_apply_and_restart(staged: StagedUpdate) {
    let pid = std::process::id();
    let script_path = crate::store::data_dir().join("apply_update.ps1");
    let esc = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let mut lines: Vec<String> = Vec::new();
    lines.push("$ErrorActionPreference = 'Stop'".to_string());
    lines.push(format!("$pidToWait = {pid}"));
    lines.push(
        "for ($i = 0; $i -lt 120; $i++) { if (-not (Get-Process -Id $pidToWait -ErrorAction SilentlyContinue)) { break }; Start-Sleep -Milliseconds 250 }"
            .to_string(),
    );
    lines.push("$replaced = @()".to_string());
    lines.push("$failed = $false".to_string());
    lines.push("try {".to_string());
    for (name, sha) in &staged.files_to_replace {
        let src = staged.staging_dir.join(name);
        let dst = staged.app_dir.join(name);
        let tmp = staged.app_dir.join(format!("{name}.tmp-update"));
        let old = staged.app_dir.join(format!("{name}.old-update"));
        lines.push(format!(
            "  $src = '{}'; $dst = '{}'; $tmp = '{}'; $old = '{}'; $want = '{}'",
            esc(&src),
            esc(&dst),
            esc(&tmp),
            esc(&old),
            sha.to_lowercase()
        ));
        lines.push(
            "  $ok = $false; for ($i = 0; $i -lt 40 -and -not $ok; $i++) { try { Copy-Item -LiteralPath $src -Destination $tmp -Force -ErrorAction Stop; $ok = $true } catch { Start-Sleep -Milliseconds 250 } }; if (-not $ok) { throw \"copia $dst\" }"
                .to_string(),
        );
        lines.push(
            "  if ((Get-FileHash -LiteralPath $tmp -Algorithm SHA256).Hash.ToLower() -ne $want) { throw \"hash $tmp\" }"
                .to_string(),
        );
        lines.push(
            "  if (Test-Path -LiteralPath $old) { Remove-Item -LiteralPath $old -Force }"
                .to_string(),
        );
        lines.push(
            "  if (Test-Path -LiteralPath $dst) { Rename-Item -LiteralPath $dst -NewName ([IO.Path]::GetFileName($old)) -Force }"
                .to_string(),
        );
        lines.push(
            "  try { Rename-Item -LiteralPath $tmp -NewName ([IO.Path]::GetFileName($dst)) -Force } catch { if (Test-Path -LiteralPath $old) { Rename-Item -LiteralPath $old -NewName ([IO.Path]::GetFileName($dst)) -Force }; throw }"
                .to_string(),
        );
        lines.push(format!(
            "  if ((Get-FileHash -LiteralPath $dst -Algorithm SHA256).Hash.ToLower() -ne $want) {{ throw \"hash final $dst\" }}"
        ));
        lines.push(format!(
            "  $replaced += [pscustomobject]@{{ Dst = $dst; Old = $old }}"
        ));
    }
    lines.push("} catch {".to_string());
    lines.push("  $failed = $true".to_string());
    // volta atrás: restaura cada arquivo já trocado
    lines.push(
        "  foreach ($r in $replaced) { try { if (Test-Path -LiteralPath $r.Old) { if (Test-Path -LiteralPath $r.Dst) { Remove-Item -LiteralPath $r.Dst -Force }; Rename-Item -LiteralPath $r.Old -NewName ([IO.Path]::GetFileName($r.Dst)) -Force } } catch {} }"
            .to_string(),
    );
    lines.push("}".to_string());
    if !staged.files_to_replace.is_empty() {
        lines.push(
            "if (-not $failed) { foreach ($r in $replaced) { Remove-Item -LiteralPath $r.Old -Force -ErrorAction SilentlyContinue } }"
                .to_string(),
        );
    }
    lines.push(format!(
        "Remove-Item -LiteralPath '{}' -Recurse -Force -ErrorAction SilentlyContinue",
        esc(&staged.staging_dir)
    ));
    let exe_full = staged.app_dir.join(&staged.exe_name);
    // reabre no mesmo perfil em que a atualizacao foi clicada
    let profile = crate::store::current_profile_id();
    if profile == crate::store::PRINCIPAL_PROFILE {
        lines.push(format!("Start-Process -FilePath '{}'", esc(&exe_full)));
    } else {
        lines.push(format!("Start-Process -FilePath '{}' -ArgumentList '--perfil={}'", esc(&exe_full), profile));
    }

    if fs::write(&script_path, lines.join("\r\n")).is_ok() {
        let _ = std::process::Command::new("powershell.exe")
            .creation_flags(CREATE_NO_WINDOW)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifesto_direto_sem_api_do_github() {
        assert!(MANIFEST_URL.contains("/releases/latest/download/manifest.json"));
        assert!(!MANIFEST_URL.contains("api.github.com"));
        assert_eq!(CHECK_INTERVAL_SECS, 30);
    }

    #[test]
    fn versao_um_passo_acima_atualiza() {
        assert!(is_newer("1.4.1", "1.4.0"));
        assert!(!is_newer("1.4.0", "1.4.0"));
        assert!(!is_newer("1.4.0", "1.4.1"));
        assert!(is_newer("1.5.0", "1.4.9"));
    }

    #[test]
    fn manifesto_exige_os_dois_arquivos_da_release() {
        let ok: Manifest = serde_json::from_str(
            r#"{"version":"1.4.1","exe":"velozbrowser.exe","notes":"1. Teste","files":[
              {"name":"velozbrowser.exe","size":10,"sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","url":"https://github.com/diegovansavis/velozbrowser/releases/download/v1.4.1/velozbrowser.exe"},
              {"name":"WebView2Loader.dll","size":10,"sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","url":"https://github.com/diegovansavis/velozbrowser/releases/download/v1.4.1/WebView2Loader.dll"}]}"#,
        )
        .unwrap();
        assert!(validate_manifest(&ok).is_ok());
        assert_eq!(ok.notes, "1. Teste");

        let mut fora = ok.clone();
        fora.files[0].name = "../velozbrowser.exe".into();
        assert!(validate_manifest(&fora).is_err());

        let mut url_fora = ok.clone();
        url_fora.files[0].url = "https://example.invalid/velozbrowser.exe".into();
        assert!(validate_manifest(&url_fora).is_err());

        // manifesto antigo, sem notas, continua aceito na leitura
        let antigo: Manifest =
            serde_json::from_str(r#"{"version":"1.4.0","files":[]}"#).unwrap();
        assert!(antigo.notes.is_empty());
        assert!(validate_manifest(&antigo).is_err());
    }

    #[test]
    fn manifesto_sem_cache() {
        let fresh = manifest_url_no_cache();
        assert!(fresh.starts_with(MANIFEST_URL));
        assert!(fresh.contains("?check="));
    }
}
