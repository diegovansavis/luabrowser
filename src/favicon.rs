//! Favicon das abas: pede ao WebView2 (ICoreWebView2_15::GetFavicon),
//! guarda o PNG em cache por origem e converte para HBITMAP via WIC.
//! Sites sem icone caem no avatar de inicial desenhado pelo chrome.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::Mutex;

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{take_pwstr, GetFaviconCompletedHandler};
use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{IStream, STATFLAG_NONAME};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GHND};

struct Entry {
    png: Vec<u8>,
    bmp: Option<usize>, // HBITMAP guardado como usize (HBITMAP nao e Send)
}

static CACHE: Mutex<Option<HashMap<String, Entry>>> = Mutex::new(None);
static INFLIGHT: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Origens sem icone nesta sessao: sem isto, cada redesenho disparava
/// nova busca na rede e repintava a barra (tremida ao passar o mouse).
static MISSING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn cache() -> std::sync::MutexGuard<'static, Option<HashMap<String, Entry>>> {
    CACHE.lock().unwrap()
}

fn host_of(url: &str) -> String {
    let rest = url
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let host = rest.split('/').next().unwrap_or("");
    let host = host.split('@').next_back().unwrap_or(host);
    let host = host.split(':').next().unwrap_or(host);
    host.trim_start_matches("www.").to_lowercase()
}

/// Chave do cache: esquema + host, para nao misturar http/https.
fn full_origin(url: &str) -> String {
    let scheme = if url.starts_with("https://") { "https" } else { "http" };
    format!("{scheme}://{}", host_of(url))
}

/// Pede o favicon ao WebView2 se ainda nao temos (ou se `force`).
/// O evento FaviconChanged chama com force=true para pegar troca de icone.
pub fn request(wv: &ICoreWebView2, hwnd: HWND, force: bool) {
    let mut sup = PWSTR::null();
    let url = if unsafe { wv.Source(&mut sup) }.is_ok() { take_pwstr(sup) } else { return };
    if url.is_empty() || url.starts_with("data:") || url.starts_with("about:") || url.starts_with("chrome:") {
        return;
    }
    let key = full_origin(&url);
    {
        let c = cache();
        if !force && c.as_ref().map(|m| m.contains_key(&key)).unwrap_or(false) {
            return;
        }
    }
    {
        let mut g = INFLIGHT.lock().unwrap();
        let s = g.get_or_insert_with(HashSet::new);
        if !s.insert(key.clone()) {
            return; // ja tem um pedido voando para esta origem
        }
    }
    let Ok(wv15) = wv.cast::<ICoreWebView2_15>() else {
        if let Some(s) = INFLIGHT.lock().unwrap().as_mut() { s.remove(&key); }
        return;
    };
    let key2 = key.clone();
    let h = GetFaviconCompletedHandler::create(Box::new(move |res: windows::core::Result<()>, stream: Option<IStream>| {
        if let Some(s) = INFLIGHT.lock().unwrap().as_mut() { s.remove(&key2.clone()); }
        if res.is_ok() {
            if let Some(st) = stream {
                if let Some(png) = read_stream_all(&st) {
                    if !png.is_empty() && png.len() < (1 << 20) {
                        let mut g = cache();
                        let m = g.get_or_insert_with(HashMap::new);
                        if let Some(old) = m.get(&key2).and_then(|e| e.bmp) {
                            unsafe { let _ = DeleteObject(HBITMAP(old as *mut c_void).into()); }
                        }
                        save_disk(&key2, &png); m.insert(key2.clone(), Entry { png, bmp: None });
                        drop(g);
                        unsafe { let _ = InvalidateRect(Some(hwnd), None, true); }
                    }
                }
            }
        }
        Ok(())
    }));
    let _ = unsafe { wv15.GetFavicon(COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, &h) };
    std::mem::forget(h);
}

