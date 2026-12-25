//! Embed the application and tray icons into the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=assets/IrisPick.rc");
    println!("cargo:rerun-if-changed=assets/IrisPick.ico");
    println!("cargo:rerun-if-changed=assets/IrisPick-tray.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/IrisPick.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("compile IrisPick Windows resources");
    }
}
