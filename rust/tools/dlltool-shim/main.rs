//! dlltool for the windows-gnu toolchain on this laptop.
//!
//! Rust's raw-dylib imports (used by the windows crates under Slint) call `dlltool.exe`. The toolchain ships GNU
//! dlltool, but not the GNU assembler it needs. So this one program plays two parts, chosen by its own file name:
//!
//! - `dlltool.exe`: runs the toolchain's GNU dlltool, pointing it at `as.exe` beside this program;
//! - `as.exe`: assembles GNU dlltool's small .s files with Zig's clang (`zig cc -c`), which reads GAS syntax.
//!
//! Build (scripts/env.ps1 does this):  rustc -O tools/dlltool-shim/main.rs -o tools/bin/dlltool.exe, and a copy
//! as tools/bin/as.exe. Zig: the ZIG environment variable, else %USERPROFILE%\dev-tools\zig-x86_64-windows-0.14.1,
//! else zig on PATH. GNU dlltool: the GNU_DLLTOOL environment variable, else the one in the rustup toolchain.

use std::path::PathBuf;
use std::process::{Command, exit};

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

fn zig() -> PathBuf {
    if let Some(z) = std::env::var_os("ZIG") {
        return z.into();
    }
    let p = home().map(|h| h.join("dev-tools/zig-x86_64-windows-0.14.1/zig.exe"));
    p.filter(|p| p.is_file()).unwrap_or_else(|| "zig".into())
}

fn gnu_dlltool() -> PathBuf {
    if let Some(d) = std::env::var_os("GNU_DLLTOOL") {
        return d.into();
    }
    let rustup = std::env::var_os("RUSTUP_HOME").map(PathBuf::from).or_else(|| home().map(|h| h.join("dev-tools/rustup")));
    rustup
        .map(|r| r.join("toolchains/stable-x86_64-pc-windows-gnu/lib/rustlib/x86_64-pc-windows-gnu/bin/self-contained/dlltool.exe"))
        .unwrap_or_else(|| "dlltool-gnu.exe".into())
}

fn run(mut cmd: Command) -> ! {
    match cmd.status() {
        Ok(s) => exit(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("dlltool shim: could not run {:?} ({e})", cmd.get_program());
            exit(1);
        }
    }
}

fn main() {
    let me = std::env::current_exe().expect("own path");
    let stem = me.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if stem == "as" {
        // GNU dlltool calls: as [--64] -o out.o in.s
        let mut out = None;
        let mut inputs = Vec::new();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "-o" => out = it.next().cloned(),
                a if a.starts_with('-') => {} // --64 and the like: the target says it
                a => inputs.push(a.to_string()),
            }
        }
        let mut cmd = Command::new(zig());
        cmd.args(["cc", "-c", "-target", "x86_64-windows-gnu", "-x", "assembler"]).args(&inputs);
        if let Some(o) = out {
            cmd.args(["-o", &o]);
        }
        run(cmd);
    }
    let mut cmd = Command::new(gnu_dlltool());
    cmd.arg("-S").arg(me.with_file_name("as.exe")).args(&args);
    run(cmd);
}
