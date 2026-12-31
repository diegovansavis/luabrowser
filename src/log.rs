//! Log de erros discreto: %LOCALAPPDATA%\VelozBrowser\log.txt, so erros reais, teto 512 KB.

use std::fs;
use std::io::Write;
use std::path::PathBuf;

const MAX_LEN: u64 = 512 * 1024;

fn log_path() -> PathBuf {
    crate::store::data_dir().join("log.txt")
}

/// Limpa o log ao instalar/atualizar: erro da versão antiga não fica
/// parecendo erro da versão nova.
pub fn clear() {
    let _ = fs::remove_file(log_path());
}

pub fn error(msg: &str) {
    let p = log_path();
    if let Ok(meta) = fs::metadata(&p) {
        if meta.len() > MAX_LEN {
            // corta a metade antiga
            if let Ok(data) = fs::read(&p) {
                let half = data.len() / 2;
                let _ = fs::write(&p, &data[half..]);
            }
        }
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{} {}", chrono_now(), msg);
    }
}

fn chrono_now() -> String {
    // timestamp simples sem dependencia: segundos desde epoch + data local via SystemTime
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs();
    // converte para data/hora UTC aproximada (suficiente para log)
    let days = secs / 86400;
    let rem = secs % 86400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // algoritmo civil de Howard Hinnant
    let z = days as i64 + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dd = doy - (153 * mp + 2) / 5 + 1;
    let mm = if mp < 10 { mp + 3 } else { mp - 9 };
    let yy = if mm <= 2 { y + 1 } else { y };
    format!("{yy:04}-{mm:02}-{dd:02} {h:02}:{m:02}:{s:02}")
}
