fn decode_base64(input: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut acc: u32 = 0;
    let mut bits = 0;
    for b in input.bytes() {
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => continue,
        } as u32;
        acc = (acc << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

fn main() {
    println!("cargo:rerun-if-changed=Assets/app.ico.b64");
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let encoded = std::fs::read_to_string("Assets/app.ico.b64").unwrap_or_default();
    let icon_path = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("app.ico");
    let icon_bytes = decode_base64(&encoded);
    let _ = std::fs::write(&icon_path, &icon_bytes);
    // O fluxo de release compila antes do instalador: atualizar o .ico da
    // pasta Assets faz o instalador usar o mesmo icone novo do executavel.
    let _ = std::fs::write("Assets/app.ico", &icon_bytes);
    if let Ok(png_encoded) = std::fs::read_to_string("Assets/app.png.b64") {
        let _ = std::fs::write("Assets/app.png", decode_base64(&png_encoded));
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon(&icon_path.to_string_lossy())
        .set("ProductName", "Lua Browser")
        .set("FileDescription", "Navegador leve e rapido")
        .set("CompanyName", "Lua Browser")
        .set("LegalCopyright", "Lua Browser");
    let v: u64 = {
        let p: Vec<u64> = env!("CARGO_PKG_VERSION").split('.').filter_map(|s| s.parse().ok()).collect();
        (p.first().copied().unwrap_or(0) << 48)
            | (p.get(1).copied().unwrap_or(0) << 32)
            | (p.get(2).copied().unwrap_or(0) << 16)
    };
    res.set_version_info(winresource::VersionInfo::PRODUCTVERSION, v)
        .set_version_info(winresource::VersionInfo::FILEVERSION, v);
    if let Err(e) = res.compile() {
        println!("cargo:warning=winresource: {e}");
    }
}
