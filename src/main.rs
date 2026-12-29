//! VelozBrowser - navegador leve baseado em WebView2 (Chromium da Microsoft).
//! Janela e chrome desenhados com Win32/GDI; cada aba e um controller WebView2.
#![windows_subsystem = "windows"]

mod store;
mod tab;
mod update;
mod log;
mod adblock;

use tab::Browser;
use webview2_com::ClearBrowsingDataCompletedHandler;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_DOM_STORAGE, COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE,
    COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE, COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES,
    COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE, COREWEBVIEW2_BROWSING_DATA_KINDS_FILE_SYSTEMS,
    COREWEBVIEW2_BROWSING_DATA_KINDS_INDEXED_DB, ICoreWebView2_13, ICoreWebView2Profile2,
};
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_VZ_OPEN_TAB: u32 = WM_APP + 1;
pub const WM_VZ_CLOSE_TAB: u32 = WM_APP + 2;
pub const WM_VZ_NAVIGATE: u32 = WM_APP + 3;
pub const WM_VZ_HOTKEY: u32 = WM_APP + 4;
pub const WM_VZ_FINDRESULT: u32 = WM_APP + 5;
pub const WM_VZ_HIDE_SUG: u32 = WM_APP + 6;

const TAB_H: i32 = 36;
const TOOL_H: i32 = 46;
const FAV_H: i32 = 30;
const MIN_W: i32 = 860;
const MIN_H: i32 = 540;
const ID_EDIT: i32 = 100;
const ID_LIST: i32 = 50;
const ID_SUG: i32 = 60;
const ID_FINDEDIT: i32 = 70;
const ID_FINDPREV: i32 = 71;
const ID_FINDNEXT: i32 = 72;
const ID_FINDCLOSE: i32 = 73;
const ID_FINDCOUNT: i32 = 74;

// COLORREF (0x00BBGGRR)
const CLR_CHROME: COLORREF = COLORREF(0x00EDF0F4);
const CLR_TAB: COLORREF = COLORREF(0x00DFE4EA);
const CLR_TAB_ACT: COLORREF = COLORREF(0x00FFFFFF);
const CLR_TEXT: COLORREF = COLORREF(0x001B2430);
const CLR_TEXT_DIM: COLORREF = COLORREF(0x00666F7D);
const CLR_ACCENT: COLORREF = COLORREF(0x002E6BE6);
const CLR_BTN_HOVER: COLORREF = COLORREF(0x00D3DAE2);
const CLR_FAV: COLORREF = COLORREF(0x00F6F8FA);
const CLR_CLOSE: COLORREF = COLORREF(0x00D64545);

// tema escuro
const CLR_CHROME_D: COLORREF = COLORREF(0x001E2126);
const CLR_TAB_D: COLORREF = COLORREF(0x002A2F36);
const CLR_TAB_ACT_D: COLORREF = COLORREF(0x00343A42);
const CLR_TEXT_D: COLORREF = COLORREF(0xFFE6E8EB);
const CLR_TEXT_DIM_D: COLORREF = COLORREF(0xFF9AA0A8);
const CLR_FAV_D: COLORREF = COLORREF(0x002A2F36);

/// Paleta conforme o tema escolhido (0=sistema,1=claro,2=escuro).
pub fn theme_dark() -> bool {
    let t = store::load_settings().theme;
    if t == 2 { return true; }
    if t == 1 { return false; }
    // 0 = segue o Windows
    unsafe {
        use windows::Win32::Graphics::Gdi::{GetSysColor, COLOR_WINDOW};
        let c = GetSysColor(COLOR_WINDOW);
        // COLORREF 0x00BBGGRR: luminosidade aproximada
        let r = (c & 0xFF) as i32;
        let g = ((c >> 8) & 0xFF) as i32;
        let b = ((c >> 16) & 0xFF) as i32;
        (r + g + b) / 3 < 128
    }
}

pub struct Pal {
    pub chrome: COLORREF,
    pub tab: COLORREF,
    pub tab_act: COLORREF,
    pub text: COLORREF,
    pub text_dim: COLORREF,
    pub fav: COLORREF,
    pub accent: COLORREF,
}

pub fn palette() -> Pal {
    if theme_dark() {
        Pal { chrome: CLR_CHROME_D, tab: CLR_TAB_D, tab_act: CLR_TAB_ACT_D, text: CLR_TEXT_D, text_dim: CLR_TEXT_DIM_D, fav: CLR_FAV_D, accent: COLORREF(0x004C8DFF) }
    } else {
        Pal { chrome: CLR_CHROME, tab: CLR_TAB, tab_act: CLR_TAB_ACT, text: CLR_TEXT, text_dim: CLR_TEXT_DIM, fav: CLR_FAV, accent: CLR_ACCENT }
    }
}

// ---------------------------------------------------------------- util

pub fn log_error(msg: &str) {
    crate::log::error(msg);
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Envia uma string UTF-16 alocada para a janela principal via mensagem custom.
fn post_string(hwnd: HWND, msg: u32, s: String) {
    let v: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    let p = Box::into_raw(v.into_boxed_slice()) as *mut u16;
    unsafe {
        let _ = PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(p as isize));
    }
}

fn take_posted_string(lp: LPARAM) -> String {
    unsafe {
        let p = lp.0 as *mut u16;
        let mut n = 0usize;
        while *p.add(n) != 0 { n += 1; }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
        let _ = Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, n + 1));
        s
    }
}

pub fn post_open_tab(hwnd: HWND, url: &str, private: bool) {
    let s = format!("{}\u{1}{}", if private { "1" } else { "0" }, url);
    post_string(hwnd, WM_VZ_OPEN_TAB, s);
}

pub fn post_close_tab(hwnd: HWND, id: usize) {
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_VZ_CLOSE_TAB, WPARAM(id), LPARAM(0));
    }
}

pub fn get_browser_hwnd() -> HWND {
    unsafe { GetForegroundWindow() }
}

// ---------------------------------------------------------------- layout

pub struct Layout {
    pub tabs: Vec<(RECT, usize)>, // rect + indice da aba
    pub btns: Vec<(RECT, u8)>,    // codigo do botao da toolbar/tabstrip
    pub favs: Vec<(RECT, usize)>, // rect + indice do favorito
    pub edit: RECT,
    pub chrome_h: i32,
    pub content: RECT,
}

pub fn content_rect(hwnd: HWND) -> RECT {
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let top = match browser_ptr(hwnd) {
            Some(p) => compute_layout(hwnd, &*p).chrome_h,
            None => TAB_H + TOOL_H + FAV_H,
        };
        RECT { left: 0, top, right: rc.right, bottom: rc.bottom }
    }
}

// codigos de botao
const B_BACK: u8 = 1;
const B_FWD: u8 = 2;
const B_RELOAD: u8 = 3;
const B_HOME: u8 = 4;
const B_FAV: u8 = 5;
const B_DL: u8 = 6;
const B_MENU: u8 = 7;
const B_NEWTAB: u8 = 8;
const B_SHIELD: u8 = 9;

