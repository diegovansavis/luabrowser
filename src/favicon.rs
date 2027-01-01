//! Favicon de abas e favoritos.
//!
//! A busca segue a ordem de um navegador de verdade, sem serviço de
//! terceiros (favorito não vaza para fora):
//! 1. página real do favorito, seguindo redirects e sabendo a URL final;
//! 2. `<link rel="icon|shortcut icon|apple-touch-icon|mask-icon">`,
//!    `<base href>` e ícones do manifesto web;
//! 3. caminhos padrão da origem (`/favicon.ico`, PNG, SVG, Apple);
//! 4. variante com/sem `www.`.
//! Aceita PNG, ICO, JPEG, GIF, WebP, BMP e SVG (SVG desenhado pelo
//! Direct2D do Windows). Sem ícone válido, ausência é temporária e a
//! interface cai no avatar de inicial.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{take_pwstr, GetFaviconCompletedHandler};
use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{IStream, STATFLAG_NONAME};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GHND};

const MAX_ICON: usize = 1 << 20;
const MAX_PAGE: usize = 1 << 20;
const MISSING_RETRY: Duration = Duration::from_secs(10 * 60);
const DECODE_RETRY: Duration = Duration::from_secs(30);
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 LuaBrowser/1.7.3";

struct Entry {
    bytes: Vec<u8>,
    bmp: Option<usize>, // HBITMAP guardado como usize (HBITMAP nao e Send)
}

static CACHE: Mutex<Option<HashMap<String, Entry>>> = Mutex::new(None);
static INFLIGHT: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Ausência temporária: sem isto cada redesenho disparava busca na rede
/// e repintava a barra (tremida). Depois do prazo tenta de novo sozinho.
static MISSING: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

fn cache() -> std::sync::MutexGuard<'static, Option<HashMap<String, Entry>>> {
    CACHE.lock().unwrap()
}

fn mark_missing(key: &str, retry: Duration) {
    MISSING
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(key.to_string(), Instant::now() + retry);
}

fn is_missing(key: &str) -> bool {
    let mut g = MISSING.lock().unwrap();
    let Some(map) = g.as_mut() else { return false };
    match map.get(key) {
        Some(until) if *until > Instant::now() => true,
        Some(_) => {
            map.remove(key);
            false
        }
        None => false,
    }
}

fn clear_missing(key: &str) {
    if let Some(map) = MISSING.lock().unwrap().as_mut() {
        map.remove(key);
    }
}

// ---------------------------------------------------------------- URL

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedUrl {
    scheme: String,
    host: String, // minúsculo, sem userinfo; IPv6 com colchetes
    port: Option<u16>,
    path: String, // sempre começa com /
    query: Option<String>,
}

impl ParsedUrl {
    fn origin(&self) -> String {
        match self.port {
            Some(p) if p != default_port(&self.scheme) => {
                format!("{}://{}:{}", self.scheme, self.host, p)
            }
            _ => format!("{}://{}", self.scheme, self.host),
        }
    }
    fn to_string(&self) -> String {
        let mut s = format!("{}{}", self.origin(), self.path);
        if let Some(q) = &self.query {
            s.push('?');
            s.push_str(q);
        }
        s
    }
}

fn default_port(scheme: &str) -> u16 {
    if scheme == "https" { 443 } else { 80 }
}

fn parse_url(url: &str) -> Option<ParsedUrl> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let rest = rest.split('#').next().unwrap_or(rest);
    let (authority, tail) = match rest.find(['/', '?']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    // userinfo nunca vai para a busca de ícone (não vaza credencial)
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    if authority.is_empty() {
        return None;
    }
    let (host, port) = if let Some(end) = authority.strip_prefix('[').and_then(|a| a.find(']')) {
        let host = &authority[..end + 2];
        let port = authority[end + 2..]
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok());
        (host.to_string(), port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) {
            (h.to_string(), p.parse::<u16>().ok())
        } else {
            (authority.to_string(), None)
        }
    } else {
        (authority.to_string(), None)
    };
    if host.is_empty() {
        return None;
    }
    let (path, query) = match tail.split_once('?') {
        Some((p, q)) => (p, Some(q.to_string())),
        None => (tail, None),
    };
    let path = if path.is_empty() { "/".to_string() } else { normalize_path(path) };
    Some(ParsedUrl {
        scheme,
        host: host.to_ascii_lowercase(),
        port,
        path,
        query,
    })
}

fn normalize_path(path: &str) -> String {
    let trailing = path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let mut out = format!("/{}", parts.join("/"));
    if trailing && !out.ends_with('/') {
        out.push('/');
    }
    out
}

fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&#38;", "&")
        .replace("&#x26;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

/// Resolve `href` contra `base` (URL final da página, já com redirects).
/// Devolve None para esquema que não é http/https/data.
fn resolve_url(base: &str, href: &str) -> Option<String> {
    let href = decode_entities(href.trim());
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("data:") {
        return Some(href);
    }
    if lower.starts_with("javascript:")
        || lower.starts_with("blob:")
        || lower.starts_with("about:")
        || lower.starts_with("chrome:")
        || lower.starts_with("file:")
    {
        return None;
    }
    let href = href.replace(' ', "%20");
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return parse_url(&href).map(|u| u.to_string());
    }
    let b = parse_url(base)?;
    if let Some(rest) = href.strip_prefix("//") {
        return parse_url(&format!("{}://{}", b.scheme, rest)).map(|u| u.to_string());
    }
    if let Some(q) = href.strip_prefix('?') {
        let mut u = b.clone();
        u.query = Some(q.split('#').next().unwrap_or(q).to_string());
        return Some(u.to_string());
    }
    let (href_path, href_query) = match href.split_once('?') {
        Some((p, q)) => (p, Some(q.split('#').next().unwrap_or(q).to_string())),
        None => (href.split('#').next().unwrap_or(&href), None),
    };
    let path = if let Some(abs) = href_path.strip_prefix('/') {
        normalize_path(&format!("/{abs}"))
    } else {
        // relativo: troca o último segmento do caminho da base
        let dir = match b.path.rfind('/') {
            Some(i) => &b.path[..=i],
            None => "/",
        };
        normalize_path(&format!("{dir}{href_path}"))
    };
    let mut u = b;
    u.path = path;
    u.query = href_query;
    Some(u.to_string())
}

