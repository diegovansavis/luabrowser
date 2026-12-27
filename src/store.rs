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
    let d = PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Downloads").join("VelozBrowser");
    let _ = fs::create_dir_all(&d);
    d
}

// ---------------------------------------------------------------- ajustes

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    pub home: String,
    pub restore_session: bool,
    pub do_not_track: bool,
    pub block_popups: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            home: "https://www.google.com".into(),
            restore_session: true,
            do_not_track: false,
            block_popups: false,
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
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SessionTab {
    pub url: String,
    pub title: String,
}

pub fn save_session(tabs: &[SessionTab]) {
    write_json("session.json", &Session { tabs: tabs.to_vec() });
}

pub fn load_session() -> Session {
    read_json("session.json")
}