fn rr(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

pub fn compute_layout(hwnd: HWND, b: &Browser) -> Layout {
    let mut rc = RECT::default();
    unsafe { let _ = GetClientRect(hwnd, &mut rc); }
    let w = rc.right - rc.left;
    let mut l = Layout { tabs: vec![], btns: vec![], favs: vec![], edit: RECT::default(), chrome_h: 0, content: RECT::default() };

    let n = b.tabs.len().max(1);
    // largura por aba proporcional ao titulo, com teto e piso
    let gaps = 4 * n as i32;
    let avail = (w - 90 - gaps).max(200);
    let mut widths: Vec<i32> = b.tabs.iter().map(|t| {
        let title = if t.private { format!("Anon · {}", t.title) } else { t.title.clone() };
        (text_w_pub(&title, 12) + 44).clamp(64, 190)
    }).collect();
    let sum: i32 = widths.iter().sum();
    if sum > avail && !widths.is_empty() {
        let f = avail as f64 / sum as f64;
        for wi in &mut widths { *wi = ((*wi as f64 * f) as i32).max(56); }
    }
    let mut x = 8;
    for (i, wi) in widths.iter().enumerate() {
        if i >= b.tabs.len() { break; }
        let r = rr(x, 4, (*wi).min(w - x - 46), TAB_H - 8);
        l.tabs.push((r, i));
        x += (*wi).min(w - x - 46) + 4;
        if x > w - 60 { break; }
    }
    // botao "+" a direita da faixa de abas
    l.btns.push((rr(w - 40, 4, 34, TAB_H - 8), B_NEWTAB));

    let ty = TAB_H;
    let mut bx = 8;
    for (code, bw) in [(B_BACK, 30), (B_FWD, 30), (B_RELOAD, 30), (B_HOME, 30), (B_FAV, 30)] {
        l.btns.push((rr(bx, ty + 8, bw, TOOL_H - 16), code));
        bx += bw + 6;
    }
    // escudo, downloads e menu a direita
    l.btns.push((rr(w - 70, ty + 8, 34, TOOL_H - 16), B_MENU));
    l.btns.push((rr(w - 104, ty + 8, 30, TOOL_H - 16), B_DL));
    l.btns.push((rr(w - 142, ty + 8, 34, TOOL_H - 16), B_SHIELD));

    // barra de endereco (deixa 22px a esquerda para o cadeado)
    let edit_l = bx + 6;
    let edit_r = w - 154;
    l.edit = rr(edit_l + 22, ty + 8, (edit_r - edit_l - 22).max(60), TOOL_H - 16);

    let mut y = TAB_H + TOOL_H;
    let favs = &b.favs;
    if b.settings.show_favbar && !favs.is_empty() {
        let mut fx = 8;
        for (i, f) in favs.iter().enumerate() {
            let tw = text_w_pub(f.title.as_str(), 12) + 34;
            let fw = tw.clamp(70, 200).min(w - fx - 10);
            if fw < 50 { break; }
            l.favs.push((rr(fx, y + 3, fw, FAV_H - 6), i));
            fx += fw + 6;
            if fx > w - 20 { break; }
        }
        y += FAV_H;
    }
    l.chrome_h = y;
    l.content = RECT { left: 0, top: y, right: w, bottom: rc.bottom - rc.top };
    l
}

fn in_rect(p: POINT, r: RECT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

// ---------------------------------------------------------------- desenho

fn text_w_pub(s: &str, size: i32) -> i32 {
    unsafe {
        let hdc = GetDC(None);
        let font = make_font(size);
        let old = SelectObject(hdc, font.into());
        let wv = wide(s);
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(hdc, &wv, &mut sz);
        let _ = SelectObject(hdc, old);
        let _ = DeleteObject(font.into());
        ReleaseDC(None, hdc);
        sz.cx
    }
}

fn make_font(px: i32) -> HFONT {
    unsafe {
        CreateFontW(-px, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS, DEFAULT_QUALITY, 0, w!("Segoe UI"))
    }
}

fn set_font(hdc: HDC, font: HFONT) -> HGDIOBJ {
    unsafe { SelectObject(hdc, font.into()) }
}

fn ell(hdc: HDC, cx: i32, cy: i32, rx: i32, ry: i32, brush: HBRUSH) {
    unsafe {
        let old = SelectObject(hdc, brush.into());
        let _ = Ellipse(hdc, cx - rx, cy - ry, cx + rx, cy + ry);
        let _ = SelectObject(hdc, old);
    }
}

fn txt(hdc: HDC, s: &str, r: RECT, color: COLORREF, size: i32, center: bool, bold: bool) {
    unsafe {
        let font = make_font_bold(size, bold);
        let old = set_font(hdc, font);
        let _ = SetBkMode(hdc, TRANSPARENT);
        let _ = SetTextColor(hdc, color);
        let mut wv = wide(s);
        let mut tr = r;
        let flags = if center { DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS } else { DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS };
        let _ = DrawTextW(hdc, &mut wv, &mut tr, flags);
        let _ = SelectObject(hdc, old);
        let _ = DeleteObject(font.into());
    }
}

fn make_font_bold(px: i32, bold: bool) -> HFONT {
    unsafe {
        CreateFontW(-px, 0, 0, 0, if bold { 700 } else { 400 }, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS, DEFAULT_QUALITY, 0, w!("Segoe UI"))
    }
}

fn round_fill(hdc: HDC, r: RECT, rad: i32, brush: HBRUSH) {
    unsafe {
        let oldb = SelectObject(hdc, brush.into());
        let oldp = SelectObject(hdc, GetStockObject(NULL_PEN).into());
        let _ = RoundRect(hdc, r.left, r.top, r.right, r.bottom, rad, rad);
        let _ = SelectObject(hdc, oldp);
        let _ = SelectObject(hdc, oldb);
    }
}

fn draw_chrome(hwnd: HWND, b: &Browser) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let l = compute_layout(hwnd, b);
        let full = ps.rcPaint;
        let _ = full;
        let pal = palette();

        // fundo do chrome
        let bg = CreateSolidBrush(pal.chrome);
        let mut rc_all = RECT { left: 0, top: 0, right: l.content.right, bottom: l.chrome_h };
        let _ = FillRect(hdc, &rc_all, bg);
        let _ = DeleteObject(bg.into());

        // ---- faixa de abas
        let font_tab = make_font(12);
        for (i, (r, ti)) in l.tabs.iter().enumerate() {
            let active = i == b.active;
            let brush = CreateSolidBrush(if active { pal.tab_act } else { pal.tab });
            round_fill(hdc, *r, 8, brush);
            let _ = DeleteObject(brush.into());
            let title = if b.tabs[*ti].private { format!("Anon · {}", b.tabs[*ti].title) } else { b.tabs[*ti].title.clone() };
            // avatar com a inicial do site (estilo favicon)
            let domain_initial = b.tabs[*ti].url
                .trim_start_matches("https://").trim_start_matches("http://")
                .split('/').next().unwrap_or("")
                .chars().next().unwrap_or('?').to_uppercase().next().unwrap_or('?');
            let av = CreateSolidBrush(if active { pal.tab_act } else { pal.tab });
            ell(hdc, r.left + 14, (r.top + r.bottom) / 2, 8, 8, av);
            let _ = DeleteObject(av.into());
            let pen2 = CreatePen(PS_SOLID, 1, pal.text_dim);
            let oldp2 = SelectObject(hdc, pen2.into());
            let _ = Ellipse(hdc, r.left + 6, r.top + (r.bottom - r.top) / 2 - 8, r.left + 22, r.top + (r.bottom - r.top) / 2 + 8);
            let _ = SelectObject(hdc, oldp2);
            let _ = DeleteObject(pen2.into());
            txt(hdc, &domain_initial.to_string(), rr(r.left + 6, r.top, 16, r.bottom - r.top), pal.text_dim, 10, true, true);
            // trunca manualmente
            let orig_len = title.len();
            let mut t = title;
            let maxw = (r.right - r.left) - 46;
            while !t.is_empty() && text_w_pub(&t, 12) > maxw { t.pop(); }
            if t.len() < orig_len { t.push('…'); }
            let mut tr = RECT { left: r.left + 28, top: r.top, right: r.right - 26, bottom: r.bottom };
            let old = set_font(hdc, font_tab);
            let _ = SetBkMode(hdc, TRANSPARENT);
            let _ = SetTextColor(hdc, if active { pal.text } else { pal.text_dim });
            let mut wv = wide(&t);
            let _ = DrawTextW(hdc, &mut wv, &mut tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            let _ = SelectObject(hdc, old);
            // indicador de loading
            if b.tabs[*ti].loading {
                let dot = CreateSolidBrush(pal.accent);
                ell(hdc, r.right - 16, (r.top + r.bottom) / 2, 4, 4, dot);
                let _ = DeleteObject(dot.into());
            }
            // X de fechar
            txt(hdc, "×", rr(r.right - 22, r.top, 18, r.bottom - r.top), pal.text_dim, 14, true, false);
        }
        let _ = DeleteObject(font_tab.into());

        // ---- toolbar
        let font_ui = make_font(15);
        let glyphs: [(u8, &str); 7] = [
            (B_BACK, "←"), (B_FWD, "→"), (B_RELOAD, "⟳"), (B_HOME, "⌂"),
            (B_FAV, if b.tabs.get(b.active).map(|t| !t.url.is_empty() && b.favs.iter().any(|f| f.url == t.url)).unwrap_or(false) { "★" } else { "☆" }),
            (B_DL, "↓"), (B_MENU, "⋯"),
        ];
        for (code, g) in glyphs {
            if let Some((r, _)) = l.btns.iter().find(|(_, c)| *c == code) {
                txt(hdc, g, *r, pal.text, 15, true, false);
            }
        }
        // botao + na faixa de abas
        if let Some((r, _)) = l.btns.iter().find(|(_, c)| *c == B_NEWTAB) {
            txt(hdc, "+", *r, pal.text, 18, true, true);
        }
        // escudo: mostra bloqueios da aba e se esta desligado neste site
        if let Some((r, _)) = l.btns.iter().find(|(_, c)| *c == B_SHIELD) {
            let n = b.active_tab().map(|t| adblock::blocked_count(t.id)).unwrap_or(0);
            let off = b.active_tab().map(|t| adblock::site_off(&t.url)).unwrap_or(false);
            let g = if off { "⛨" } else { "🛡" };
            txt(hdc, g, *r, pal.text, 15, true, false);
            if n > 0 {
                let cnt = if n > 999 { "999+".to_string() } else { n.to_string() };
                txt(hdc, &cnt, rr(r.left, r.top + 14, r.right - r.left, 12), pal.text_dim, 9, true, false);
            }
        }
        let _ = DeleteObject(font_ui.into());

        // ---- cadeado / aviso de seguranca ao lado da barra de endereco
        let lock_x = l.edit.left - 20;
        let lock_y = TAB_H + 8;
        let lh = TOOL_H - 16;
        let url_now = b.active_tab().map(|t| t.url.clone()).unwrap_or_default();
        let secure = url_now.starts_with("https://");
        let warn = !url_now.is_empty() && !secure && !url_now.starts_with("about:") && !url_now.starts_with("file:") && !url_now.starts_with("data:");
        let lc: COLORREF = if warn { COLORREF(0x00D05030) } else { COLORREF(0x002E9E4F) };
        // corpo do cadeado
        let body = CreateSolidBrush(lc);
        round_fill(hdc, rr(lock_x + 4, lock_y + lh / 2, 12, lh / 2 - 2), 2, body);
        let _ = DeleteObject(body.into());
        // argola (anel acima do corpo)
        let pen_l = CreatePen(PS_SOLID, 2, lc);
        let oldpl = SelectObject(hdc, pen_l.into());
        let oldplb = SelectObject(hdc, GetStockObject(NULL_BRUSH).into());
        let cy = lock_y + lh / 2;
        let _ = Ellipse(hdc, lock_x + 6, cy - 9, lock_x + 14, cy - 1);
        let _ = SelectObject(hdc, oldplb);
        let _ = SelectObject(hdc, oldpl);
        let _ = DeleteObject(pen_l.into());
        // 'i' de aviso quando nao e seguro
        if warn {
            txt(hdc, "!", rr(lock_x + 2, lock_y, 16, lh), lc, 12, true, true);
        }

        // ---- favoritos
        if !l.favs.is_empty() {
            let font_f = make_font(11);
            for (r, fi) in &l.favs {
                let favs = &b.favs;
                if let Some(f) = favs.get(*fi) {
                    let br = CreateSolidBrush(pal.fav);
                    round_fill(hdc, *r, 6, br);
                    let _ = DeleteObject(br.into());
                    let star = CreateSolidBrush(COLORREF(0x00E8A020));
                    ell(hdc, r.left + 12, (r.top + r.bottom) / 2, 4, 4, star);
                    let _ = DeleteObject(star.into());
                    let mut tr = RECT { left: r.left + 24, top: r.top, right: r.right - 6, bottom: r.bottom };
                    let old = set_font(hdc, font_f);
                    let _ = SetBkMode(hdc, TRANSPARENT);
                    let _ = SetTextColor(hdc, pal.text_dim);
                    let mut wv = wide(&f.title);
                    let _ = DrawTextW(hdc, &mut wv, &mut tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                    let _ = SelectObject(hdc, old);
                }
            }
            let _ = DeleteObject(font_f.into());
        }

        // linha divisoria
        let pen = CreatePen(PS_SOLID, 1, pal.tab);
        let oldp = SelectObject(hdc, pen.into());
        let _ = MoveToEx(hdc, 0, l.chrome_h, None);
        let _ = LineTo(hdc, rc_all.right, l.chrome_h);
        let _ = SelectObject(hdc, oldp);
        let _ = DeleteObject(pen.into());

        let _ = EndPaint(hwnd, &ps);
        rc_all.top = 0;
    }
}

pub fn refresh_chrome(b: &mut Browser) {
    unsafe {
        let _ = InvalidateRect(Some(b.hwnd), None, true);
        // titulo da janela segue a aba ativa
        if let Some(t) = b.active_tab() {
            let title = if t.title.is_empty() { "VelozBrowser".to_string() } else { format!("{} - VelozBrowser", t.title) };
            let wv = wide(&title);
            let _ = SetWindowTextW(b.hwnd, PCWSTR(wv.as_ptr()));
        }
        // barra de endereco mostra a url (so quando nao esta em edicao)
        layout_controls(b.hwnd);
        if let Ok(e) = GetDlgItem(Some(b.hwnd), ID_EDIT) {
            if GetFocus() != e {
                let url = b.active_tab().map(|t| if t.url.is_empty() { String::new() } else { t.url.clone() }).unwrap_or_default();
                let wv = wide(&url);
                let _ = SendMessageW(e, WM_SETTEXT, Some(WPARAM(0)), Some(LPARAM(wv.as_ptr() as isize)));
            }
        }
    }
}

pub fn refresh_chrome_pub(b: &mut Browser) {
    refresh_chrome(b);
}

fn browser_ptr(hwnd: HWND) -> Option<*mut Browser> {
    unsafe {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
        if p == 0 { None } else { Some(p as *mut Browser) }
    }
}

// ---------------------------------------------------------------- acoes

/// Decide se o texto digitado e endereco ou busca, e monta a URL final.
fn resolve_input(b: &Browser, text: &str) -> String {
    let t = text.trim();
    if t.is_empty() {
        return b.settings.home.clone();
    }
    if t.contains("://") || t.starts_with("about:") || t.starts_with("data:") || t.starts_with("file:") {
        return tab::normalize_url(t);
    }
    let first = t.split('/').next().unwrap_or(t);
    let looks_url = first.contains('.')
        || first == "localhost"
        || first.starts_with("localhost:")
        || first.starts_with("127.0.0.1");
    if looks_url {
        return tab::normalize_url(t);
    }
    // busca: {q} no mecanismo escolhido
    let eng = if b.settings.search_engine.contains("{q}") {
        b.settings.search_engine.clone()
    } else {
        "https://www.google.com/search?q={q}".to_string()
    };
    eng.replace("{q}", &url_encode(t))
}

fn url_encode(s: &str) -> String {
    s.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
        _ => format!("%{b:02X}"),
    }).collect()
}

