use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/lapidrive.ico");

    let ico_path = Path::new("assets/lapidrive.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") && ico_path.exists() {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().unwrap());
        res.set("ProductName", "LapiDrive");
        res.set("FileDescription", "LapiDrive - Cliente OneDrive ligero en Rust");
        let _ = res.compile();
    }
}