fn origin_of(url: &str) -> Option<String> {
    parse_url(url).map(|u| u.origin())
}

/// Variante com/sem www. do mesmo endereço (só host comum, sem IP/local).
fn www_variant(url: &str) -> Option<String> {
    let mut u = parse_url(url)?;
    if u.host.starts_with('[')
        || u.host == "localhost"
        || u.host.chars().all(|c| c.is_ascii_digit() || c == '.')
        || !u.host.contains('.')
    {
        return None;
    }
    if let Some(rest) = u.host.strip_prefix("www.") {
        u.host = rest.to_string();
    } else {
        u.host = format!("www.{}", u.host);
    }
    Some(u.to_string())
}

// ------------------------------------------------------------- imagem

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImageKind {
    Png,
    Ico,
    Jpeg,
    Gif,
    WebP,
    Bmp,
    Svg,
}

fn image_kind(bytes: &[u8]) -> Option<ImageKind> {
    if bytes.is_empty() || bytes.len() > MAX_ICON {
        return None;
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(ImageKind::Png);
    }
    if bytes.starts_with(&[0, 0, 1, 0]) || bytes.starts_with(&[0, 0, 2, 0]) {
        return Some(ImageKind::Ico);
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(ImageKind::Jpeg);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageKind::Gif);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageKind::WebP);
    }
    if bytes.starts_with(b"BM") && bytes.len() > 26 {
        return Some(ImageKind::Bmp);
    }
    if is_svg(bytes) {
        return Some(ImageKind::Svg);
    }
    None
}

fn is_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else { return false };
    let mut t = text.trim_start_matches('\u{feff}').trim_start();
    // pula declaração XML, comentários e doctype antes do <svg>
    loop {
        if let Some(rest) = t.strip_prefix("<?") {
            let Some(end) = rest.find("?>") else { return false };
            t = rest[end + 2..].trim_start();
        } else if let Some(rest) = t.strip_prefix("<!--") {
            let Some(end) = rest.find("-->") else { return false };
            t = rest[end + 3..].trim_start();
        } else if t.len() >= 9 && t[..9].eq_ignore_ascii_case("<!doctype") {
            let Some(end) = t.find('>') else { return false };
            t = t[end + 1..].trim_start();
        } else {
            break;
        }
    }
    t.len() >= 4 && t[..4].eq_ignore_ascii_case("<svg")
}

fn mime_of(kind: ImageKind) -> &'static str {
    match kind {
        ImageKind::Png => "image/png",
        ImageKind::Ico => "image/x-icon",
        ImageKind::Jpeg => "image/jpeg",
        ImageKind::Gif => "image/gif",
        ImageKind::WebP => "image/webp",
        ImageKind::Bmp => "image/bmp",
        ImageKind::Svg => "image/svg+xml",
    }
}

/// Ícone declarado como data: URI (base64 ou texto percent-encoded).
fn decode_data_uri(uri: &str) -> Option<Vec<u8>> {
    let rest = uri.get(5..)?;
    let (meta, data) = rest.split_once(',')?;
    if meta.to_ascii_lowercase().contains(";base64") {
        b64_decode(data.trim())
    } else {
        percent_decode(data)
    }
    .filter(|b| image_kind(b).is_some())
}

fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

fn b64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        if chunk.len() < 2 {
            return None;
        }
        let mut n: u32 = 0;
        let mut pad = 0;
        for &c in chunk {
            n <<= 6;
            if c == b'=' {
                pad += 1;
            } else {
                n |= val(c)?;
            }
        }
        n <<= 6 * (4 - chunk.len());
        out.push((n >> 16) as u8);
        if chunk.len() > 2 && pad < 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 && pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

// ------------------------------------------------- HTML e manifesto

#[derive(Debug, Clone)]
struct Candidate {
    url: String,
    score: i32,
}

/// Atributos de uma tag, nomes em minúsculo, valores como escritos
/// (caminho é sensível a maiúscula: não baixar a caixa do href).
fn parse_attrs(tag: &str) -> Vec<(String, String)> {
    let bytes = tag.as_bytes();
    let mut i = 0;
    // pula "<nome"
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
        i += 1;
    }
    let mut out = Vec::new();
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = tag[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                value = tag[start..i].to_string();
                i = (i + 1).min(bytes.len());
            } else {
                let start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                value = tag[start..i].to_string();
            }
        }
        if !name.is_empty() {
            out.push((name, decode_entities(&value)));
        }
    }
    out
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
}