fn navigate_active(b: &mut Browser, url: &str) {
    let u = resolve_input(b, url);
    if let Some(t) = b.active_tab_mut() {
        t.navigate(&u);
        t.url = u;
        refresh_chrome(b);
    }
}

fn toggle_favorite(b: &mut Browser) {
    let Some(t) = b.active_tab() else { return };
    if t.url.is_empty() || t.private { return; }
    let mut favs = b.favs.clone();
    if let Some(i) = favs.iter().position(|f| f.url == t.url) {
        favs.remove(i);
    } else {
        favs.insert(0, store::Favorite { title: if t.title.is_empty() { t.url.clone() } else { t.title.clone() }, url: t.url.clone() });
        favs.truncate(30);
    }
    store::save_favorites(&favs);
    b.favs = favs;
    refresh_chrome(b);
}

fn clear_data(b: &mut Browser, everything: bool) {
    for t in &b.tabs {
        if let Some(w) = &t.webview {
            let kinds = if everything {
                COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE
            } else {
                COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES
                    | COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE
                    | COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE
                    | COREWEBVIEW2_BROWSING_DATA_KINDS_INDEXED_DB
                    | COREWEBVIEW2_BROWSING_DATA_KINDS_FILE_SYSTEMS
                    | COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_DOM_STORAGE
            };
            if let Ok(w13) = w.cast::<ICoreWebView2_13>() {
                if let Ok(profile) = unsafe { w13.Profile() } {
                    if let Ok(p2) = profile.cast::<ICoreWebView2Profile2>() {
                        let h = ClearBrowsingDataCompletedHandler::create(Box::new(|_r: windows::core::Result<()>| Ok(())));
                        let _ = unsafe { p2.ClearBrowsingData(kinds, &h) };
                    }
                }
            }
        }
    }
    if everything {
        store::clear_history();
        let _ = std::fs::remove_file(store::data_dir().join("downloads.json"));
    }
}

// ---------------------------------------------------------------- sugestoes

fn sug_needs_url(q: &str) -> bool {
    let t = q.trim();
    if t.is_empty() { return false; }
    if t.contains("://") { return true; }
    let first = t.split('/').next().unwrap_or(t);
    first.contains('.') || first == "localhost" || first.starts_with("127.0.0.1")
}

/// Itens da lista suspensa: favoritos + historico que combinam + opcao de busca.
fn sug_items(b: &Browser, q: &str) -> Vec<String> {
    let ql = q.trim().to_lowercase();
    let mut out: Vec<String> = Vec::new();
    if ql.is_empty() { return out; }
    for f in &b.favs {
        if f.title.to_lowercase().contains(&ql) || f.url.to_lowercase().contains(&ql) {
            out.push(format!("{}\u{1}{}", f.title, f.url));
        }
    }
    for h in store::load_history().iter().take(500) {
        if out.len() >= 9 { break; }
        if h.title.to_lowercase().contains(&ql) || h.url.to_lowercase().contains(&ql) {
            out.push(format!("{}\u{1}{}", if h.title.is_empty() { h.url.clone() } else { h.title.clone() }, h.url));
        }
    }
    out.dedup();
    out.truncate(9);
    if !sug_needs_url(q) {
        out.push(format!("Pesquisar no mecanismo\u{1}search:{}", q.trim()));
    }
    out
}

fn sug_list(hwnd: HWND) -> HWND {
    unsafe { GetDlgItem(Some(hwnd), ID_SUG).unwrap_or_default() }
}