/// Le um IStream COM ate o fim (favicons sao pequenos).
fn read_stream_all(st: &IStream) -> Option<Vec<u8>> {
    unsafe {
        let mut stat = windows::Win32::System::Com::STATSTG::default();
        let _ = st.Stat(&mut stat, STATFLAG_NONAME);
        let mut out = Vec::with_capacity(stat.cbSize.min(1 << 20) as usize);
        let mut buf = [0u8; 8192];
        loop {
            let mut got = 0u32;
            if st.Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut got)).is_err() {
                return None;
            }
            if got == 0 { break; }
            out.extend_from_slice(&buf[..got as usize]);
            if out.len() > (1 << 20) { return None; }
        }
        Some(out)
    }
}

/// PNG guardado para a origem do url (para a pagina de nova guia).
fn disk_path(key: &str) -> std::path::PathBuf {
    // nome seguro por hash simples da origem (sem URL no nome do arquivo)
    let mut h: u64 = 1469598103934665603;
    for b in key.bytes() { h ^= b as u64; h = h.wrapping_mul(1099511628211); }
    crate::store::data_dir().join("favicons").join(format!("{h:016x}-v3.img"))
}
fn load_disk(key: &str) -> Option<Vec<u8>> {
    let bytes = std::fs::read(disk_path(key)).ok()?;
    if bytes.is_empty() || bytes.len() > (1 << 20) { return None; }
    let mut g = cache();
    g.get_or_insert_with(HashMap::new).insert(key.into(), Entry { png: bytes.clone(), bmp: None });
    Some(bytes)
}
fn save_disk(key: &str, bytes: &[u8]) {
    let path = disk_path(key);
    if let Some(parent) = path.parent() { let _ = std::fs::create_dir_all(parent); }
    let _ = std::fs::write(path, bytes);
}
/// Busca /favicon.ico do site em segundo plano (uma vez por origem),
/// guarda em cache local e repinta. Sem icone valido, fica a inicial.
pub fn prefetch(url: &str, hwnd: HWND) {
    if !(url.starts_with("https://") || url.starts_with("http://")) { return; }
    let key = full_origin(url);
    if cache().as_ref().map(|m| m.contains_key(&key)).unwrap_or(false) { return; }
    if MISSING.lock().unwrap().as_ref().map(|m| m.contains(&key)).unwrap_or(false) { return; }
    if load_disk(&key).is_some() { unsafe { let _ = InvalidateRect(Some(hwnd), None, false); } return; }
    {
        let mut g = INFLIGHT.lock().unwrap();
        let set = g.get_or_insert_with(HashSet::new);
        if !set.insert(key.clone()) { return; }
    }
    let hwnd_raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        let valid = |b: &Vec<u8>| !b.is_empty() && b.len() < (1 << 20)
            && (b.starts_with(&[0x89, b'P', b'N', b'G']) || b.starts_with(&[0, 0, 1, 0]) || b.starts_with(&[0xFF, 0xD8]) || b.starts_with(b"GIF"));
        // caminhos padrao, do maior/melhor para o classico
        let mut got = None;
        for path in ["/apple-touch-icon.png", "/apple-touch-icon-precomposed.png", "/apple-touch-icon-180x180.png", "/favicon.png", "/favicon-32x32.png", "/favicon-16x16.png", "/favicon.ico", "/assets/favicon.ico", "/static/favicon.ico", "/images/favicon.ico", "/img/favicon.ico"] {
            got = crate::update::http_get(&format!("{key}{path}"), 1 << 20).ok().filter(&valid);
            if got.is_some() { break; }
        }
        // variante com www. (host_of tira o www; alguns sites so servem la)
        if got.is_none() {
            let www_key = key.replacen("://", "://www.", 1);
            for path in ["/favicon.ico", "/favicon.png", "/apple-touch-icon.png"] {
                got = crate::update::http_get(&format!("{www_key}{path}"), 1 << 20).ok().filter(&valid);
                if got.is_some() { break; }
            }
        }
        // ainda nada: le a pagina inicial e procura <link rel="icon">
        if got.is_none() {
            if let Ok(html) = crate::update::http_get(&format!("{key}/"), 262_144) {
                if let Some(href) = icon_href(&String::from_utf8_lossy(&html)) {
                    let abs = if href.starts_with("http") { href } else if let Some(h) = href.strip_prefix("//") {
                        format!("{}://{h}", if key.starts_with("https") { "https" } else { "http" })
                    } else if href.starts_with('/') { format!("{key}{href}") } else { format!("{key}/{href}") };
                    got = crate::update::http_get(&abs, 1 << 20).ok().filter(&valid);
                }
            }
        }
        if got.is_none() {
            MISSING.lock().unwrap().get_or_insert_with(HashSet::new).insert(key.clone());
        }
        if let Some(bytes) = got {
            save_disk(&key, &bytes);
            let mut g = cache();
            g.get_or_insert_with(HashMap::new).insert(key.clone(), Entry { png: bytes, bmp: None });
            drop(g);
            unsafe { let _ = InvalidateRect(Some(HWND(hwnd_raw as *mut c_void)), None, false); }
        }
        if let Some(set) = INFLIGHT.lock().unwrap().as_mut() { set.remove(&key); }
    });
}