/// Tags `<link>`, `<base>` e `<meta>` do HTML, respeitando aspas.
fn head_tags(html: &str) -> Vec<(String, Vec<(String, String)>)> {
    let low = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while from < low.len() {
        let Some(rel) = low[from..].find('<') else { break };
        let start = from + rel;
        let rest = &low[start + 1..];
        let name_len = rest
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric())
            .count();
        let name = &rest[..name_len];
        if name == "body" {
            break;
        }
        // fim da tag fora de aspas
        let bytes = html.as_bytes();
        let mut i = start + 1 + name_len;
        let mut quote: Option<u8> = None;
        while i < bytes.len() {
            match quote {
                Some(q) if bytes[i] == q => quote = None,
                Some(_) => {}
                None if bytes[i] == b'"' || bytes[i] == b'\'' => quote = Some(bytes[i]),
                None if bytes[i] == b'>' => break,
                None => {}
            }
            i += 1;
        }
        if matches!(name, "link" | "base" | "meta") {
            out.push((name.to_string(), parse_attrs(&html[start..i.min(html.len())])));
        }
        from = (i + 1).min(low.len());
        if out.len() > 400 {
            break;
        }
    }
    out
}

fn size_score(sizes: Option<&str>, rel: &str, typ: Option<&str>) -> i32 {
    let mut best: Option<i32> = None;
    if let Some(s) = sizes {
        for tok in s.split_whitespace() {
            if tok.eq_ignore_ascii_case("any") {
                best = Some(best.unwrap_or(0).max(96));
            } else if let Some((w, _)) = tok.split_once(['x', 'X']) {
                if let Ok(w) = w.parse::<i32>() {
                    // ideal 32..192: nítido em 16px sem baixar imagem gigante
                    let score = if (32..=192).contains(&w) {
                        100 - (w - 64).abs() / 4
                    } else if w > 192 {
                        60
                    } else {
                        40 + w
                    };
                    best = Some(best.unwrap_or(0).max(score));
                }
            }
        }
    }
    let mut score = best.unwrap_or(64);
    if rel.contains("apple-touch-icon") {
        score = score.max(90);
    }
    if rel.contains("mask-icon") {
        score -= 50; // monocromático: só se não houver outro
    }
    if let Some(t) = typ {
        let t = t.to_ascii_lowercase();
        if t.contains("svg") {
            score = score.max(88);
        } else if t.contains("png") || t.contains("webp") {
            score += 4;
        }
    }
    score
}

