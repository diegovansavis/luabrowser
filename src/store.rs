//! Dados locais do VelozBrowser: favoritos, historico, downloads e ajustes.
//! Tudo em %LOCALAPPDATA%\VelozBrowser\ como JSON simples.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn data_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
    let d = PathBuf::from(base).join("VelozBrowser");
    let _ = fs::create_dir_all(&d);
    d
}

pub fn udf_dir() -> PathBuf {
    data_dir().join("webview2-udf")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(name: &str) -> T {
    let p = data_dir().join(name);
    fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write_json<T: Serialize>(name: &str, v: &T) {
    let p = data_dir().join(name);
    if let Ok(s) = serde_json::to_string_pretty(v) {
        let _ = fs::write(&p, s);
    }
}

// ---------------------------------------------------------------- favoritos

#[derive(Clone, Serialize, Deserialize)]
pub struct Favorite {
    pub title: String,
    pub url: String,
}

pub fn load_favorites() -> Vec<Favorite> {
    read_json("favorites.json")
}

pub fn save_favorites(f: &[Favorite]) {
    write_json("favorites.json", &f);
}

// ---------------------------------------------------------------- historico

#[derive(Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub ts: u64,
}

pub fn add_history(url: &str, title: &str) {
    if url.is_empty() || url.starts_with("about:") || url.starts_with("data:") {
        return;
    }
    let mut h: Vec<HistoryEntry> = read_json("history.json");
    // evita duplicar a mesma url seguida
    if h.first().map(|e| e.url == url).unwrap_or(false) {
        return;
    }
    h.insert(0, HistoryEntry { url: url.into(), title: title.into(), ts: now() });
    h.truncate(2000);
    write_json("history.json", &h);
}

pub fn load_history() -> Vec<HistoryEntry> {
    read_json("history.json")
}

pub fn clear_history() {
    let _ = fs::remove_file(data_dir().join("history.json"));
}

// ---------------------------------------------------------------- downloads

#[derive(Clone, Serialize, Deserialize)]
pub struct DownloadEntry {
    pub file: String,
    pub url: String,
    pub ts: u64,
}

pub fn add_download(file: &str, url: &str) {
    let mut d: Vec<DownloadEntry> = read_json("downloads.json");
    d.insert(0, DownloadEntry { file: file.into(), url: url.into(), ts: now() });
    d.truncate(500);
    write_json("downloads.json", &d);
}

pub fn load_downloads() -> Vec<DownloadEntry> {
    read_json("downloads.json")
}

pub fn downloads_dir() -> PathBuf {
    let custom = read_json::<Settings>("settings.json").downloads_dir;
    let d = if custom.trim().is_empty() {
        PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Downloads").join("VelozBrowser")
    } else {
        PathBuf::from(custom.trim())
    };
    let _ = std::fs::create_dir_all(&d);
    d
}

// ---------------------------------------------------------------- downloads ao vivo
// progresso dos downloads em andamento nesta sessao (memoria, some ao fechar)

use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Clone, Copy, Default)]
pub struct DlState {
    pub received: i64,
    pub total: i64,
    pub state: i32, // 0=andando 1=pausado 2=concluido 3=cancelado/interrompido
}

static DL: Mutex<Option<HashMap<String, DlState>>> = Mutex::new(None);

fn dl_map() -> std::sync::MutexGuard<'static, Option<HashMap<String, DlState>>> {
    DL.lock().unwrap()
}

pub fn dl_set(path: &str, received: i64, total: i64, state: i32) {
    let mut g = dl_map();
    let m = g.get_or_insert_with(HashMap::new);
    m.insert(path.to_string(), DlState { received, total, state });
}

pub fn dl_get(path: &str) -> Option<DlState> {
    dl_map().as_ref().and_then(|m| m.get(path).copied())
}

/// Quantos downloads estao em andamento agora (state 0 = in progress).
/// Usado pela atualizacao automatica para nao fechar no meio de um download.
pub fn dl_active_count() -> usize {
    dl_map().as_ref().map(|m| m.values().filter(|s| s.state == 0).count()).unwrap_or(0)
}

