fn main() {
    println!("cargo:rerun-if-changed=launcher.rc");
    println!("cargo:rerun-if-changed=../assets/endling.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var_os("CARGO_FEATURE_GUI").is_some()
    {
        embed_resource::compile("launcher.rc", embed_resource::NONE)
            .manifest_required()
            .expect("could not embed the Endling launcher icon");
    }
}
