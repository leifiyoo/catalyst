fn main() {
    println!("cargo:rerun-if-changed=build/icon.ico");
    println!("cargo:rerun-if-changed=rust/catalyst.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // GPUI builds and lays out view trees on the native main thread.
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg-bin=catalyst=/STACK:8388608");
        }
        embed_resource::compile("rust/catalyst.rc", embed_resource::NONE)
            .manifest_required()
            .expect("compile Catalyst's Windows icon");
    }
}
