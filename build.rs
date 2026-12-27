fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    export_filter();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "StinkerFin");
        res.set("FileDescription", "StinkerFin");
        res.compile().expect("embed the icon and version information");
    }
}

/// Lets mpv find the function in the app itself that adds a video filter, see `src/rtx`.
fn export_filter() {
    let env = |name| std::env::var(name).unwrap_or_default();
    if env("CARGO_CFG_TARGET_OS") != "windows" {
        println!("cargo:rustc-link-arg-bins=-Wl,--export-dynamic-symbol=getVSScriptAPI");
    } else if env("CARGO_CFG_TARGET_ENV") == "msvc" {
        println!("cargo:rustc-link-arg-bins=/EXPORT:getVSScriptAPI");
    } else {
        let list = std::path::Path::new(&env("OUT_DIR")).join("exports.def");
        std::fs::write(&list, "EXPORTS\n    getVSScriptAPI\n").expect("write the list of exports");
        println!("cargo:rustc-link-arg-bins={}", list.display());
    }
}