/// Candidatos declarados na página + URL do manifesto, já resolvidos
/// contra a URL final e o `<base href>`.
fn declared_candidates(html: &str, final_url: &str) -> (Vec<Candidate>, Option<String>) {
    let tags = head_tags(html);
    let mut base = final_url.to_string();
    for (name, attrs) in &tags {
        if name == "base" {
            if let Some(href) = attr(attrs, "href") {
                if let Some(resolved) = resolve_url(final_url, href) {
                    base = resolved;
                }
                break;
            }
        }
    }
    let mut out: Vec<Candidate> = Vec::new();
    let mut manifest = None;
    for (name, attrs) in &tags {
        if name == "link" {
            let rel = attr(attrs, "rel").unwrap_or("").to_ascii_lowercase();
            let Some(href) = attr(attrs, "href") else { continue };
            if rel.split_whitespace().any(|t| t == "manifest") {
                manifest = resolve_url(&base, href);
                continue;
            }
            let is_icon = rel.contains("icon") || rel.contains("fluid-icon");
            if !is_icon {
                continue;
            }
            if let Some(url) = resolve_url(&base, href) {
                out.push(Candidate {
                    url,
                    score: size_score(attr(attrs, "sizes"), &rel, attr(attrs, "type")),
                });
            }
        } else if name == "meta" {
            let key = attr(attrs, "name")
                .or_else(|| attr(attrs, "property"))
                .unwrap_or("")
                .to_ascii_lowercase();
            if key == "msapplication-tileimage" {
                if let Some(content) = attr(attrs, "content") {
                    if let Some(url) = resolve_url(&base, content) {
                        out.push(Candidate { url, score: 55 });
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| b.score.cmp(&a.score));
    (out, manifest)
}

/// Ícones do manifesto web, resolvidos contra a URL final do manifesto.
fn manifest_candidates(json: &[u8], manifest_url: &str) -> Vec<Candidate> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let Some(icons) = value.get("icons").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for icon in icons {
        let Some(src) = icon.get("src").and_then(|v| v.as_str()) else { continue };
        let Some(url) = resolve_url(manifest_url, src) else { continue };
        let purpose = icon
            .get("purpose")
            .and_then(|v| v.as_str())
            .unwrap_or("any")
            .to_ascii_lowercase();
        let mut score = size_score(
            icon.get("sizes").and_then(|v| v.as_str()),
            "icon",
            icon.get("type").and_then(|v| v.as_str()),
        );
        if purpose.contains("maskable") && !purpose.contains("any") {
            score -= 15;
        }
        if purpose.contains("monochrome") && !purpose.contains("any") {
            score -= 40;
        }
        out.push(Candidate { url, score });
    }
    out.sort_by(|a, b| b.score.cmp(&a.score));
    out
}

// -------------------------------------------------------------- busca

struct Fetched {
    final_url: String,
    content_type: String,
    body: Vec<u8>,
}

/// GET seguindo redirects na mão, para saber a URL final. Não desce
/// de https para http e não manda credencial embutida na URL.
fn fetch_follow(url: &str, accept: &str, max: usize) -> Option<Fetched> {
    let mut current = parse_url(url)?.to_string();
    for _ in 0..8 {
        let headers = format!(
            "User-Agent: {UA}\r\nAccept: {accept}\r\nAccept-Language: pt-BR,pt;q=0.9,en;q=0.8\r\n"
        );
        let resp = crate::update::http_get_response(&current, &headers, max).ok()?;
        if matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
            let location = resp.location?;
            let next = resolve_url(&current, &location)?;
            if current.starts_with("https://") && next.starts_with("http://") {
                return None;
            }
            if next == current {
                return None;
            }
            current = next;
            continue;
        }
        if !(200..300).contains(&resp.status) {
            return None;
        }
        return Some(Fetched {
            final_url: current,
            content_type: resp.content_type.unwrap_or_default().to_ascii_lowercase(),
            body: resp.body,
        });
    }
    None
}

fn fetch_icon(url: &str) -> Option<Vec<u8>> {
    if url.to_ascii_lowercase().starts_with("data:") {
        return decode_data_uri(url).filter(|b| validate_image(b));
    }
    let fetched = fetch_follow(
        url,
        "image/avif,image/webp,image/png,image/svg+xml,image/*,*/*;q=0.8",
        MAX_ICON,
    )?;
    // página HTML devolvida no lugar do ícone não entra
    if fetched.content_type.contains("text/html") && !is_svg(&fetched.body) {
        return None;
    }
    if image_kind(&fetched.body).is_some() && validate_image(&fetched.body) {
        Some(fetched.body)
    } else {
        None
    }
}

/// Candidatos de uma página (declarados + manifesto), na ordem de preferência.
fn page_candidates(page_url: &str) -> Vec<Candidate> {
    let Some(page) = fetch_follow(page_url, "text/html,application/xhtml+xml,*/*;q=0.8", MAX_PAGE)
    else {
        return Vec::new();
    };
    if image_kind(&page.body).is_some() && validate_image(&page.body) {
        // favorito apontando direto para uma imagem
        return vec![Candidate { url: page.final_url, score: 200 }];
    }
    if !page.content_type.is_empty()
        && !page.content_type.contains("html")
        && !page.content_type.contains("xml")
        && !page.content_type.contains("text/plain")
    {
        return Vec::new();
    }
    let html = String::from_utf8_lossy(&page.body);
    let (mut candidates, manifest) = declared_candidates(&html, &page.final_url);
    if let Some(manifest_url) = manifest {
        if let Some(m) = fetch_follow(
            &manifest_url,
            "application/manifest+json,application/json,*/*;q=0.8",
            262_144,
        ) {
            candidates.extend(manifest_candidates(&m.body, &m.final_url));
            candidates.sort_by(|a, b| b.score.cmp(&a.score));
        }
    }
    candidates
}

fn well_known_candidates(origin: &str) -> Vec<Candidate> {
    [
        ("/favicon.ico", 70),
        ("/favicon.svg", 68),
        ("/favicon.png", 66),
        ("/apple-touch-icon.png", 64),
        ("/apple-touch-icon-precomposed.png", 62),
        ("/favicon-32x32.png", 60),
        ("/favicon-16x16.png", 50),
        ("/apple-touch-icon-180x180.png", 58),
        ("/assets/favicon.ico", 40),
        ("/static/favicon.ico", 40),
        ("/images/favicon.ico", 38),
        ("/img/favicon.ico", 38),
    ]
    .iter()
    .map(|(path, score)| Candidate {
        url: format!("{origin}{path}"),
        score: *score,
    })
    .collect()
}

/// Busca completa do ícone de um favorito/aba. Só fala com o próprio
/// site (e o CDN que ele mesmo declara), nunca serviço de terceiros.
fn find_icon(url: &str) -> Option<Vec<u8>> {
    let parsed = parse_url(url)?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut try_candidates = |candidates: Vec<Candidate>, seen: &mut HashSet<String>| {
        for c in candidates.into_iter().take(28) {
            if !seen.insert(c.url.clone()) {
                continue;
            }
            if let Some(bytes) = fetch_icon(&c.url) {
                return Some(bytes);
            }
        }
        None
    };

    // 1. página real do favorito (ícone pode ser do caminho, não da raiz)
    let mut pages = vec![parsed.to_string()];
    let root = format!("{}/", parsed.origin());
    if root != pages[0] {
        pages.push(root);
    }
    // http que falhar tenta https do mesmo endereço
    if parsed.scheme == "http" {
        let mut secure = parsed.clone();
        secure.scheme = "https".to_string();
        pages.push(secure.to_string());
    }
    for page in &pages {
        if let Some(bytes) = try_candidates(page_candidates(page), &mut seen) {
            return Some(bytes);
        }
    }
    // 2. caminhos padrão da origem
    if let Some(bytes) = try_candidates(well_known_candidates(&parsed.origin()), &mut seen) {
        return Some(bytes);
    }
    // 3. variante com/sem www.: página declarada e caminhos padrão
    if let Some(variant) = www_variant(&parsed.to_string()) {
        if let Some(bytes) = try_candidates(page_candidates(&variant), &mut seen) {
            return Some(bytes);
        }
        if let Some(origin) = origin_of(&variant) {
            if let Some(bytes) = try_candidates(well_known_candidates(&origin), &mut seen) {
                return Some(bytes);
            }
        }
    }
    None
}

// -------------------------------------------------------------- cache

fn disk_path(key: &str) -> std::path::PathBuf {
    // nome seguro por hash simples da origem (sem URL no nome do arquivo)
    let mut h: u64 = 1469598103934665603;
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    // v4: limpa o cache antigo, que guardava ícone genérico/borrado
    crate::store::data_dir()
        .join("favicons")
        .join(format!("{h:016x}-v4.img"))
}

fn load_disk(key: &str) -> Option<Vec<u8>> {
    let path = disk_path(key);
    let bytes = std::fs::read(&path).ok()?;
    if image_kind(&bytes).is_none() {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    let mut g = cache();
    g.get_or_insert_with(HashMap::new)
        .insert(key.into(), Entry { bytes: bytes.clone(), bmp: None });
    Some(bytes)
}

fn save_disk(key: &str, bytes: &[u8]) {
    let path = disk_path(key);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, bytes);
}

fn store_icon(key: &str, bytes: Vec<u8>, hwnd: HWND) {
    save_disk(key, &bytes);
    clear_missing(key);
    let mut g = cache();
    let m = g.get_or_insert_with(HashMap::new);
    if let Some(old) = m.get(key).and_then(|e| e.bmp) {
        unsafe {
            let _ = DeleteObject(HBITMAP(old as *mut c_void).into());
        }
    }
    m.insert(key.to_string(), Entry { bytes, bmp: None });
    drop(g);
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// Pede o favicon ao WebView2 se ainda nao temos (ou se `force`).
/// O evento FaviconChanged chama com force=true para pegar troca de icone.
pub fn request(wv: &ICoreWebView2, hwnd: HWND, force: bool) {
    let mut sup = PWSTR::null();
    let url = if unsafe { wv.Source(&mut sup) }.is_ok() {
        take_pwstr(sup)
    } else {
        return;
    };
    let Some(key) = origin_of(&url) else { return };
    if !force && cache().as_ref().map(|m| m.contains_key(&key)).unwrap_or(false) {
        return;
    }
    {
        let mut g = INFLIGHT.lock().unwrap();
        if !g.get_or_insert_with(HashSet::new).insert(key.clone()) {
            return;
        }
    }
    let Ok(wv15) = wv.cast::<ICoreWebView2_15>() else {
        if let Some(s) = INFLIGHT.lock().unwrap().as_mut() {
            s.remove(&key);
        }
        // sem GetFavicon, a busca própria resolve
        prefetch(&url, hwnd);
        return;
    };
    let key2 = key.clone();
    let url2 = url.clone();
    let h = GetFaviconCompletedHandler::create(Box::new(
        move |res: windows::core::Result<()>, stream: Option<IStream>| {
            if let Some(s) = INFLIGHT.lock().unwrap().as_mut() {
                s.remove(&key2);
            }
            let mut stored = false;
            if res.is_ok() {
                if let Some(st) = stream {
                    if let Some(bytes) = read_stream_all(&st) {
                        if image_kind(&bytes).is_some() && validate_image(&bytes) {
                            store_icon(&key2, bytes, hwnd);
                            stored = true;
                        }
                    }
                }
            }
            if !stored {
                // WebView2 sem ícone: busca completa no próprio site
                prefetch(&url2, hwnd);
            }
            Ok(())
        },
    ));
    let _ = unsafe { wv15.GetFavicon(COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, &h) };
    std::mem::forget(h);
}

fn read_stream_all(st: &IStream) -> Option<Vec<u8>> {
    unsafe {
        let mut stat = windows::Win32::System::Com::STATSTG::default();
        let _ = st.Stat(&mut stat, STATFLAG_NONAME);
        let mut out = Vec::with_capacity(stat.cbSize.min(MAX_ICON as u64) as usize);
        let mut buf = [0u8; 8192];
        loop {
            let mut got = 0u32;
            if st
                .Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut got))
                .is_err()
            {
                return None;
            }
            if got == 0 {
                break;
            }
            out.extend_from_slice(&buf[..got as usize]);
            if out.len() > MAX_ICON {
                return None;
            }
        }
        Some(out)
    }
}


/// Guarda ícone vindo de fora (importação do Chrome) no cache
/// persistente, sem duplicar favorito. Ícone inválido não entra.
pub fn seed_icon(url: &str, bytes: Vec<u8>) -> bool {
    let Some(key) = origin_of(url) else { return false };
    if image_kind(&bytes).is_none() || !validate_image(&bytes) {
        return false;
    }
    save_disk(&key, &bytes);
    clear_missing(&key);
    let mut g = cache();
    let m = g.get_or_insert_with(HashMap::new);
    if let Some(old) = m.get(&key).and_then(|e| e.bmp) {
        unsafe {
            let _ = DeleteObject(HBITMAP(old as *mut c_void).into());
        }
    }
    m.insert(key, Entry { bytes, bmp: None });
    true
}

/// Ícones já guardados pelo Chrome/Brave/Edge nos perfis, lidos uma
/// vez por abertura e só para origens que já são favorito aqui.
/// Resolve site fora do ar (ícone continua) e site que bloqueia a
/// busca própria (ex.: Netflix, que no Chrome mostra o N vermelho).
static CHROME_ICONS: Mutex<Option<HashMap<String, Vec<u8>>>> = Mutex::new(None);

fn chrome_icon_for(key: &str) -> Option<Vec<u8>> {
    let mut g = CHROME_ICONS.lock().unwrap();
    if g.is_none() {
        let wanted: HashSet<String> = crate::store::load_favorites()
            .iter()
            .filter_map(|f| origin_of(&f.url))
            .collect();
        let mut map: HashMap<String, Vec<u8>> = HashMap::new();
        if !wanted.is_empty() {
            for (page_url, bytes) in crate::store::chromium_favicons() {
                if let Some(origin) = origin_of(&page_url) {
                    if wanted.contains(&origin) {
                        map.entry(origin).or_insert(bytes);
                    }
                }
            }
        }
        *g = Some(map);
    }
    g.as_ref().and_then(|m| m.get(key).cloned())
}

/// Busca o ícone do favorito em segundo plano (uma vez por origem),
/// guarda em cache local e repinta. Sem ícone válido, fica a inicial
/// e tenta de novo depois do prazo de ausência temporária.
pub fn prefetch(url: &str, hwnd: HWND) {
    let Some(key) = origin_of(url) else { return };
    if cache().as_ref().map(|m| m.contains_key(&key)).unwrap_or(false) {
        return;
    }
    if load_disk(&key).is_some() {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        return;
    }
    if is_missing(&key) {
        return;
    }
    {
        let mut g = INFLIGHT.lock().unwrap();
        if !g.get_or_insert_with(HashSet::new).insert(key.clone()) {
            return;
        }
    }
    let url = url.to_string();
    let hwnd_raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        let hwnd = HWND(hwnd_raw as *mut c_void);
        // primeiro o ícone que o Chrome já tem guardado (site fora
        // do ar ou que bloqueia a busca); depois a busca no site
        let found = chrome_icon_for(&key)
            .filter(|b| image_kind(b).is_some() && validate_image(b))
            .or_else(|| find_icon(&url));
        match found {
            Some(bytes) => store_icon(&key, bytes, hwnd),
            None => mark_missing(&key, MISSING_RETRY),
        }
        if let Some(set) = INFLIGHT.lock().unwrap().as_mut() {
            set.remove(&key);
        }
    });
}

