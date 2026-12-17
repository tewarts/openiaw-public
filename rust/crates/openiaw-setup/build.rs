//! Puts the release programs and the user guide into the installer. Build them first:
//! `cargo build --release -p openiaw -p iaw-bench`, then `cargo build --release -p openiaw-setup`.
//! Without them the installer is built empty and says so when run.

use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    for (from, to) in [
        ("target/release/openiaw.exe", "openiaw.exe"),
        ("target/release/iaw-bench.exe", "iaw-bench.exe"),
        ("docs/USER_GUIDE.md", "USER_GUIDE.md"),
    ] {
        let src = root.join(from);
        println!("cargo:rerun-if-changed={}", src.display());
        let bytes = std::fs::read(&src).unwrap_or_default();
        if bytes.is_empty() {
            println!("cargo:warning=openiaw-setup: {} is missing; this installer will refuse to install", src.display());
        }
        std::fs::write(out.join(to), bytes).unwrap();
    }
}