fn show_suggestions(hwnd: HWND, b: &mut Browser) {
    unsafe {
        let lb = sug_list(hwnd);
        if lb.is_invalid() { return; }
        let e = GetDlgItem(Some(hwnd), ID_EDIT).unwrap_or_default();
        let mut buf = [0u16; 1024];
        let n = SendMessageW(e, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0 as usize;
        let q = String::from_utf16_lossy(&buf[..n]);
        let items = sug_items(b, &q);
        if items.len() <= 1 && q.trim().is_empty() {
            let _ = ShowWindow(lb, SW_HIDE);
            return;
        }
        SUG_ITEMS.with(|c| *c.borrow_mut() = items.clone());
        let _ = SendMessageW(lb, LB_RESETCONTENT, Some(WPARAM(0)), None);
        for it in &items {
            // mostra so o rotulo (antes do separador \u{1})
            let label = it.split('\u{1}').next().unwrap_or(it);
            let wv = wide(label);
            let _ = SendMessageW(lb, LB_ADDSTRING, Some(WPARAM(0)), Some(LPARAM(wv.as_ptr() as isize)));
        }
        // posicao: embaixo da barra de endereco
        let l = compute_layout(hwnd, b);
        let _ = SetWindowPos(lb, None, l.edit.left, l.edit.bottom + 2, (l.edit.right - l.edit.left).max(200), (items.len() as i32 * 24).min(220), SWP_NOZORDER | SWP_NOACTIVATE);
        let _ = ShowWindow(lb, SW_SHOW);
    }
}

fn hide_suggestions(hwnd: HWND) {
    unsafe {
        let lb = sug_list(hwnd);
        if !lb.is_invalid() { let _ = ShowWindow(lb, SW_HIDE); }
    }
}

fn pick_suggestion(hwnd: HWND, b: &mut Browser, idx: usize) {
    SUG_ITEMS.with(|c| {
        let items = c.borrow();
        if let Some(it) = items.get(idx) {
            let mut parts = it.splitn(2, '\u{1}');
            let _label = parts.next().unwrap_or("");
            let target = parts.next().unwrap_or("");
            hide_suggestions(hwnd);
            if let Some(rest) = target.strip_prefix("search:") {
                navigate_active(b, rest);
            } else if !target.is_empty() {
                navigate_active(b, target);
            }
        }
    });
}

thread_local! {
    static SUG_ITEMS: std::cell::RefCell<Vec<String>> = std::cell::RefCell::new(Vec::new());
}

// ---------------------------------------------------------------- busca na pagina (Ctrl+F)

fn find_bar(hwnd: HWND) -> HWND {
    unsafe { GetDlgItem(Some(hwnd), ID_FINDEDIT).unwrap_or_default() }
}

fn show_find(hwnd: HWND, b: &mut Browser) {
    unsafe {
        let ed = find_bar(hwnd);
        if ed.is_invalid() { return; }
        let l = compute_layout(hwnd, b);
        let wbar = 380;
        let x = (l.content.right - wbar - 12).max(12);
        for id in [ID_FINDEDIT, ID_FINDPREV, ID_FINDNEXT, ID_FINDCLOSE, ID_FINDCOUNT] {
            if let Ok(c) = GetDlgItem(Some(hwnd), id) {
                let _ = ShowWindow(c, SW_SHOW);
            }
        }
        let _ = SetWindowPos(ed, None, x, l.chrome_h + 8, 220, 28, SWP_NOZORDER);
        if let Ok(p) = GetDlgItem(Some(hwnd), ID_FINDPREV) { let _ = SetWindowPos(p, None, x + 226, l.chrome_h + 8, 30, 28, SWP_NOZORDER); }
        if let Ok(n) = GetDlgItem(Some(hwnd), ID_FINDNEXT) { let _ = SetWindowPos(n, None, x + 260, l.chrome_h + 8, 30, 28, SWP_NOZORDER); }
        if let Ok(c) = GetDlgItem(Some(hwnd), ID_FINDCLOSE) { let _ = SetWindowPos(c, None, x + 294, l.chrome_h + 8, 30, 28, SWP_NOZORDER); }
        if let Ok(c) = GetDlgItem(Some(hwnd), ID_FINDCOUNT) { let _ = SetWindowPos(c, None, x + 330, l.chrome_h + 8, 44, 28, SWP_NOZORDER); }
        let _ = SetFocus(Some(ed));
        let _ = SendMessageW(ed, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
}

fn hide_find(hwnd: HWND) {
    unsafe {
        for id in [ID_FINDEDIT, ID_FINDPREV, ID_FINDNEXT, ID_FINDCLOSE, ID_FINDCOUNT] {
            if let Ok(c) = GetDlgItem(Some(hwnd), id) { let _ = ShowWindow(c, SW_HIDE); }
        }
    }
}

fn find_query(hwnd: HWND) -> String {
    unsafe {
        let ed = find_bar(hwnd);
        if ed.is_invalid() { return String::new(); }
        let mut buf = [0u16; 512];
        let n = SendMessageW(ed, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0 as usize;
        String::from_utf16_lossy(&buf[..n]).trim().to_string()
    }
}

fn set_find_count(hwnd: HWND, s: &str) {
    unsafe {
        if let Ok(c) = GetDlgItem(Some(hwnd), ID_FINDCOUNT) {
            let wv = wide(s);
            let _ = SetWindowTextW(c, PCWSTR(wv.as_ptr()));
        }
    }
}

/// Executa busca na pagina via window.find nativo + conta ocorrencias.
fn find_exec(hwnd: HWND, b: &mut Browser, forward: bool) {
    let q = find_query(hwnd);
    if q.is_empty() { return; }
    let Some(t) = b.active_tab() else { return };
    let Some(w) = &t.webview else { return };
    let qj = serde_json::to_string(&q).unwrap_or_else(|_| "\"\"".into());
    let back = if forward { "false" } else { "true" };
    let script = format!(
        "(function(){{var q={qj};var txt=(document.body&&document.body.innerText)||'';var cnt=0;var low=txt.toLowerCase();var ql=q.toLowerCase();var pos=0;while(q&&(pos=low.indexOf(ql,pos))!==-1){{cnt++;pos+=Math.max(ql.length,1);}}var ok=q?window.find(q,false,{back},true):false;return JSON.stringify({{c:cnt,f:ok?1:0}});}})()",
        qj = qj, back = back
    );
    let wv = wide(&script);
    let h = webview2_com::ExecuteScriptCompletedHandler::create(Box::new(
        move |_r: windows::core::Result<()>, json: String| {
            // json e uma string JSON codificada: "{\"c\":3,\"f\":1}"
            let inner = json.trim().trim_matches('"').replace("\\\"", "\"").replace("\\\\", "\\");
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&inner) {
                let c = v["c"].as_i64().unwrap_or(0);
                let f = v["f"].as_i64().unwrap_or(0);
                let txt = if c == 0 { "0 resultados".to_string() } else { format!("{} resultado{}", c, if c == 1 { "" } else { "s" }) };
                let _ = f;
                post_string(hwnd, WM_VZ_FINDRESULT, txt);
            }
            Ok(())
        },
    ));
    let _ = unsafe { w.ExecuteScript(PCWSTR(wv.as_ptr()), &h) };
    std::mem::forget(h);
}

// ---------------------------------------------------------------- menus

fn append_item(m: HMENU, id: usize, label: &str, flags: MENU_ITEM_FLAGS) {
    unsafe {
        let wv = wide(label);
        let _ = AppendMenuW(m, flags, id, PCWSTR(wv.as_ptr()));
    }
}

fn show_menu(hwnd: HWND, b: &mut Browser) {
    unsafe {
        let m = match CreatePopupMenu() { Ok(m) => m, Err(_) => return };
        append_item(m, 1, "Nova aba", MF_STRING);
        append_item(m, 2, "Nova aba anônima", MF_STRING);
        append_item(m, 31, "Buscar na página", MF_STRING);
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(m, 11, "Histórico", MF_STRING);
        append_item(m, 12, "Downloads", MF_STRING);
        // favoritos como submenu
        let favs = b.favs.clone();
        if !favs.is_empty() {
            let sub = match CreatePopupMenu() { Ok(s) => s, Err(_) => sub_null() };
            for (i, f) in favs.iter().take(20).enumerate() {
                let label = if f.title.is_empty() { f.url.clone() } else { format!("{} — {}", f.title, f.url) };
                append_item(sub, 100 + i, &label, MF_STRING);
            }
            let wv = wide("Favoritos");
            let _ = AppendMenuW(m, MF_POPUP, sub.0 as usize, PCWSTR(wv.as_ptr()));
        }
        // barra de favoritos liga/desliga + zoom + tema
        let favflag = if b.settings.show_favbar { MF_CHECKED } else { MF_STRING };
        append_item(m, 32, "Mostrar barra de favoritos", favflag);
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(m, 33, "Ampliar", MF_STRING);
        append_item(m, 34, "Reduzir", MF_STRING);
        append_item(m, 35, "Zoom 100%", MF_STRING);
        let theme_sub = match CreatePopupMenu() { Ok(s) => s, Err(_) => sub_null() };
        let cur = b.settings.theme;
        append_item(theme_sub, 41, "Tema: Sistema", if cur == 0 { MF_CHECKED } else { MF_STRING });
        append_item(theme_sub, 42, "Tema: Claro", if cur == 1 { MF_CHECKED } else { MF_STRING });
        append_item(theme_sub, 43, "Tema: Escuro", if cur == 2 { MF_CHECKED } else { MF_STRING });
        let wvt = wide("Tema");
        let _ = AppendMenuW(m, MF_POPUP, theme_sub.0 as usize, PCWSTR(wvt.as_ptr()));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(m, 21, "Configurações", MF_STRING);
        append_item(m, 22, "Limpar cookies e cache", MF_STRING);
        append_item(m, 23, "Apagar todos os dados", MF_STRING);
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(m, 30, "Sair", MF_STRING);

        // abre colado no botao do menu (canto inferior direito dele),
        // alinhado a direita e para cima para nao sair da tela
        let mut pt = POINT { x: 0, y: 0 };
        if let Some((r, _)) = compute_layout(hwnd, b).btns.iter().find(|(_, c)| *c == B_MENU) {
            pt = POINT { x: r.right, y: r.bottom };
        } else {
            pt = POINT { x: 0, y: TOOL_H + TAB_H };
        }
        let _ = ClientToScreen(hwnd, &mut pt);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, None, hwnd, None).0;
        let _ = DestroyMenu(m);
        handle_menu_cmd(hwnd, b, cmd);
    }
}

fn sub_null() -> HMENU { HMENU::default() }

fn handle_menu_cmd(hwnd: HWND, b: &mut Browser, cmd: i32) {
    match cmd {
        1 => b.open_tab("", false),
        2 => b.open_tab("", true),
        11 => open_list_window(hwnd, 1),
        12 => open_list_window(hwnd, 2),
        21 => open_settings_window(hwnd),
        31 => show_find(hwnd, b),
        32 => {
            b.settings.show_favbar = !b.settings.show_favbar;
            store::save_settings(&b.settings);
            refresh_chrome(b);
        }
        33 => zoom_by(b, 1),
        34 => zoom_by(b, -1),
        35 => zoom_reset(b),
        41 | 42 | 43 => {
            b.settings.theme = (cmd - 41) as i32;
            store::save_settings(&b.settings);
            refresh_chrome(b);
        }
        22 => { clear_data(b, false); }
        23 => {
            unsafe {
                let _ = MessageBoxW(Some(hwnd), w!("Apagar histórico, downloads, cookies e cache de todas as abas?"), w!("VelozBrowser"), MB_ICONWARNING | MB_YESNO);
            }
            clear_data(b, true);
        }
        30 => unsafe { let _ = DestroyWindow(hwnd); },
        c if (100..120).contains(&c) => {
            let favs = b.favs.clone();
            if let Some(f) = favs.get((c - 100) as usize) {
                let url = f.url.clone();
                b.open_tab(&url, false);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- janelas auxiliares

fn mk_static(hwnd: HWND, text: &str, r: RECT) {
    unsafe {
        let wv = wide(text);
        let _ = CreateWindowExW(WINDOW_EX_STYLE::default(), w!("STATIC"), PCWSTR(wv.as_ptr()),
            WS_CHILD | WS_VISIBLE, r.left, r.top, r.right - r.left, r.bottom - r.top,
            Some(hwnd), None, None, None);
    }
}

fn mk_button(hwnd: HWND, text: &str, id: i32, r: RECT) {
    unsafe {
        let wv = wide(text);
        let _ = CreateWindowExW(WINDOW_EX_STYLE::default(), w!("BUTTON"), PCWSTR(wv.as_ptr()),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | BS_PUSHBUTTON as u32), r.left, r.top, r.right - r.left, r.bottom - r.top,
            Some(hwnd), Some(HMENU(id as usize as *mut core::ffi::c_void)), None, None);
    }
}

fn open_list_window(owner: HWND, kind: i32) {
    // kind: 1=historico 2=downloads
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let hinst = HINSTANCE(hinst.0);
        let cls = w!("VelozList");
        if RegisterClassExW(&WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(list_proc),
            hInstance: hinst,
            hIcon: LoadIconW(Some(hinst), PCWSTR(1usize as *const u16)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: CreateSolidBrush(COLORREF(0x00FFFFFF)),
            lpszClassName: cls,
            ..Default::default()
        }) == 0 {
            let _ = GetLastError();
        }
        let title = if kind == 1 { "Histórico" } else { "Downloads" };
        let wv = wide(title);
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0), cls, PCWSTR(wv.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT, CW_USEDEFAULT, 560, 420,
            Some(owner), None, Some(hinst), Some(kind as usize as *const core::ffi::c_void),
        ) { Ok(h) => h, Err(_) => return };
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
    }
}

fn list_items(kind: i32, q: &str) -> Vec<(String, String)> {
    // (rotulo, alvo); q filtra historico por titulo/url
    let ql = q.trim().to_lowercase();
    if kind == 1 {
        store::load_history().into_iter().filter(|e| {
            ql.is_empty() || e.title.to_lowercase().contains(&ql) || e.url.to_lowercase().contains(&ql)
        }).map(|e| {
            let label = if e.title.is_empty() { e.url.clone() } else { format!("{}\n{}", e.title, e.url) };
            (label, e.url)
        }).collect()
    } else {
        let _ = ql;
        store::load_downloads().into_iter().map(|e| {
            let name = std::path::Path::new(&e.file).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| e.file.clone());
            let st = store::dl_label(&e.file);
            let label = if st.is_empty() { format!("{}\n{}", name, e.file) } else { format!("{} — {}\n{}", name, st, e.file) };
            (label, e.file)
        }).collect()
    }
}

struct ListAux {
    kind: i32,
    targets: Vec<String>,
}

fn list_aux(hwnd: HWND) -> Option<*mut ListAux> {
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if p == 0 { None } else { Some(p as *mut ListAux) }
}

unsafe extern "system" fn list_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let cs = lp.0 as *const CREATESTRUCTW;
            let kind = (*cs).lpCreateParams as usize as i32;
            let items = list_items(kind, "");
            let targets: Vec<String> = items.iter().map(|(_, t)| t.clone()).collect();
            let aux = Box::into_raw(Box::new(ListAux { kind, targets }));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, aux as isize);

            // campo de busca so no historico
            let (lb_y, lb_h) = if kind == 1 { (42, 288) } else { (10, 320) };
            if kind == 1 {
                let _ = CreateWindowExW(WINDOW_EX_STYLE(WS_EX_CLIENTEDGE.0), w!("EDIT"), PCWSTR::null(),
                    WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | ES_AUTOHSCROLL as u32),
                    10, 10, 530, 26, Some(hwnd), Some(HMENU(17usize as *mut core::ffi::c_void)), None, None);
            }
            let lb = match CreateWindowExW(WINDOW_EX_STYLE(WS_EX_CLIENTEDGE.0), w!("LISTBOX"), PCWSTR::null(),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | LBS_NOTIFY as u32 | WS_VSCROLL.0 | LBS_NOINTEGRALHEIGHT as u32),
                10, lb_y, 530, lb_h, Some(hwnd), Some(HMENU(ID_LIST as usize as *mut core::ffi::c_void)), None, None) {
                Ok(h) => h, Err(_) => return LRESULT(0),
            };
            for (label, _) in &items {
                let wv = wide(label);
                let _ = SendMessageW(lb, LB_ADDSTRING, Some(WPARAM(0)), Some(LPARAM(wv.as_ptr() as isize)));
            }
            let (open_lbl, extra_lbl) = if kind == 1 { ("Abrir", "Limpar histórico") } else { ("Abrir arquivo", "Abrir pasta") };
            mk_button(hwnd, open_lbl, 10, rr(10, 345, 120, 30));
            mk_button(hwnd, extra_lbl, 11, rr(140, 345, 160, 30));
            mk_button(hwnd, "Fechar", 12, rr(420, 345, 110, 30));
            if kind == 2 {
                mk_button(hwnd, "Pausar/Continuar", 13, rr(310, 345, 100, 30));
                mk_button(hwnd, "Cancelar", 14, rr(310, 385, 100, 30));
                mk_button(hwnd, "Limpar lista", 15, rr(420, 385, 110, 30));
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wp.0 & 0xFFFF) as i32;
            let notif = ((wp.0 >> 16) & 0xFFFF) as i32;
            if id == 17 && notif == EN_CHANGE as i32 {
                refresh_list(hwnd);
                return LRESULT(0);
            }
            if id == ID_LIST && notif == LBN_DBLCLK as i32 {
                activate_selected(hwnd);
                return LRESULT(0);
            }
            match id {
                10 => activate_selected(hwnd),
                11 => {
                    let Some(aux) = list_aux(hwnd) else { return LRESULT(0) };
                    let kind = (*aux).kind;
                    if kind == 1 {
                        // confirmacao antes de limpar historico
                        let r = MessageBoxW(Some(hwnd),
                            w!("Apagar TODO o histórico de navegação?"),
                            w!("Limpar histórico"), MB_YESNO | MB_ICONWARNING).0;
                        if r != IDYES.0 as i32 { return LRESULT(0); }
                        store::clear_history();
                    } else {
                        let _ = std::process::Command::new("explorer").arg(store::downloads_dir()).spawn();
                    }
                    refresh_list(hwnd);
                }
                13 | 14 => {
                    // pausar/continuar ou cancelar o download selecionado
                    let sel = SendMessageW(GetDlgItem(Some(hwnd), ID_LIST).unwrap_or_default(), LB_GETCURSEL, None, None).0 as i32;
                    if sel >= 0 {
                        if let Some(aux) = list_aux(hwnd) {
                            let targets = &(*aux).targets;
                            let target = targets.get(sel as usize).cloned().unwrap_or_default();
                            if let Some(op) = crate::tab::dl_op(&target) {
                                unsafe {
                                    if id == 14 {
                                        let _ = op.Cancel();
                                    } else {
                                        let st = store::dl_get(&target).map(|s| s.state).unwrap_or(0);
                                        if st == 0 { let _ = op.Pause(); } else { let _ = op.Resume(); }
                                    }
                                }
                                store::dl_set(&target, 0, 0, if id == 14 { 3 } else { 1 });
                            }
                        }
                    }
                    refresh_list(hwnd);
                }
                15 => {
                    let r = MessageBoxW(Some(hwnd),
                        w!("Limpar a lista de downloads? Os arquivos baixados continuam no disco."),
                        w!("Limpar lista"), MB_YESNO | MB_ICONQUESTION).0;
                    if r == IDYES.0 as i32 {
                        store::clear_downloads();
                        refresh_list(hwnd);
                    }
                }
                12 => { let _ = DestroyWindow(hwnd); }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(aux) = list_aux(hwnd) {
                drop(Box::from_raw(aux));
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn refresh_list(hwnd: HWND) {
    unsafe {
        let Some(aux) = list_aux(hwnd) else { return };
        let kind = (*aux).kind;
        // filtro do campo de busca (so historico usa)
        let q = if kind == 1 {
            let e = GetDlgItem(Some(hwnd), 17).unwrap_or_default();
            if e.is_invalid() { String::new() } else {
                let mut buf = [0u16; 256];
                let n = SendMessageW(e, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0 as usize;
                String::from_utf16_lossy(&buf[..n])
            }
        } else { String::new() };
        let lb = GetDlgItem(Some(hwnd), ID_LIST).unwrap_or_default();
        let _ = SendMessageW(lb, LB_RESETCONTENT, Some(WPARAM(0)), None);
        let items = list_items(kind, &q);
        for (label, _) in &items {
            let wv = wide(label);
            let _ = SendMessageW(lb, LB_ADDSTRING, Some(WPARAM(0)), Some(LPARAM(wv.as_ptr() as isize)));
        }
        (*aux).targets = items.iter().map(|(_, t)| t.clone()).collect();
    }
}

fn activate_selected(hwnd: HWND) {
    unsafe {
        let lb = GetDlgItem(Some(hwnd), ID_LIST).unwrap_or_default();
        let sel = SendMessageW(lb, LB_GETCURSEL, None, None).0 as i32;
        if sel < 0 { return; }
        let Some(aux) = list_aux(hwnd) else { return };
        let kind = (*aux).kind;
        let target = (&(*aux).targets).get(sel as usize).cloned().unwrap_or_default();
        if target.is_empty() { return; }
        if kind == 1 {
            let owner = GetAncestor(hwnd, GA_PARENT);
            post_string(owner, WM_VZ_NAVIGATE, target);
        } else {
            let _ = std::process::Command::new("explorer").arg(&target).spawn();
        }
    }
}

// ---------------------------------------------------------------- settings

const ID_HOME: i32 = 10;
const ID_RESTORE: i32 = 11;
const ID_DNT: i32 = 12;
const ID_POPUPS: i32 = 13;
const ID_SEARCH: i32 = 30;
const ID_DLFDIR: i32 = 31;
const ID_FAVBAR: i32 = 32;
const ID_ADBLOCK: i32 = 33;
const ID_ZOOMDEF: i32 = 34;
const ID_TH0: i32 = 35;
const ID_TH1: i32 = 36;
const ID_TH2: i32 = 37;
const ID_SAVE: i32 = 20;
const ID_CANCEL: i32 = 21;
const ID_CLEAR: i32 = 22;
const ID_CLEARDATA: i32 = 23;

fn mk_edit(hwnd: HWND, text: &str, id: i32, r: RECT) -> HWND {
    unsafe {
        let wv = wide(text);
        CreateWindowExW(WINDOW_EX_STYLE(WS_EX_CLIENTEDGE.0), w!("EDIT"), PCWSTR(wv.as_ptr()),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | ES_AUTOHSCROLL as u32),
            r.left, r.top, r.right - r.left, r.bottom - r.top,
            Some(hwnd), Some(HMENU(id as usize as *mut core::ffi::c_void)), None, None).unwrap_or_default()
    }
}

fn mk_check(hwnd: HWND, label: &str, id: i32, y: i32, val: bool) -> i32 {
    unsafe {
        let wvl = wide(label);
        if let Ok(cb) = CreateWindowExW(WINDOW_EX_STYLE::default(), w!("BUTTON"), PCWSTR(wvl.as_ptr()),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | BS_AUTOCHECKBOX as u32), 20, y, 320, 24,
            Some(hwnd), Some(HMENU(id as usize as *mut core::ffi::c_void)), None, None) {
            let _ = SendMessageW(cb, BM_SETCHECK, Some(WPARAM((if val { BST_CHECKED.0 } else { BST_UNCHECKED.0 }) as usize)), None);
        }
    }
    y + 30
}

fn edit_text(hwnd: HWND, id: i32) -> String {
    unsafe {
        let e = GetDlgItem(Some(hwnd), id).unwrap_or_default();
        if e.is_invalid() { return String::new(); }
        let mut buf = [0u16; 1024];
        let n = SendMessageW(e, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0 as usize;
        String::from_utf16_lossy(&buf[..n]).trim().to_string()
    }
}

fn check_val(hwnd: HWND, id: i32) -> bool {
    unsafe {
        let cb = GetDlgItem(Some(hwnd), id).unwrap_or_default();
        !cb.is_invalid() && SendMessageW(cb, BM_GETCHECK, None, None).0 == BST_CHECKED.0 as isize
    }
}

fn open_settings_window(owner: HWND) {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let hinst = HINSTANCE(hinst.0);
        let cls = w!("VelozSettings");
        let _ = RegisterClassExW(&WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(settings_proc),
            hInstance: hinst,
            hIcon: LoadIconW(Some(hinst), PCWSTR(1usize as *const u16)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: CreateSolidBrush(COLORREF(0x00FFFFFF)),
            lpszClassName: cls,
            ..Default::default()
        });
        let wv = wide("Configurações — VelozBrowser");
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0), cls, PCWSTR(wv.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT, CW_USEDEFAULT, 520, 640,
            Some(owner), None, Some(hinst), None,
        ) { Ok(h) => h, Err(_) => return };

        let s = store::load_settings();
        let mut y = 14;
        let fields: [(&str, i32, String); 4] = [
            ("Página inicial", ID_HOME, s.home.clone()),
            ("Mecanismo de pesquisa (use {q})", ID_SEARCH, s.search_engine.clone()),
            ("Pasta de downloads (vazio = padrão)", ID_DLFDIR, s.downloads_dir.clone()),
            ("Zoom padrão (%)", ID_ZOOMDEF, format!("{}", (s.zoom_default * 100.0).round() as i32)),
        ];
        for (label, id, val) in &fields {
            mk_static(hwnd, label, rr(20, y, 300, 18));
            let e = mk_edit(hwnd, val, *id, rr(20, y + 20, 460, 26));
            let _ = SendMessageW(e, WM_SETFONT, Some(WPARAM(make_font(12).0 as usize)), Some(LPARAM(1)));
            y += 54;
        }

        mk_static(hwnd, "Aparência", rr(20, y, 200, 18));
        y += 24;
        for (id, label, on) in [(ID_TH0, "Tema: seguir o Windows", s.theme == 0), (ID_TH1, "Tema: claro", s.theme == 1), (ID_TH2, "Tema: escuro", s.theme == 2)] {
            let wvl = wide(label);
            if let Ok(cb) = CreateWindowExW(WINDOW_EX_STYLE::default(), w!("BUTTON"), PCWSTR(wvl.as_ptr()),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | BS_AUTORADIOBUTTON as u32 | WS_GROUP.0), 20, y, 320, 24,
                Some(hwnd), Some(HMENU(id as usize as *mut core::ffi::c_void)), None, None) {
                let _ = SendMessageW(cb, BM_SETCHECK, Some(WPARAM((if on { BST_CHECKED.0 } else { BST_UNCHECKED.0 }) as usize)), None);
            }
            y += 28;
        }
        y += 8;

        y = mk_check(hwnd, "Restaurar abas ao abrir", ID_RESTORE, y, s.restore_session);
        y = mk_check(hwnd, "Não rastrear (privacidade)", ID_DNT, y, s.do_not_track);
        y = mk_check(hwnd, "Bloquear pop-ups", ID_POPUPS, y, s.block_popups);
        y = mk_check(hwnd, "Mostrar barra de favoritos", ID_FAVBAR, y, s.show_favbar);
        y = mk_check(hwnd, "Bloqueio de anúncios e rastreadores", ID_ADBLOCK, y, s.adblock);
        y += 14;

        mk_button(hwnd, "Salvar", ID_SAVE, rr(20, y, 110, 34));
        mk_button(hwnd, "Cancelar", ID_CANCEL, rr(140, y, 110, 34));
        mk_button(hwnd, "Limpar cookies e cache", ID_CLEARDATA, rr(270, y, 160, 34));
        mk_button(hwnd, "Apagar todos os dados", ID_CLEAR, rr(270, y + 42, 160, 34));
        mk_static(hwnd, "Apagar todos os dados remove histórico, favoritos, downloads e dados dos sites.", rr(20, y + 48, 460, 34));

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
    }
}