pub fn png_for(url: &str) -> Option<Vec<u8>> {
    let key = origin_of(url)?;
    if let Some(b) = cache()
        .as_ref()
        .and_then(|m| m.get(&key))
        .map(|e| e.bytes.clone())
    {
        return Some(b);
    }
    load_disk(&key)
}

/// HBITMAP do favicon, decodificado uma vez e guardado no cache.
/// Ícone que não decodifica sai do cache/disco para tentar de novo,
/// em vez de envenenar a barra para sempre.
pub fn bitmap_for(url: &str) -> Option<HBITMAP> {
    let key = origin_of(url)?;
    if !cache().as_ref().map(|m| m.contains_key(&key)).unwrap_or(false) {
        let _ = load_disk(&key);
    }
    let bytes = {
        let c = cache();
        let e = c.as_ref()?.get(&key)?;
        if let Some(b) = e.bmp {
            return Some(HBITMAP(b as *mut c_void));
        }
        e.bytes.clone()
    };
    let Some(bmp) = (unsafe { image_to_hbitmap(&bytes) }) else {
        let mut c = cache();
        if let Some(m) = c.as_mut() {
            m.remove(&key);
        }
        drop(c);
        let _ = std::fs::remove_file(disk_path(&key));
        mark_missing(&key, DECODE_RETRY);
        return None;
    };
    let mut c = cache();
    if let Some(e) = c.as_mut().and_then(|m| m.get_mut(&key)) {
        e.bmp = Some(bmp.0 as usize);
    }
    Some(bmp)
}

