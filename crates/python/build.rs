use std::path::Path;
use std::{env, fs, io};

const STUBS: &str = "stubs";

/// Hands the type stubs to maturin, which packs what the build leaves in its folder.
fn main() -> io::Result<()> {
    println!("cargo::rerun-if-changed={STUBS}");
    let out = env::var_os("OUT_DIR").expect("cargo names the folder of its build scripts");
    for stub in fs::read_dir(STUBS)? {
        let stub = stub?;
        fs::copy(stub.path(), Path::new(&out).join(stub.file_name()))?;
    }
    Ok(())
}
