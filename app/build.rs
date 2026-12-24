//! Puts the icon and version details into the Windows .exe.
use std::path::PathBuf;
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=icon.ico");
    if env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let numbers = version.replace('.', ",") + ",0";
    let details = fs::read_to_string("app.rc").expect("app.rc is here");
    let details = details.replace("{version}", &version);
    let details = details.replace("{numbers}", &numbers);

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::copy("icon.ico", out.join("icon.ico")).expect("the icon can be copied");
    fs::write(out.join("app.rc"), details).expect("the details can be saved");
    embed_resource::compile_for(out.join("app.rc"), ["chvox"], embed_resource::NONE)
        .manifest_optional()
        .expect("the icon and version details compile");
}