/// Foto do perfil do Lua: decodifica uma vez e guarda o bitmap,
/// relendo so se o arquivo mudar (tamanho/data).
pub unsafe fn draw_file(hdc: HDC, path: &std::path::Path, x: i32, y: i32, size: i32) -> bool {
    use std::sync::Mutex;
    static CACHE: Mutex<Option<(String, u64, usize)>> = Mutex::new(None);
    let meta = match std::fs::metadata(path) { Ok(m) => m, Err(_) => return false };
    let stamp = meta.len() ^ meta.modified().ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs()).unwrap_or(0);
    let key = path.to_string_lossy().into_owned();
    let bmp = {
        let mut c = CACHE.lock().unwrap();
        if let Some((k, s, b)) = c.as_ref() {
            if *k == key && *s == stamp { HBITMAP(*b as *mut c_void) } else {
                let _ = DeleteObject(HBITMAP(*b as *mut c_void).into());
                *c = None;
                match std::fs::read(path).ok().and_then(|bytes| image_to_hbitmap(&bytes)) {
                    Some(b) => { *c = Some((key, stamp, b.0 as usize)); b }
                    None => return false,
                }
            }
        } else {
            match std::fs::read(path).ok().and_then(|bytes| image_to_hbitmap(&bytes)) {
                Some(b) => { *c = Some((key, stamp, b.0 as usize)); b }
                None => return false,
            }
        }
    };
    draw_bitmap(hdc, bmp, x, y, size)
}

unsafe fn draw_bitmap(hdc: HDC, bmp: HBITMAP, x: i32, y: i32, size: i32) -> bool {
    let hdc_mem = CreateCompatibleDC(Some(hdc));
    if hdc_mem.is_invalid() {
        return false;
    }
    let old = SelectObject(hdc_mem, bmp.into());
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let mut bm = BITMAP::default();
    let _ = GetObjectW(
        bmp.into(),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut BITMAP as *mut c_void),
    );
    let sw = if bm.bmWidth > 0 { bm.bmWidth } else { size };
    let sh = if bm.bmHeight > 0 { bm.bmHeight } else { size };
    let _ = SetStretchBltMode(hdc, HALFTONE);
    let ok = AlphaBlend(hdc, x, y, size, size, hdc_mem, 0, 0, sw, sh, blend).as_bool();
    let _ = SelectObject(hdc_mem, old);
    let _ = DeleteDC(hdc_mem);
    ok
}

/// Desenha o favicon (ou nada se nao houver) em (x,y) com `size` px.
/// Retorna true se desenhou — o chamador cai no avatar de inicial.
pub unsafe fn draw(hdc: HDC, url: &str, x: i32, y: i32, size: i32) -> bool {
    let Some(bmp) = bitmap_for(url) else { return false };
    draw_bitmap(hdc, bmp, x, y, size)
}

// ----------------------------------------------------------- desenho

