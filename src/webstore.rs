//! Instalação direta da Chrome Web Store no Lua Browser.
//!
//! O WebView2 só instala extensão descompactada (pasta com
//! manifest.json). Então o Lua baixa o pacote oficial (.crx) do
//! servidor de atualização do Google pelo ID da loja, tira o cabeçalho
//! assinado, descompacta numa pasta própria, mostra as permissões
//! declaradas e só instala com o sim da pessoa. Sem fingir ser Chrome.

use std::path::{Path, PathBuf};

use crate::store;
use crate::update;

pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

fn u32le(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// Onde o ZIP começa dentro do CRX. CRX3: magia + versão + tamanho do
/// cabeçalho. CRX2: magia + versão + chave pública + assinatura.
pub fn crx_zip_offset(b: &[u8]) -> Option<usize> {
    if b.len() < 16 || &b[0..4] != b"Cr24" {
        return None;
    }
    match u32le(b, 4)? {
        3 => 12usize.checked_add(u32le(b, 8)?),
        2 => 16usize.checked_add(u32le(b, 8)?)?.checked_add(u32le(b, 12)?),
        _ => None,
    }
    .filter(|off| *off < b.len())
}

/// Descompacta o CRX usando o tar.exe que já vem no Windows
/// (bsdtar lê ZIP e não extrai para fora da pasta destino).
/// `_metadata` (assinatura da loja) é apagado depois: o WebView2
/// recusa arquivo/pasta começando com `_`, reservado do sistema.
pub fn extract_crx(bytes: &[u8], dest: &Path) -> Result<(), String> {
    let off = crx_zip_offset(bytes).ok_or("Pacote da loja inválido.")?;
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let zip_path = dest.with_extension("zip");
    std::fs::write(&zip_path, &bytes[off..]).map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new("tar.exe");
    cmd.arg("-xf").arg(&zip_path).arg("-C").arg(dest);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let status = cmd.status();
    let _ = std::fs::remove_file(&zip_path);
    match status {
        Ok(s) if s.success() => {}
        _ => return Err("Não consegui descompactar a extensão.".into()),
    }
    let _ = std::fs::remove_dir_all(dest.join("_metadata"));
    let _ = std::fs::remove_dir_all(dest.join("__MACOSX"));
    if !dest.join("manifest.json").is_file() {
        return Err("A extensão baixada não tem manifest.json.".into());
    }
    Ok(())
}

fn manifest_json(folder: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(folder.join("manifest.json")).ok()?).ok()
}

/// Nome legível, resolvendo __MSG_chave__ nos locales da extensão.
pub fn manifest_name(folder: &Path) -> String {
    let Some(v) = manifest_json(folder) else { return "Extensão".into() };
    let raw = v.get("name").and_then(|x| x.as_str()).unwrap_or("Extensão").trim().to_string();
    let Some(key) = raw.strip_prefix("__MSG_").and_then(|s| s.strip_suffix("__")) else {
        return if raw.is_empty() { "Extensão".into() } else { raw };
    };
    let default_locale = v.get("default_locale").and_then(|x| x.as_str()).unwrap_or("en");
    for loc in ["pt_BR", "pt", default_locale, "en"] {
        let path = folder.join("_locales").join(loc).join("messages.json");
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(msgs) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(name) = msgs.get(key).and_then(|m| m.get("message")).and_then(|m| m.as_str()) {
                    if !name.trim().is_empty() {
                        return name.trim().to_string();
                    }
                }
            }
        }
    }
    "Extensão".into()
}

/// Permissões declaradas, em texto curto para a janela de confirmação.
pub fn manifest_permissions(folder: &Path) -> Vec<String> {
    let Some(v) = manifest_json(folder) else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    for key in ["permissions", "host_permissions", "optional_permissions", "optional_host_permissions"] {
        if let Some(arr) = v.get(key).and_then(|x| x.as_array()) {
            for item in arr {
                if let Some(t) = item.as_str() {
                    if !out.iter().any(|x| x == t) {
                        out.push(t.to_string());
                    }
                }
            }
        }
    }
    // scripts que rodam nas páginas também são acesso relevante
    if let Some(arr) = v.get("content_scripts").and_then(|x| x.as_array()) {
        for cs in arr {
            if let Some(matches) = cs.get("matches").and_then(|x| x.as_array()) {
                for m in matches {
                    if let Some(t) = m.as_str() {
                        let label = format!("páginas {t}");
                        if !out.contains(&label) {
                            out.push(label);
                        }
                    }
                }
            }
        }
    }
    out.truncate(14);
    out
}

pub fn store_dir(id: &str) -> PathBuf {
    store::data_dir().join("extensions-store").join(id)
}

/// Baixa o pacote oficial e descompacta numa pasta temporária.
/// Quem chama mostra as permissões e só move para o lugar definitivo
/// depois do sim. Roda fora da thread da janela.
pub fn download_and_stage(id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err("ID de extensão inválido.".into());
    }
    let url = format!(
        "https://clients2.google.com/service/update2/crx?response=redirect&os=win&arch=x64&os_arch=x86-64&prod=chromecrx&prodversion=140.0.0.0&acceptformat=crx3,crx2&x=id%3D{id}%26installsource%3Dondemand%26uc"
    );
    let bytes = update::http_get(&url, 64 * 1024 * 1024)
        .map_err(|e| format!("Não consegui baixar da Chrome Web Store ({e}). Confira a internet e tente de novo."))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let staging = store::data_dir()
        .join("extensions-store")
        .join(format!(".staging-{id}-{}-{stamp}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    if let Err(e) = extract_crx(&bytes, &staging) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    Ok(staging)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_da_loja_valido() {
        assert!(valid_id("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
        assert!(valid_id("abcdefghijklmnopabcdefghijklmnop"));
        assert!(!valid_id("curto"));
        assert!(!valid_id("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"));
        assert!(!valid_id("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"));
    }

    #[test]
    fn cabecalho_crx3_e_crx2() {
        let mut crx3 = b"Cr24".to_vec();
        crx3.extend(3u32.to_le_bytes());
        crx3.extend(10u32.to_le_bytes());
        crx3.extend([0u8; 10]);
        crx3.extend(b"PK\x03\x04resto");
        assert_eq!(crx_zip_offset(&crx3), Some(22));
        let mut crx2 = b"Cr24".to_vec();
        crx2.extend(2u32.to_le_bytes());
        crx2.extend(5u32.to_le_bytes());
        crx2.extend(7u32.to_le_bytes());
        crx2.extend([0u8; 12]);
        crx2.extend(b"PK\x03\x04resto");
        assert_eq!(crx_zip_offset(&crx2), Some(28));
        assert_eq!(crx_zip_offset(b"PK\x03\x04sem magia"), None);
        assert_eq!(crx_zip_offset(b"Cr24"), None);
    }
}
