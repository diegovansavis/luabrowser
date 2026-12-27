//! VelozBrowser - navegador leve baseado em WebView2 (Chromium da Microsoft).
//! Janela e chrome desenhados com Win32/GDI; cada aba e um controller WebView2.

mod store;
mod tab;
mod update;
mod log;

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

const TAB_H: i32 = 36;
const TOOL_H: i32 = 46;
const FAV_H: i32 = 30;
const MIN_W: i32 = 860;
const MIN_H: i32 = 540;
const ID_EDIT: i32 = 100;
const ID_LIST: i32 = 50;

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

fn rr(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

pub fn compute_layout(hwnd: HWND, b: &Browser) -> Layout {
    let mut rc = RECT::default();
    unsafe { let _ = GetClientRect(hwnd, &mut rc); }
    let w = rc.right - rc.left;
    let mut l = Layout { tabs: vec![], btns: vec![], favs: vec![], edit: RECT::default(), chrome_h: 0, content: RECT::default() };

    let n = b.tabs.len().max(1);
    let tab_w = ((w - 90) / n as i32).clamp(90, 220);
    let mut x = 8;
    for i in 0..b.tabs.len() {
        let r = rr(x, 4, tab_w.min(w - x - 46), TAB_H - 8);
        l.tabs.push((r, i));
        x += tab_w.min(w - x - 46) + 4;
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
    // downloads e menu a direita
    l.btns.push((rr(w - 76, ty + 8, 34, TOOL_H - 16), B_MENU));
    l.btns.push((rr(w - 110, ty + 8, 30, TOOL_H - 16), B_DL));

    // barra de endereco
    let edit_l = bx + 6;
    let edit_r = w - 122;
    l.edit = rr(edit_l, ty + 8, (edit_r - edit_l).max(60), TOOL_H - 16);

    let mut y = TAB_H + TOOL_H;
    let favs = &b.favs;
    if !favs.is_empty() {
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

        // fundo do chrome
        let bg = CreateSolidBrush(CLR_CHROME);
        let mut rc_all = RECT { left: 0, top: 0, right: l.content.right, bottom: l.chrome_h };
        let _ = FillRect(hdc, &rc_all, bg);
        let _ = DeleteObject(bg.into());

        // ---- faixa de abas
        let font_tab = make_font(12);
        for (i, (r, ti)) in l.tabs.iter().enumerate() {
            let active = i == b.active;
            let brush = CreateSolidBrush(if active { CLR_TAB_ACT } else { CLR_TAB });
            round_fill(hdc, *r, 8, brush);
            let _ = DeleteObject(brush.into());
            let title = if b.tabs[*ti].private { format!("Anon · {}", b.tabs[*ti].title) } else { b.tabs[*ti].title.clone() };
            // trunca manualmente
            let orig_len = title.len();
            let mut t = title;
            let maxw = (r.right - r.left) - 34;
            while !t.is_empty() && text_w_pub(&t, 12) > maxw { t.pop(); }
            if t.len() < orig_len { t.push('…'); }
            let mut tr = RECT { left: r.left + 10, top: r.top, right: r.right - 26, bottom: r.bottom };
            let old = set_font(hdc, font_tab);
            let _ = SetBkMode(hdc, TRANSPARENT);
            let _ = SetTextColor(hdc, if active { CLR_TEXT } else { CLR_TEXT_DIM });
            let mut wv = wide(&t);
            let _ = DrawTextW(hdc, &mut wv, &mut tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            let _ = SelectObject(hdc, old);
            // indicador de loading
            if b.tabs[*ti].loading {
                let dot = CreateSolidBrush(CLR_ACCENT);
                ell(hdc, r.right - 16, (r.top + r.bottom) / 2, 4, 4, dot);
                let _ = DeleteObject(dot.into());
            }
            // X de fechar
            txt(hdc, "×", rr(r.right - 22, r.top, 18, r.bottom - r.top), CLR_TEXT_DIM, 14, true, false);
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
                txt(hdc, g, *r, CLR_TEXT, 15, true, false);
            }
        }
        // botao + na faixa de abas
        if let Some((r, _)) = l.btns.iter().find(|(_, c)| *c == B_NEWTAB) {
            txt(hdc, "+", *r, CLR_TEXT, 18, true, true);
        }
        let _ = DeleteObject(font_ui.into());

        // ---- favoritos
        if !l.favs.is_empty() {
            let font_f = make_font(11);
            for (r, fi) in &l.favs {
                let favs = &b.favs;
                if let Some(f) = favs.get(*fi) {
                    let br = CreateSolidBrush(CLR_FAV);
                    round_fill(hdc, *r, 6, br);
                    let _ = DeleteObject(br.into());
                    let star = CreateSolidBrush(COLORREF(0x00E8A020));
                    ell(hdc, r.left + 12, (r.top + r.bottom) / 2, 4, 4, star);
                    let _ = DeleteObject(star.into());
                    let mut tr = RECT { left: r.left + 24, top: r.top, right: r.right - 6, bottom: r.bottom };
                    let old = set_font(hdc, font_f);
                    let _ = SetBkMode(hdc, TRANSPARENT);
                    let _ = SetTextColor(hdc, CLR_TEXT_DIM);
                    let mut wv = wide(&f.title);
                    let _ = DrawTextW(hdc, &mut wv, &mut tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                    let _ = SelectObject(hdc, old);
                }
            }
            let _ = DeleteObject(font_f.into());
        }

        // linha divisoria
        let pen = CreatePen(PS_SOLID, 1, CLR_TAB);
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

fn navigate_active(b: &mut Browser, url: &str) {
    let u = tab::normalize_url(url);
    if let Some(t) = b.active_tab_mut() {
        t.navigate(&u);
        t.url = u;
        refresh_chrome(b);
    }
}

fn toggle_favorite(b: &mut Browser) {
    let Some(t) = b.active_tab() else { return };
    if t.url.is_empty() { return; }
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
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(m, 21, "Configurações", MF_STRING);
        append_item(m, 22, "Limpar cookies e cache", MF_STRING);
        append_item(m, 23, "Apagar todos os dados", MF_STRING);
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(m, 30, "Sair", MF_STRING);

        let mut pt = POINT { x: 0, y: TOOL_H + TAB_H + 10 };
        let _ = ClientToScreen(hwnd, &mut pt);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y + 20, None, hwnd, None).0;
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

fn list_items(kind: i32) -> Vec<(String, String)> {
    // (rotulo, alvo)
    if kind == 1 {
        store::load_history().into_iter().map(|e| {
            let label = if e.title.is_empty() { e.url.clone() } else { format!("{}\n{}", e.title, e.url) };
            (label, e.url)
        }).collect()
    } else {
        store::load_downloads().into_iter().map(|e| {
            let name = std::path::Path::new(&e.file).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| e.file.clone());
            (format!("{}\n{}", name, e.file), e.file)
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
            let items = list_items(kind);
            let targets: Vec<String> = items.iter().map(|(_, t)| t.clone()).collect();
            let aux = Box::into_raw(Box::new(ListAux { kind, targets }));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, aux as isize);

            let lb = match CreateWindowExW(WINDOW_EX_STYLE(WS_EX_CLIENTEDGE.0), w!("LISTBOX"), PCWSTR::null(),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | LBS_NOTIFY as u32 | WS_VSCROLL.0 | LBS_NOINTEGRALHEIGHT as u32),
                10, 10, 530, 320, Some(hwnd), Some(HMENU(ID_LIST as usize as *mut core::ffi::c_void)), None, None) {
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
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wp.0 & 0xFFFF) as i32;
            let notif = ((wp.0 >> 16) & 0xFFFF) as i32;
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
                        store::clear_history();
                    } else {
                        let _ = std::process::Command::new("explorer").arg(store::downloads_dir()).spawn();
                    }
                    // recarrega lista
                    let lb = GetDlgItem(Some(hwnd), ID_LIST).unwrap_or_default();
                    let _ = SendMessageW(lb, LB_RESETCONTENT, Some(WPARAM(0)), None);
                    let items = list_items(kind);
                    for (label, _) in &items {
                        let wv = wide(label);
                        let _ = SendMessageW(lb, LB_ADDSTRING, Some(WPARAM(0)), Some(LPARAM(wv.as_ptr() as isize)));
                    }
                    (*aux).targets = items.iter().map(|(_, t)| t.clone()).collect();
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
const ID_SAVE: i32 = 20;
const ID_CANCEL: i32 = 21;
const ID_CLEAR: i32 = 22;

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
            CW_USEDEFAULT, CW_USEDEFAULT, 460, 330,
            Some(owner), None, Some(hinst), None,
        ) { Ok(h) => h, Err(_) => return };

        mk_static(hwnd, "Página inicial", rr(20, 18, 120, 20));
        let s = store::load_settings();
        let wvh = wide(&s.home);
        let _ = CreateWindowExW(WINDOW_EX_STYLE(WS_EX_CLIENTEDGE.0), w!("EDIT"), PCWSTR(wvh.as_ptr()),
            WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | ES_AUTOHSCROLL as u32), 20, 42, 400, 26,
            Some(hwnd), Some(HMENU(ID_HOME as usize as *mut core::ffi::c_void)), None, None);

        let mut y = 84;
        for (id, label, val) in [(ID_RESTORE, "Restaurar abas ao abrir", s.restore_session), (ID_DNT, "Não rastrear (privacidade)", s.do_not_track), (ID_POPUPS, "Bloquear pop-ups", s.block_popups)] {
            let wvl = wide(label);
            let cb = match CreateWindowExW(WINDOW_EX_STYLE::default(), w!("BUTTON"), PCWSTR(wvl.as_ptr()),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | BS_AUTOCHECKBOX as u32), 20, y, 300, 24,
                Some(hwnd), Some(HMENU(id as usize as *mut core::ffi::c_void)), None, None) {
                Ok(h) => h, Err(_) => continue,
            };
            let _ = SendMessageW(cb, BM_SETCHECK, Some(WPARAM((if val { BST_CHECKED.0 } else { BST_UNCHECKED.0 }) as usize)), None);
            y += 32;
        }
        mk_button(hwnd, "Salvar", ID_SAVE, rr(20, 220, 110, 34));
        mk_button(hwnd, "Cancelar", ID_CANCEL, rr(140, 220, 110, 34));
        mk_button(hwnd, "Apagar dados de navegação", ID_CLEAR, rr(270, 220, 180, 34));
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
                    let e = GetDlgItem(Some(hwnd), ID_HOME).unwrap_or_default();
                    let mut buf = [0u16; 512];
                    let _ = SendMessageW(e, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize)));
                    let home = String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]);
                    if !home.trim().is_empty() { s.home = home.trim().to_string(); }
                    for (cid, field) in [(ID_RESTORE, 0u8), (ID_DNT, 1), (ID_POPUPS, 2)] {
                        let cb = GetDlgItem(Some(hwnd), cid).unwrap_or_default();
                        let chk = SendMessageW(cb, BM_GETCHECK, None, None).0 == BST_CHECKED.0 as isize;
                        match field {
                            0 => s.restore_session = chk,
                            1 => s.do_not_track = chk,
                            _ => s.block_popups = chk,
                        }
                    }
                    store::save_settings(&s);
                    // aplica no navegador
                    let owner = GetAncestor(hwnd, GA_PARENT);
                    if let Some(b) = browser_ptr(owner) {
                        (*b).settings = s;
                        refresh_chrome(&mut *b);
                    }
                    let _ = DestroyWindow(hwnd);
                }
                ID_CANCEL => { let _ = DestroyWindow(hwnd); }
                ID_CLEAR => {
                    let owner = GetAncestor(hwnd, GA_PARENT);
                    if let Some(b) = browser_ptr(owner) {
                        clear_data(&mut *b, true);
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
        WM_LBUTTONDOWN => {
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
            LRESULT(0)
        }
        WM_VZ_NAVIGATE => {
            let url = take_posted_string(lp);
            if let Some(p) = browser_ptr(hwnd) {
                navigate_active(&mut *p, &url);
            }
            LRESULT(0)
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
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };

    unsafe {
        // instancia unica
        let mtx = CreateMutexW(None, true, w!("VelozBrowserMutex"));
        if let Ok(h) = mtx {
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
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
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_APPWINDOW.0), cls, PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW & !WS_MAXIMIZEBOX,
            CW_USEDEFAULT, CW_USEDEFAULT, 1280, 800,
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

        let _ = ShowWindow(hwnd, SW_SHOW);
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