pub fn clear_downloads() {
    let _ = fs::remove_file(data_dir().join("downloads.json"));
    if let Some(m) = dl_map().as_mut() { m.clear(); }
}

/// Texto curto do estado para a lista de downloads.
pub fn dl_label(path: &str) -> String {
    fn mb(n: i64) -> String {
        if n >= 1 << 20 { format!("{:.1} MB", n as f64 / (1 << 20) as f64) }
        else if n > 0 { format!("{} KB", n / 1024) }
        else { String::new() }
    }
    match dl_get(path) {
        Some(s) if s.state == 0 && s.total > 0 => {
            let pct = (s.received * 100 / s.total).max(1);
            let sz = mb(s.received);
            if sz.is_empty() { format!("{pct}%") } else { format!("{pct}% · {sz}") }
        }
        Some(s) if s.state == 0 => "baixando…".into(),
        Some(s) if s.state == 1 => "pausado".into(),
        Some(s) if s.state == 2 => "concluido".into(),
        Some(_) => "interrompido".into(),
        None => String::new(),
    }
}

// ---------------------------------------------------------------- ajustes

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    pub home: String,
    pub restore_session: bool,
    pub do_not_track: bool,
    pub block_popups: bool,
    #[serde(default)]
    pub win_x: i32,
    #[serde(default)]
    pub win_y: i32,
    #[serde(default)]
    pub win_w: i32,
    #[serde(default)]
    pub win_h: i32,
    #[serde(default)]
    pub win_max: bool,
    #[serde(default = "default_search")]
    pub search_engine: String,
    #[serde(default = "yes")]
    pub show_favbar: bool,
    #[serde(default)]
    pub theme: i32, // 0=sistema, 1=claro, 2=escuro
    #[serde(default = "default_zoom")]
    pub zoom_default: f64,
    #[serde(default = "yes")]
    pub adblock: bool,
    #[serde(default)]
    pub adblock_off: Vec<String>,
    #[serde(default)]
    pub downloads_dir: String,
}

fn default_search() -> String { "https://www.google.com/search?q={q}".into() }
fn default_zoom() -> f64 { 1.0 }
fn yes() -> bool { true }

impl Default for Settings {
    fn default() -> Self {
        Self {
            home: "https://www.google.com/".into(),
            restore_session: true,
            do_not_track: false,
            block_popups: false,
            win_x: 0,
            win_y: 0,
            win_w: 0,
            win_h: 0,
            win_max: false,
            search_engine: default_search(),
            show_favbar: true,
            theme: 0,
            zoom_default: 1.0,
            adblock: true,
            adblock_off: Vec::new(),
            downloads_dir: String::new(),
        }
    }
}

pub fn load_settings() -> Settings {
    read_json("settings.json")
}

pub fn save_settings(s: &Settings) {
    write_json("settings.json", s);
}

// ---------------------------------------------------------------- sessoes
// Abas abertas na ultima saida (restore_session).

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Session {
    pub tabs: Vec<SessionTab>,
    /// Aba que estava ativa ao fechar (volta nela ao reabrir/atualizar).
    #[serde(default)]
    pub active: usize,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SessionTab {
    pub url: String,
    pub title: String,
}

pub fn save_session(tabs: &[SessionTab], active: usize) {
    write_json("session.json", &Session { tabs: tabs.to_vec(), active });
}

/// Marca de reinício por atualização: reabre as abas mesmo se a opção
/// "abrir com as abas da última vez" estiver desligada.
pub fn mark_update_restart() {
    let _ = fs::write(data_dir().join("update-restart.flag"), "1");
}

pub fn take_update_restart() -> bool {
    let p = data_dir().join("update-restart.flag");
    let existed = p.exists();
    if existed {
        let _ = fs::remove_file(&p);
    }
    existed
}

pub fn load_session() -> Session {
    read_json("session.json")
}