unsafe extern "system" fn settings_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp.0 & 0xFFFF) as i32;
            match id {
                ID_SAVE => {
                    let mut s = store::load_settings();
                    let home = edit_text(hwnd, ID_HOME);
                    if !home.is_empty() { s.home = home; }
                    let se = edit_text(hwnd, ID_SEARCH);
                    if !se.is_empty() && se.contains("{q}") { s.search_engine = se; }
                    s.downloads_dir = edit_text(hwnd, ID_DLFDIR);
                    if let Ok(z) = edit_text(hwnd, ID_ZOOMDEF).parse::<f64>() {
                        if z > 0.0 { s.zoom_default = (z / 100.0).clamp(0.25, 5.0); }
                    }
                    s.restore_session = check_val(hwnd, ID_RESTORE);
                    s.do_not_track = check_val(hwnd, ID_DNT);
                    s.block_popups = check_val(hwnd, ID_POPUPS);
                    s.show_favbar = check_val(hwnd, ID_FAVBAR);
                    s.adblock = check_val(hwnd, ID_ADBLOCK);
                    s.theme = if check_val(hwnd, ID_TH2) { 2 } else if check_val(hwnd, ID_TH1) { 1 } else { 0 };
                    store::save_settings(&s);
                    let owner = GetAncestor(hwnd, GA_PARENT);
                    if let Some(b) = browser_ptr(owner) {
                        (*b).settings = s.clone();
                        // aplica zoom padrao nas abas abertas
                        for t in &mut (*b).tabs {
                            if let Some(c) = &t.controller {
                                let _ = c.SetZoomFactor(s.zoom_default);
                            }
                        }
                        refresh_chrome(&mut *b);
                    }
                    let _ = DestroyWindow(hwnd);
                }
                ID_CANCEL => { let _ = DestroyWindow(hwnd); }
                ID_CLEARDATA => {
                    let owner = GetAncestor(hwnd, GA_PARENT);
                    if let Some(b) = browser_ptr(owner) {
                        clear_data(&mut *b, false);
                    }
                }
                ID_CLEAR => {
                    // confirmacao antes de apagar tudo
                    let r = MessageBoxW(Some(hwnd),
                        w!("Apagar TODO o histórico, favoritos, downloads e dados de navegação?"),
                        w!("Apagar dados"), MB_YESNO | MB_ICONWARNING).0;
                    if r == IDYES.0 as i32 {
                        let owner = GetAncestor(hwnd, GA_PARENT);
                        if let Some(b) = browser_ptr(owner) {
                            clear_data(&mut *b, true);
                            (*b).favs.clear();
                            store::save_favorites(&(*b).favs);
                            refresh_chrome(&mut *b);
                        }
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------------------------------------------------------------- clique / edit

fn handle_click(hwnd: HWND, b: &mut Browser, l: &Layout, pt: POINT) {
    // abas
    for (r, i) in &l.tabs {
        if in_rect(pt, *r) {
            // X de fechar?
            if pt.x > r.right - 24 {
                let id = b.tabs[*i].id;
                b.close_tab(id);
            } else {
                b.activate(*i);
            }
            return;
        }
    }
    // botoes
    for (r, code) in &l.btns {
        if !in_rect(pt, *r) { continue; }
        match *code {
            B_BACK => if let Some(t) = b.active_tab() { t.back(); }
            B_FWD => if let Some(t) = b.active_tab() { t.forward(); }
            B_RELOAD => if let Some(t) = b.active_tab() { t.reload(); }
            B_HOME => { let h = b.settings.home.clone(); navigate_active(b, &h); }
            B_FAV => toggle_favorite(b),
            B_DL => open_list_window(hwnd, 2),
            B_MENU => show_menu(hwnd, b),
            B_NEWTAB => b.open_tab("", false),
            B_SHIELD => {
                if let Some(t) = b.active_tab() {
                    let u = t.url.clone();
                    if !u.is_empty() {
                        adblock::toggle_site(&u);
                    }
                }
            }
            _ => {}
        }
        return;
    }
    // favoritos
    for (r, i) in &l.favs {
        if in_rect(pt, *r) {
            let favs = b.favs.clone();
            if let Some(f) = favs.get(*i) {
                let url = f.url.clone();
                b.open_tab(&url, false);
            }
            return;
        }
    }
    // barra de endereco -> foco
    if in_rect(pt, l.edit) {
        unsafe {
            if let Ok(e) = GetDlgItem(Some(hwnd), ID_EDIT) {
                let _ = SetFocus(Some(e));
            }
        }
    }
}

fn layout_controls(hwnd: HWND) {
    unsafe {
        let Some(b) = browser_ptr(hwnd).map(|p| &*p) else { return };
        let l = compute_layout(hwnd, b);
        if let Ok(e) = GetDlgItem(Some(hwnd), ID_EDIT) {
            let _ = SetWindowPos(e, None, l.edit.left, l.edit.top, l.edit.right - l.edit.left, l.edit.bottom - l.edit.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

fn subclass_edit(edit: HWND) {
    unsafe {
        let f: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT = edit_subclass_proc;
        let old = SetWindowLongPtrW(edit, GWLP_WNDPROC, f as usize as isize);
        let _ = SetWindowLongPtrW(edit, GWLP_USERDATA, old);
    }
}

unsafe extern "system" fn edit_subclass_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_KEYDOWN {
        let vk = wp.0 as u16;
        // repassa Ctrl+tecla para a janela principal (atalhos do navegador
        // funcionam mesmo com o foco na barra de endereco)
        let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0
            || (GetKeyState(VK_LCONTROL.0 as i32) as u16 & 0x8000) != 0
            || (GetKeyState(VK_RCONTROL.0 as i32) as u16 & 0x8000) != 0;
        if ctrl {
            let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0
                || (GetKeyState(VK_LSHIFT.0 as i32) as u16 & 0x8000) != 0
                || (GetKeyState(VK_RSHIFT.0 as i32) as u16 & 0x8000) != 0;
            let parent = GetAncestor(hwnd, GA_PARENT);
            let mut mods = 1u8;
            if shift { mods |= 2; }
            let _ = PostMessageW(Some(parent), WM_VZ_HOTKEY, WPARAM(vk as usize), LPARAM(mods as isize));
        }
        if vk == VK_RETURN.0 || vk == VK_ESCAPE.0 {
            let parent = GetAncestor(hwnd, GA_PARENT);
            let _ = PostMessageW(Some(parent), WM_VZ_HIDE_SUG, WPARAM(0), LPARAM(0));
        }
    }
    if msg == WM_KEYDOWN && (wp.0 as u16) == VK_RETURN.0 {
        let parent = GetAncestor(hwnd, GA_PARENT);
        let mut buf = [0u16; 1024];
        let n = SendMessageW(hwnd, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize))).0 as usize;
        let s = String::from_utf16_lossy(&buf[..n]);
        if !s.trim().is_empty() {
            post_string(parent, WM_VZ_NAVIGATE, s.trim().to_string());
        }
        return LRESULT(0);
    }
    if msg == WM_SETFOCUS {
        // seleciona todo o texto ao focar
        let _ = SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
    let old = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as usize;
    let proc: WNDPROC = std::mem::transmute(old);
    CallWindowProcW(proc, hwnd, msg, wp, lp)
}

// ---------------------------------------------------------------- atalho de teclado

fn handle_hotkey(hwnd: HWND, b: &mut Browser, vk: u16, mods: u8) {
    unsafe {
        if mods & 1 == 0 { return; } // so com Ctrl
        let shift = mods & 2 != 0;
        match vk {
            x if x == VK_T.0 as u16 => b.open_tab("", false),
            x if x == VK_W.0 as u16 => {
                if let Some(t) = b.active_tab() { let id = t.id; b.close_tab(id); }
            }
            x if x == VK_L.0 as u16 => {
                if let Ok(e) = GetDlgItem(Some(hwnd), ID_EDIT) {
                    let _ = SetFocus(Some(e));
                    let _ = SendMessageW(e, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                }
            }
            x if x == VK_R.0 as u16 => { if let Some(t) = b.active_tab() { t.reload(); } }
            x if x == VK_D.0 as u16 => toggle_favorite(b),
            x if x == VK_H.0 as u16 => open_list_window(hwnd, 1),
            x if x == VK_J.0 as u16 => open_list_window(hwnd, 2),
            x if x == VK_N.0 as u16 && shift => b.open_tab("", true),
            x if x == VK_OEM_PLUS.0 as u16 || x == VK_ADD.0 as u16 || x == (b'=' as u16) => zoom_by(b, 1),
            x if x == VK_OEM_MINUS.0 as u16 || x == VK_SUBTRACT.0 as u16 || x == (b'-' as u16) => zoom_by(b, -1),
            x if x == VK_OEM_4.0 as u16 || x == (b'0' as u16) => zoom_reset(b),
            x if x == VK_F.0 as u16 => show_find(hwnd, b),
            _ => {}
        }
    }
}

fn zoom_by(b: &mut Browser, dir: i32) {
    if let Some(t) = b.active_tab_mut() {
        if let Some(c) = &t.controller {
            unsafe {
                let mut z = 1.0f64;
                if c.ZoomFactor(&mut z).is_ok() {
                    let nz = ((z * 10.0).round() + dir as f64) / 10.0;
                    let _ = c.SetZoomFactor(nz.clamp(0.25, 5.0));
                }
            }
        }
    }
}

fn zoom_reset(b: &mut Browser) {
    if let Some(t) = b.active_tab_mut() {
        if let Some(c) = &t.controller {
            unsafe { let _ = c.SetZoomFactor(1.0); }
        }
    }
}

// ---------------------------------------------------------------- wnd proc

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            LRESULT(0)
        }
        WM_SIZE => {
            if let Some(b) = browser_ptr(hwnd) {
                let _ = InvalidateRect(Some(hwnd), None, true);
                layout_controls(hwnd);
                let r = (*b).content_rect();
                for t in &(*b).tabs {
                    if let Some(c) = &t.controller {
                        let _ = c.SetBounds(r);
                    }
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            if let Some(p) = browser_ptr(hwnd) {
                draw_chrome(hwnd, &*p);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = (wp.0 & 0xFFFF) as u16;
            if let Some(p) = browser_ptr(hwnd) {
                let mut mods = 0u8;
                if (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0
                    || (GetKeyState(VK_LCONTROL.0 as i32) as u16 & 0x8000) != 0
                    || (GetKeyState(VK_RCONTROL.0 as i32) as u16 & 0x8000) != 0 { mods |= 1; }
                if (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0
                    || (GetKeyState(VK_LSHIFT.0 as i32) as u16 & 0x8000) != 0
                    || (GetKeyState(VK_RSHIFT.0 as i32) as u16 & 0x8000) != 0 { mods |= 2; }
                handle_hotkey(hwnd, &mut *p, vk, mods);
            }
            LRESULT(0)
        }
        WM_VZ_HOTKEY => {
            // veio do AcceleratorKeyPressed do WebView2 (foco dentro da pagina)
            if let Some(p) = browser_ptr(hwnd) {
                handle_hotkey(hwnd, &mut *p, (wp.0 & 0xFFFF) as u16, lp.0 as u8);
            }
            LRESULT(0)
        }
        WM_XBUTTONDOWN => {
            // botoes extras do mouse: XBUTTON1=voltar, XBUTTON2=avancar
            let xb = ((wp.0 >> 16) & 0xffff) as u16;
            if let Some(p) = browser_ptr(hwnd) {
                if xb == 1 { if let Some(t) = (*p).active_tab() { t.back(); } }
                if xb == 2 { if let Some(t) = (*p).active_tab() { t.forward(); } }
            }
            LRESULT(0)
        }
        WM_VZ_HIDE_SUG => {
            hide_suggestions(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            hide_suggestions(hwnd);
            // coordenadas do clique vem no LPARAM (cliente)
            let pt = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
            if let Some(p) = browser_ptr(hwnd) {
                let l = compute_layout(hwnd, &*p);
                handle_click(hwnd, &mut *p, &l, pt);
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = lp.0 as *mut MINMAXINFO;
            (*mmi).ptMinTrackSize = POINT { x: MIN_W, y: MIN_H };
            // area util do monitor: maximizar nao cobre a barra de tarefas
            unsafe {
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
                    (*mmi).ptMaxPosition = POINT { x: mi.rcWork.left - mi.rcMonitor.left, y: mi.rcWork.top - mi.rcMonitor.top };
                    (*mmi).ptMaxSize = POINT { x: mi.rcWork.right - mi.rcWork.left, y: mi.rcWork.bottom - mi.rcWork.top };
                }
            }
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            // lembra tamanho e posicao ao fechar/mover
            if let Some(p) = browser_ptr(hwnd) {
                unsafe {
                    let mut wr = RECT::default();
                    let _ = GetWindowRect(hwnd, &mut wr);
                    let mut wp2 = POINT { x: wr.left, y: wr.top };
                    let mut ws = POINT { x: wr.right - wr.left, y: wr.bottom - wr.top };
                    let _ = ScreenToClient(hwnd, &mut wp2);
                    let _ = ScreenToClient(hwnd, &mut ws);
                    (*p).settings.win_x = wp2.x;
                    (*p).settings.win_y = wp2.y;
                    (*p).settings.win_w = ws.x;
                    (*p).settings.win_h = ws.y;
                    (*p).settings.win_max = IsZoomed(hwnd).as_bool();
                    store::save_settings(&(*p).settings);
                }
            }
            LRESULT(0)
        }
        WM_VZ_NAVIGATE => {
            let url = take_posted_string(lp);
            if let Some(p) = browser_ptr(hwnd) {
                navigate_active(&mut *p, &url);
            }
            LRESULT(0)
        }
        WM_VZ_FINDRESULT => {
            let s = take_posted_string(lp);
            set_find_count(hwnd, &s);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wp.0 & 0xffff) as i32;
            let code = ((wp.0 >> 16) & 0xffff) as u32;
            let hn = HWND(lp.0 as *mut core::ffi::c_void);
            let edit = GetDlgItem(Some(hwnd), ID_EDIT).unwrap_or_default();
            let sug = sug_list(hwnd);
            if !sug.is_invalid() && hn == sug {
                match code {
                    LBN_SELCHANGE | LBN_DBLCLK => {
                        let sel = SendMessageW(sug, LB_GETCURSEL, Some(WPARAM(0)), None).0 as i32;
                        if sel >= 0 {
                            if let Some(p) = browser_ptr(hwnd) {
                                pick_suggestion(hwnd, &mut *p, sel as usize);
                            }
                        }
                        hide_suggestions(hwnd);
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            if !edit.is_invalid() && hn == edit {
                match code {
                    EN_CHANGE => {
                        hide_find(hwnd);
                        if let Some(p) = browser_ptr(hwnd) {
                            show_suggestions(hwnd, &mut *p);
                        }
                    }
                    EN_SETFOCUS => {
                        hide_find(hwnd);
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            match id {
                ID_FINDEDIT if code == EN_CHANGE => {
                    if let Some(p) = browser_ptr(hwnd) {
                        find_exec(hwnd, &mut *p, true);
                    }
                    LRESULT(0)
                }
                ID_FINDPREV => {
                    if let Some(p) = browser_ptr(hwnd) { find_exec(hwnd, &mut *p, false); }
                    LRESULT(0)
                }
                ID_FINDNEXT => {
                    if let Some(p) = browser_ptr(hwnd) { find_exec(hwnd, &mut *p, true); }
                    LRESULT(0)
                }
                ID_FINDCLOSE => { hide_find(hwnd); LRESULT(0) }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }
        WM_VZ_OPEN_TAB => {
            let s = take_posted_string(lp);
            let mut it = s.splitn(2, '\u{1}');
            let priv_ = it.next().unwrap_or("0") == "1";
            let url = it.next().unwrap_or("").to_string();
            if let Some(p) = browser_ptr(hwnd) {
                (*p).open_tab(&url, priv_);
            }
            LRESULT(0)
        }
        WM_VZ_CLOSE_TAB => {
            if wp.0 == usize::MAX {
                unsafe { let _ = DestroyWindow(hwnd); }
            } else if let Some(p) = browser_ptr(hwnd) {
                (*p).close_tab(wp.0);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if let Some(p) = browser_ptr(hwnd) {
                (*p).shutdown();
            }
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0); }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------------------------------------------------------------- main

fn main() {
    // reabertura pos-update: espera o processo antigo morrer antes de
    // disputar o mutex de instancia unica
    if std::env::args().any(|a| a == "--vz-reopen") {
        std::thread::sleep(std::time::Duration::from_secs(6));
    }
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    adblock::init();

    unsafe {
        // instancia unica: se ja existe, traz a janela para frente
        let mtx = CreateMutexW(None, true, w!("VelozBrowserMutex"));
        if let Ok(h) = mtx {
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
                unsafe {
                    if let Ok(existing) = FindWindowW(w!("VelozBrowserMain"), PCWSTR::null()) {
                        if IsIconic(existing).as_bool() {
                            let _ = ShowWindow(existing, SW_RESTORE);
                        }
                        let _ = SetForegroundWindow(existing);
                    }
                }
                return;
            }
        }

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let hinst = HINSTANCE(hinst.0);
        let cls = w!("VelozBrowserMain");
        let icon = LoadIconW(Some(hinst), PCWSTR(1usize as *const u16)).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hIcon: icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: CreateSolidBrush(COLORREF(0x00FFFFFF)),
            lpszClassName: cls,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            log_error("RegisterClassExW falhou");
            return;
        }

        let title = wide("VelozBrowser");
        // restaura tamanho/posicao salvos (se validos)
        let saved = store::load_settings();
        let (x, y, w0, h0) = if saved.win_w >= MIN_W && saved.win_h >= MIN_H {
            (saved.win_x, saved.win_y, saved.win_w, saved.win_h)
        } else {
            (CW_USEDEFAULT, CW_USEDEFAULT, 1280, 800)
        };
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_APPWINDOW.0), cls, PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            x, y, w0, h0,
            None, None, Some(hinst), None,
        ) {
            Ok(h) => h,
            Err(e) => { log_error(&format!("CreateWindowExW: {e:?}")); return; }
        };

        // browser (cria ambientes WebView2; pode demorar na 1a vez)
        let browser = match Browser::new(hwnd) {
            Ok(b) => b,
            Err(e) => {
                log_error(&format!("Browser::new: {e}"));
                let _ = MessageBoxW(Some(hwnd), PCWSTR(wide(&format!("Falha ao iniciar o navegador:\n{e}")).as_ptr()), w!("VelozBrowser"), MB_ICONERROR);
                return;
            }
        };
        let bptr = Box::into_raw(Box::new(browser));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, bptr as isize);
        let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(icon.0 as isize)));

        // barra de endereco (filha)
        let edit = match CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_CLIENTEDGE.0), w!("EDIT"), PCWSTR::null(),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | ES_AUTOHSCROLL as u32),
            0, 0, 100, 20, Some(hwnd), Some(HMENU(ID_EDIT as usize as *mut core::ffi::c_void)), None, None,
        ) { Ok(h) => h, Err(_) => HWND::default() };
        subclass_edit(edit);
        let _ = SendMessageW(edit, WM_SETFONT, Some(WPARAM(make_font(13).0 as usize)), Some(LPARAM(1)));

        // lista suspensa de sugestoes (escondida ate digitar)
        let sug = match CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0), w!("LISTBOX"), PCWSTR::null(),
            WINDOW_STYLE(WS_CHILD.0 | WS_BORDER.0 | WS_VSCROLL.0),
            0, 0, 10, 10, Some(hwnd), Some(HMENU(ID_SUG as usize as *mut core::ffi::c_void)), None, None,
        ) { Ok(h) => h, Err(_) => HWND::default() };
        let _ = SendMessageW(sug, WM_SETFONT, Some(WPARAM(make_font(12).0 as usize)), Some(LPARAM(1)));
        let _ = ShowWindow(sug, SW_HIDE);

        // barra de busca na pagina (Ctrl+F), escondida
        let fe = match CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_CLIENTEDGE.0), w!("EDIT"), PCWSTR::null(),
            WINDOW_STYLE(WS_CHILD.0 | ES_AUTOHSCROLL as u32),
            0, 0, 200, 28, Some(hwnd), Some(HMENU(ID_FINDEDIT as usize as *mut core::ffi::c_void)), None, None,
        ) { Ok(h) => h, Err(_) => HWND::default() };
        let _ = SendMessageW(fe, WM_SETFONT, Some(WPARAM(make_font(12).0 as usize)), Some(LPARAM(1)));
        let mk_btn = |id: i32, label: &str, x: i32| {
            let t = wide(label);
            CreateWindowExW(
                WINDOW_EX_STYLE(0), w!("BUTTON"), PCWSTR(t.as_ptr()),
                WINDOW_STYLE(WS_CHILD.0 | BS_PUSHBUTTON as u32),
                x, 0, 30, 28, Some(hwnd), Some(HMENU(id as usize as *mut core::ffi::c_void)), None, None,
            ).unwrap_or_default()
        };
        let fp = mk_btn(ID_FINDPREV, "<", 0);
        let fnx = mk_btn(ID_FINDNEXT, ">", 0);
        let fc = mk_btn(ID_FINDCLOSE, "X", 0);
        let fcount = CreateWindowExW(
            WINDOW_EX_STYLE(0), w!("STATIC"), w!(""),
            WINDOW_STYLE(WS_CHILD.0), 0, 0, 40, 28, Some(hwnd),
            Some(HMENU(ID_FINDCOUNT as usize as *mut core::ffi::c_void)), None, None,
        ).unwrap_or_default();
        let _ = SendMessageW(fcount, WM_SETFONT, Some(WPARAM(make_font(11).0 as usize)), Some(LPARAM(1)));
        for h in [fe, fp, fnx, fc, fcount] { let _ = ShowWindow(h, SW_HIDE); }

        layout_controls(hwnd);

        // sessao anterior ou aba inicial
        let sess = store::load_session();
        if (*bptr).settings.restore_session && !sess.tabs.is_empty() {
            for t in sess.tabs.iter().take(12) {
                (*bptr).open_tab(&t.url, false);
            }
        } else {
            (*bptr).open_tab("", false);
        }

        let _ = ShowWindow(hwnd, if saved.win_max { SW_MAXIMIZE } else { SW_SHOW });
        let _ = UpdateWindow(hwnd);

        // update automatico em background (thread separada)
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(20));
            update::check_and_update();
        });

        // loop de mensagens
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }

        // limpeza
        if let Some(p) = browser_ptr(hwnd) {
            drop(Box::from_raw(p));
        }
    }
}
