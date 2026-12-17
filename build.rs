// Incrusta el ícono de olloView en el .exe de Windows. El ícono se dibuja aquí mismo
// con el mismo código del logo (src/logo_raster.rs), sin archivos de imagen.

#[path = "src/logo_raster.rs"]
#[allow(dead_code)]
mod logo_raster;

fn main() {
    println!("cargo:rerun-if-changed=src/logo_raster.rs");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let icon = out.join("olloview.ico");
    std::fs::write(&icon, logo_raster::ico(&[16, 20, 24, 32, 40, 48, 64, 256]))
        .expect("no se pudo escribir el ícono");
    let mut res = winresource::WindowsResource::new();
    res.set_icon(icon.to_str().expect("ruta del ícono"));
    res.set("FileDescription", "olloView");
    res.set("ProductName", "olloView");
    if let Err(e) = res.compile() {
        // Sin el compilador de recursos de Windows el .exe sale sin ícono, pero compila.
        println!("cargo:warning=No se pudo incrustar el ícono: {e}");
    }
}