fn mem_stream(bytes: &[u8]) -> Option<IStream> {
    unsafe {
        let hg = GlobalAlloc(GHND, bytes.len().max(1)).ok()?;
        let p = GlobalLock(hg);
        if p.is_null() {
            let _ = windows::Win32::Foundation::GlobalFree(Some(hg));
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
        let _ = GlobalUnlock(hg);
        CreateStreamOnHGlobal(hg, true).ok()
    }
}

/// Confere se a imagem decodifica de verdade antes de guardar no cache.
fn validate_image(bytes: &[u8]) -> bool {
    if image_kind(bytes).is_none() {
        return false;
    }
    // COM nesta thread (busca roda em segundo plano)
    let hr = unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        )
    };
    let ok = unsafe {
        match image_to_hbitmap(bytes) {
            Some(bmp) => {
                let _ = DeleteObject(bmp.into());
                true
            }
            None => false,
        }
    };
    if hr.is_ok() {
        unsafe { windows::Win32::System::Com::CoUninitialize() };
    }
    ok
}


unsafe fn image_to_hbitmap(bytes: &[u8]) -> Option<HBITMAP> {
    match image_kind(bytes)? {
        ImageKind::Svg => svg_to_hbitmap(bytes),
        _ => raster_to_hbitmap(bytes),
    }
}