/// href do melhor <link rel="...icon..."> da pagina: prefere o maior
/// `sizes` declarado; ignora svg/mask-icon (nao desenha no GDI).
fn icon_href(html: &str) -> Option<String> {
    let low = html.to_lowercase();
    let mut from = 0;
    let mut best: Option<(i32, String)> = None;
    while let Some(i) = low[from..].find("<link") {
        let start = from + i;
        let end = low[start..].find('>').map(|e| start + e).unwrap_or(low.len());
        let tag = &low[start..end];
        if tag.contains("icon") && !tag.contains("mask-icon") {
            if let Some(h) = tag.find("href") {
                if html.is_char_boundary(start + h + 4) && html.is_char_boundary(end) {
                    let rest = &html[start + h + 4..end];
                    let rest = rest.trim_start_matches(|c| c == ' ' || c == '=');
                    if let Some(q) = rest.chars().next() {
                        if q == '"' || q == '\'' {
                            if let Some(e) = rest[1..].find(q) {
                                let href = &rest[1..1 + e];
                                let hl = href.to_lowercase();
                                if !href.is_empty() && !href.starts_with("data:") && !hl.ends_with(".svg") {
                                    // tamanho declarado: sizes="180x180"
                                    let mut score = 16;
                                    if let Some(sp) = tag.find("sizes") {
                                        let nums: Vec<i32> = tag[sp..].split(|c: char| !c.is_ascii_digit())
                                            .filter_map(|x| x.parse::<i32>().ok()).collect();
                                        if let Some(m) = nums.iter().max() { score = *m; }
                                    }
                                    if tag.contains("apple-touch-icon") { score = score.max(180); }
                                    if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                                        best = Some((score, href.to_string()));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        from = end;
    }
    best.map(|(_, h)| h)
}

pub fn png_for(url: &str) -> Option<Vec<u8>> {
    let key = full_origin(url);
    if let Some(b) = cache().as_ref().and_then(|m| m.get(&key)).map(|e| e.png.clone()) { return Some(b); }
    load_disk(&key)
}

/// HBITMAP do favicon, decodificado uma vez via WIC e guardado no cache.
pub fn bitmap_for(url: &str) -> Option<HBITMAP> {
    let key = full_origin(url);
    if !cache().as_ref().map(|m| m.contains_key(&key)).unwrap_or(false) { let _ = load_disk(&key); }
    let png = {
        let c = cache();
        let e = c.as_ref()?.get(&key)?;
        if let Some(b) = e.bmp { return Some(HBITMAP(b as *mut c_void)); }
        e.png.clone()
    };
    let bmp = unsafe { png_to_hbitmap(&png)? };
    let mut c = cache();
    if let Some(e) = c.as_mut().and_then(|m| m.get_mut(&key)) {
        e.bmp = Some(bmp.0 as usize);
    }
    Some(bmp)
}

/// Desenha o favicon (ou nada se nao houver) em (x,y) com `size` px.
/// Retorna true se desenhou — o chamador cai no avatar de inicial.
pub unsafe fn draw(hdc: HDC, url: &str, x: i32, y: i32, size: i32) -> bool {
    let Some(bmp) = bitmap_for(url) else { return false };
    let hdc_mem = CreateCompatibleDC(Some(hdc));
    if hdc_mem.is_invalid() { return false; }
    let old = SelectObject(hdc_mem, bmp.into());
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
    let mut bm = BITMAP::default();
    let _ = GetObjectW(bmp.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut BITMAP as *mut c_void));
    let sw = if bm.bmWidth > 0 { bm.bmWidth } else { size };
    let sh = if bm.bmHeight > 0 { bm.bmHeight } else { size };
    let _ = SetStretchBltMode(hdc, HALFTONE);
    let ok = AlphaBlend(hdc, x, y, size, size, hdc_mem, 0, 0, sw, sh, blend).as_bool();
    let _ = SelectObject(hdc_mem, old);
    let _ = DeleteDC(hdc_mem);
    ok
}

/// Copia os bytes do PNG para um HGLOBAL e devolve um IStream COM.
fn mem_stream(png: &[u8]) -> Option<IStream> {
    unsafe {
        let hg = GlobalAlloc(GHND, png.len().max(1)).ok()?;
        let p = GlobalLock(hg);
        if p.is_null() {
            let _ = windows::Win32::Foundation::GlobalFree(Some(hg));
            return None;
        }
        std::ptr::copy_nonoverlapping(png.as_ptr(), p as *mut u8, png.len());
        let _ = GlobalUnlock(hg);
        CreateStreamOnHGlobal(hg, true).ok()
    }
}

/// PNG -> HBITMAP via WIC (decoder PNG do Windows, sem dependencia).
unsafe fn png_to_hbitmap(png: &[u8]) -> Option<HBITMAP> {
    use windows::Win32::Graphics::Imaging::*;
    let st: IStream = mem_stream(png)?;
    let fac: IWICImagingFactory = windows::Win32::System::Com::CoCreateInstance(
        &CLSID_WICImagingFactory, None, windows::Win32::System::Com::CLSCTX_ALL,
    ).ok()?;
    let dec = fac
        .CreateDecoderFromStream(&st, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
        .ok()?;
    // ICO traz varios tamanhos: pega o melhor (>=32 menor possivel,
    // senao o maior) em vez do primeiro, que costuma ser 16 borrado.
    let count = dec.GetFrameCount().unwrap_or(1).max(1);
    let mut best: Option<(u32, u32, u32)> = None; // (indice, w, h)
    for i in 0..count {
        if let Ok(f) = dec.GetFrame(i) {
            let (mut fw, mut fh) = (0u32, 0u32);
            if f.GetSize(&mut fw, &mut fh).is_ok() && fw > 0 {
                let better = match best {
                    None => true,
                    Some((_, bw, _)) => {
                        if bw >= 32 && fw >= 32 { fw < bw } else { fw > bw }
                    }
                };
                if better { best = Some((i, fw, fh)); }
            }
        }
    }
    let (fi, mut w, mut h) = best?;
    let frame = dec.GetFrame(fi).ok()?;
    frame.GetSize(&mut w, &mut h).ok()?;
    if w == 0 || h == 0 || w > 512 || h > 512 { return None; }
    let conv = fac.CreateFormatConverter().ok()?;
    let src: IWICBitmapSource = frame.cast().ok()?;
    conv.Initialize(
        &src,
        &GUID_WICPixelFormat32bppPBGRA,
        WICBitmapDitherTypeNone,
        None,
        0.0,
        WICBitmapPaletteTypeCustom,
    ).ok()?;
    let stride = (w * 4) as usize;
    let mut px = vec![0u8; stride * h as usize];
    conv.CopyPixels(std::ptr::null(), stride as u32, &mut px).ok()?;

    // DIB section 32bpp top-down: linha 0 no topo, igual ao buffer WIC
    let screen = GetDC(None);
    if screen.is_invalid() { return None; }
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
    if bmp.is_invalid() || bits.is_null() { return None; }
    std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u8, px.len());
    Some(bmp)
}

/// Data URI PNG para embutir na pagina de nova guia.
pub fn data_uri_for(url: &str) -> Option<String> {
    let png = png_for(url)?;
    Some(format!("data:image/png;base64,{}", b64(&png)))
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
    #[test]
    fn icon_href_from_page() {
        assert_eq!(super::icon_href("<link rel=\"icon\" href=\"/img/fav.png\">").as_deref(), Some("/img/fav.png"));
        assert_eq!(super::icon_href("<link rel=\"stylesheet\" href=\"a.css\">"), None);
    }
}
