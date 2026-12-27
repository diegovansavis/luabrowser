fn main() {
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("Assets/app.ico")
        .set("ProductName", "VelozBrowser")
        .set("FileDescription", "Navegador leve e rapido")
        .set("CompanyName", "VelozBrowser")
        .set("LegalCopyright", "VelozBrowser");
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