/// Raster (PNG/ICO/JPEG/GIF/WebP/BMP) -> HBITMAP via WIC do Windows.
unsafe fn raster_to_hbitmap(bytes: &[u8]) -> Option<HBITMAP> {
    use windows::Win32::Graphics::Imaging::*;
    let st: IStream = mem_stream(bytes)?;
    let fac: IWICImagingFactory = windows::Win32::System::Com::CoCreateInstance(
        &CLSID_WICImagingFactory,
        None,
        windows::Win32::System::Com::CLSCTX_ALL,
    )
    .ok()?;
    let dec = fac
        .CreateDecoderFromStream(&st, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
        .ok()?;
    // ICO traz vários tamanhos: pega o melhor (>=32 menor possível,
    // senão o maior) em vez do primeiro, que costuma ser 16 borrado.
    let count = dec.GetFrameCount().unwrap_or(1).max(1);
    let mut best: Option<(u32, u32, u32)> = None;
    for i in 0..count {
        if let Ok(f) = dec.GetFrame(i) {
            let (mut fw, mut fh) = (0u32, 0u32);
            if f.GetSize(&mut fw, &mut fh).is_ok() && fw > 0 && fh > 0 {
                let better = match best {
                    None => true,
                    Some((_, bw, _)) => {
                        if bw >= 32 && fw >= 32 {
                            fw < bw
                        } else {
                            fw > bw
                        }
                    }
                };
                if better {
                    best = Some((i, fw, fh));
                }
            }
        }
    }
    let (fi, w, h) = best?;
    if w > 1024 || h > 1024 {
        return None;
    }
    let frame = dec.GetFrame(fi).ok()?;
    let conv = fac.CreateFormatConverter().ok()?;
    let src: IWICBitmapSource = frame.cast().ok()?;
    conv.Initialize(
        &src,
        &GUID_WICPixelFormat32bppPBGRA,
        WICBitmapDitherTypeNone,
        None,
        0.0,
        WICBitmapPaletteTypeCustom,
    )
    .ok()?;
    let stride = (w * 4) as usize;
    let mut px = vec![0u8; stride * h as usize];
    conv.CopyPixels(std::ptr::null(), stride as u32, &mut px).ok()?;
    pixels_to_hbitmap(&px, w, h)
}

unsafe fn pixels_to_hbitmap(px: &[u8], w: u32, h: u32) -> Option<HBITMAP> {
    let screen = GetDC(None);
    if screen.is_invalid() {
        return None;
    }
    let mut bi = BITMAPINFO::default();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w as i32;
    bi.bmiHeader.biHeight = -(h as i32);
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB.0;
    let mut bits: *mut c_void = std::ptr::null_mut();
    let bmp = CreateDIBSection(Some(screen), &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    let _ = ReleaseDC(None, screen);
    if bmp.is_invalid() || bits.is_null() {
        return None;
    }
    std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
    Some(bmp)
}

/// SVG -> HBITMAP 64x64 pelo Direct2D do Windows, sem biblioteca externa.
unsafe fn svg_to_hbitmap(bytes: &[u8]) -> Option<HBITMAP> {
    use windows::Win32::Graphics::Direct2D::Common::*;
    use windows::Win32::Graphics::Direct2D::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::Win32::Graphics::Imaging::*;

    let text = std::str::from_utf8(bytes).ok()?;
    let low = text.to_ascii_lowercase();
    // SVG de ícone não precisa de script nem HTML embutido
    if low.contains("<script") || low.contains("<foreignobject") {
        return None;
    }
    // mask-icon usa currentColor: no tema escuro, desenha claro
    let cleaned = text
        .replace("currentColor", "#E8E8E8")
        .replace("currentcolor", "#E8E8E8");
    let stream = mem_stream(cleaned.as_bytes())?;

    let fac: IWICImagingFactory = windows::Win32::System::Com::CoCreateInstance(
        &CLSID_WICImagingFactory,
        None,
        windows::Win32::System::Com::CLSCTX_ALL,
    )
    .ok()?;
    let size = 64u32;
    let wic_bmp = fac
        .CreateBitmap(
            size,
            size,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapCacheOnLoad,
        )
        .ok()?;
    let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
    let props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    };
    let target = d2d.CreateWicBitmapRenderTarget(&wic_bmp, &props).ok()?;
    let ctx: ID2D1DeviceContext5 = target.cast().ok()?;
    let doc = ctx
        .CreateSvgDocument(
            &stream,
            D2D_SIZE_F {
                width: size as f32,
                height: size as f32,
            },
        )
        .ok()?;
    ctx.BeginDraw();
    let clear = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    ctx.Clear(Some(&clear));
    ctx.DrawSvgDocument(&doc);
    ctx.EndDraw(None, None).ok()?;

    let src: IWICBitmapSource = wic_bmp.cast().ok()?;
    let stride = (size * 4) as usize;
    let mut px = vec![0u8; stride * size as usize];
    src.CopyPixels(std::ptr::null(), stride as u32, &mut px).ok()?;
    // SVG vazio/transparente não vira ícone invisível na barra
    if px.chunks(4).all(|p| p[3] == 0) {
        return None;
    }
    pixels_to_hbitmap(&px, size, size)
}

/// Data URI com o tipo certo, para embutir na página de nova guia.
pub fn data_uri_for(url: &str) -> Option<String> {
    let bytes = png_for(url)?;
    let kind = image_kind(&bytes)?;
    Some(format!("data:{};base64,{}", mime_of(kind), b64(&bytes)))
}

fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
    for c in data.chunks(3) {
        let b0 = c[0] as u32;
        let b1 = *c.get(1).unwrap_or(&0) as u32;
        let b2 = *c.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_relative_base_and_case() {
        assert_eq!(
            resolve_url("https://ex.com/app/pagina.html", "../Icons/Fav.PNG?v=2").as_deref(),
            Some("https://ex.com/Icons/Fav.PNG?v=2")
        );
        assert_eq!(
            resolve_url("https://ex.com/app/", "//cdn.ex.com/i.svg").as_deref(),
            Some("https://cdn.ex.com/i.svg")
        );
        assert_eq!(
            resolve_url("https://ex.com/a/b", "?x=1&amp;y=2").as_deref(),
            Some("https://ex.com/a/b?x=1&y=2")
        );
        assert_eq!(resolve_url("https://ex.com/", "javascript:alert(1)"), None);
        assert_eq!(
            origin_of("https://user:pass@www.ex.com:8443/a").as_deref(),
            Some("https://www.ex.com:8443")
        );
        assert_eq!(
            www_variant("https://www.ex.com/a").as_deref(),
            Some("https://ex.com/a")
        );
        assert_eq!(
            www_variant("https://ex.com/a").as_deref(),
            Some("https://www.ex.com/a")
        );
    }

    #[test]
    fn declared_icons_base_manifest_and_mask() {
        let html = r##"<html><head>
            <base href="/static/">
            <link rel="stylesheet" href="a.css">
            <link rel=icon href=icons/Fav16.png sizes="16x16">
            <link rel="shortcut icon" href="/favicon.ico">
            <link rel="apple-touch-icon" sizes="180x180" href="apple.png">
            <link rel="mask-icon" href="mask.svg" color="#000000">
            <link rel="manifest" href="manifest.webmanifest">
            <meta name="msapplication-TileImage" content="tile.png">
        </head><body></body></html>"##;
        let (cands, manifest) = declared_candidates(html, "https://ex.com/app/page");
        let urls: Vec<&str> = cands.iter().map(|c| c.url.as_str()).collect();
        assert!(urls.contains(&"https://ex.com/static/icons/Fav16.png"));
        assert!(urls.contains(&"https://ex.com/favicon.ico"));
        assert!(urls.contains(&"https://ex.com/static/apple.png"));
        assert!(urls.contains(&"https://ex.com/static/mask.svg"));
        assert!(urls.contains(&"https://ex.com/static/tile.png"));
        // apple 180 vem antes do mask monocromático
        assert_eq!(cands[0].url, "https://ex.com/static/apple.png");
        assert_eq!(
            manifest.as_deref(),
            Some("https://ex.com/static/manifest.webmanifest")
        );
    }

    #[test]
    fn manifest_icons_resolve_against_manifest() {
        let json = br#"{"icons":[
            {"src":"icons/icon-192.png","sizes":"192x192","type":"image/png","purpose":"any"},
            {"src":"/mask.png","sizes":"512x512","purpose":"maskable"},
            {"src":"mono.svg","sizes":"any","purpose":"monochrome"}
        ]}"#;
        let cands = manifest_candidates(json, "https://ex.com/app/manifest.json");
        assert_eq!(cands.len(), 3);
        assert_eq!(cands[0].url, "https://ex.com/app/icons/icon-192.png");
        assert!(cands.iter().any(|c| c.url == "https://ex.com/mask.png"));
    }

    #[test]
    fn image_signatures_and_data_uri() {
        assert_eq!(image_kind(b"\x89PNG\r\n\x1a\nxx"), Some(ImageKind::Png));
        assert_eq!(image_kind(&[0, 0, 1, 0, 1]), Some(ImageKind::Ico));
        assert_eq!(image_kind(&[0xFF, 0xD8, 0xFF, 0]), Some(ImageKind::Jpeg));
        assert_eq!(image_kind(b"GIF89a...."), Some(ImageKind::Gif));
        assert_eq!(image_kind(b"RIFF\x00\x00\x00\x00WEBP"), Some(ImageKind::WebP));
        assert_eq!(
            image_kind(b"<?xml version=\"1.0\"?><svg viewBox=\"0 0 1 1\"></svg>"),
            Some(ImageKind::Svg)
        );
        assert_eq!(image_kind(b"<html>erro</html>"), None);
        let svg = decode_data_uri("data:image/svg+xml,%3Csvg%20viewBox%3D%220%200%201%201%22%3E%3C/svg%3E")
            .unwrap();
        assert_eq!(image_kind(&svg), Some(ImageKind::Svg));
        assert!(decode_data_uri("data:image/png;base64,iVBORw0KGgo=").is_some());
    }
}
