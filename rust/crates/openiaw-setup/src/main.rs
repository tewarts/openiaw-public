//! The OpenIAW installer. One file carrying openiaw.exe, iaw-bench.exe and the user guide; it installs them for
//! the current Windows user only (no administrator rights) in %LOCALAPPDATA%\Programs\OpenIAW, adds a Start menu
//! entry and an entry in Settings > Apps, and copies itself there as uninstall.exe.
//!
//! ```text
//!     openiaw-setup.exe                         asks, installs, offers to open the program
//!     openiaw-setup.exe --uninstall             asks, removes the programs, the shortcut and the Apps entry
//!     openiaw-setup.exe --quiet --dir D --no-shortcuts   installs to D without asking or registering (for checks)
//! ```
//!
//! Settings (%USERPROFILE%\.marelli_iaw) and recordings (Documents\OpenIAW recordings) are never touched.

#![cfg_attr(not(test), windows_subsystem = "windows")]

use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const NAME: &str = "OpenIAW";
const PUBLISHER: &str = "OpenIAW";
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\OpenIAW";
const NO_WINDOW: u32 = 0x0800_0000;

const FILES: [(&str, &[u8]); 3] = [
    ("openiaw.exe", include_bytes!(concat!(env!("OUT_DIR"), "/openiaw.exe"))),
    ("iaw-bench.exe", include_bytes!(concat!(env!("OUT_DIR"), "/iaw-bench.exe"))),
    ("USER_GUIDE.md", include_bytes!(concat!(env!("OUT_DIR"), "/USER_GUIDE.md"))),
];

struct Options {
    quiet: bool,
    dir: PathBuf,
    shortcuts: bool,
    uninstall: bool,
}

/// Written last on install, checked before an uninstall deletes anything: only a folder this installer made is
/// ever emptied.
const MARKER: &str = "openiaw.install";

fn default_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|a| PathBuf::from(a).join("Programs").join(NAME))
}

/// A Windows program by its full path, never found through the current or the installer's own folder.
fn system(program: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join(program)
}

/// A PowerShell single-quoted string: every kind of single quote PowerShell accepts is doubled.
fn ps_quote(p: &Path) -> String {
    let mut out = String::from("'");
    for c in p.display().to_string().chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).display().to_string().to_lowercase();
    norm(a) == norm(b)
}

fn start_menu_link() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs\OpenIAW.lnk"))
}

fn say(o: &Options, level: MessageLevel, text: &str) {
    if o.quiet {
        println!("{text}");
    } else {
        MessageDialog::new().set_title(&format!("{NAME} {VERSION}")).set_level(level).set_description(text).show();
    }
}

fn ask(o: &Options, text: &str) -> bool {
    if o.quiet {
        return true;
    }
    matches!(
        MessageDialog::new()
            .set_title(&format!("{NAME} {VERSION}"))
            .set_level(MessageLevel::Info)
            .set_description(text)
            .set_buttons(MessageButtons::YesNo)
            .show(),
        MessageDialogResult::Yes
    )
}

fn run_hidden(program: &str, args: &[&str]) -> std::io::Result<bool> {
    Ok(Command::new(system(program)).args(args).creation_flags(NO_WINDOW).status()?.success())
}

const POWERSHELL: &str = r"WindowsPowerShell\v1.0\powershell.exe";

fn make_shortcut(link: &Path, target: &Path) -> std::io::Result<bool> {
    let script = format!(
        "$s = (New-Object -ComObject WScript.Shell).CreateShortcut({}); $s.TargetPath = {}; $s.WorkingDirectory = {}; \
         $s.Description = 'Weber-Marelli IAW diagnostics'; $s.Save()",
        ps_quote(link),
        ps_quote(target),
        ps_quote(target.parent().unwrap_or(Path::new(".")))
    );
    run_hidden(POWERSHELL, &["-NoProfile", "-NonInteractive", "-Command", &script])
}

fn register(dir: &Path) -> std::io::Result<bool> {
    let uninstall = format!("\"{}\" --uninstall", dir.join("uninstall.exe").display());
    let icon = dir.join("openiaw.exe").display().to_string();
    let location = dir.display().to_string();
    let size_kb = (FILES.iter().map(|(_, b)| b.len()).sum::<usize>() / 1024).to_string();
    let values: [(&str, &str, &str); 8] = [
        ("DisplayName", "REG_SZ", NAME),
        ("DisplayVersion", "REG_SZ", VERSION),
        ("Publisher", "REG_SZ", PUBLISHER),
        ("InstallLocation", "REG_SZ", &location),
        ("UninstallString", "REG_SZ", &uninstall),
        ("DisplayIcon", "REG_SZ", &icon),
        ("NoModify", "REG_DWORD", "1"),
        ("EstimatedSize", "REG_DWORD", &size_kb),
    ];
    let mut ok = true;
    for (name, kind, data) in values {
        ok &= run_hidden("reg.exe", &["add", UNINSTALL_KEY, "/v", name, "/t", kind, "/d", data, "/f"])?;
    }
    ok &= run_hidden("reg.exe", &["add", UNINSTALL_KEY, "/v", "NoRepair", "/t", "REG_DWORD", "/d", "1", "/f"])?;
    Ok(ok)
}

fn install(o: &Options) -> Result<(), String> {
    if let Some((name, _)) = FILES.iter().find(|(_, b)| b.is_empty()) {
        return Err(format!("This installer was built without {name} in it. Build openiaw and iaw-bench in release first."));
    }
    std::fs::create_dir_all(&o.dir).map_err(|e| format!("Could not make {}: {e}", o.dir.display()))?;
    for (name, bytes) in FILES {
        let path = o.dir.join(name);
        std::fs::write(&path, bytes).map_err(|e| {
            format!("Could not write {}: {e}\n\nIf OpenIAW is open, close it and run the installer again.", path.display())
        })?;
    }
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let uninstaller = o.dir.join("uninstall.exe");
    if me != uninstaller {
        std::fs::copy(&me, &uninstaller).map_err(|e| format!("Could not write {}: {e}", uninstaller.display()))?;
    }
    std::fs::write(o.dir.join(MARKER), VERSION).map_err(|e| format!("Could not write {}: {e}", o.dir.display()))?;
    if o.shortcuts {
        if let Some(link) = start_menu_link() {
            if !make_shortcut(&link, &o.dir.join("openiaw.exe")).unwrap_or(false) {
                say(o, MessageLevel::Warning, "The Start menu entry could not be made. The program is installed; open it from its folder.");
            }
        }
        if !register(&o.dir).unwrap_or(false) {
            say(o, MessageLevel::Warning, "The entry in Settings > Apps could not be made. To remove OpenIAW later, run uninstall.exe in its folder.");
        }
    }
    Ok(())
}

fn uninstall(o: &Options) -> Result<(), String> {
    if !o.dir.join(MARKER).is_file() {
        return Err(format!("{} is not a folder this installer made, so nothing was removed.", o.dir.display()));
    }
    // the programs first: if one is open, nothing else has been touched yet
    for (name, _) in FILES {
        let path = o.dir.join(name);
        if path.exists() {
            std::fs::remove_file(&path).map_err(|e| {
                format!("Could not remove {}: {e}\n\nIf OpenIAW is open, close it and try again.", path.display())
            })?;
        }
    }
    if o.shortcuts {
        if let Some(link) = start_menu_link() {
            let _ = std::fs::remove_file(link);
        }
        let _ = run_hidden("reg.exe", &["delete", UNINSTALL_KEY, "/f"]);
    }
    let _ = std::fs::remove_file(o.dir.join(MARKER));
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    if me.parent().is_some_and(|p| same_dir(p, &o.dir)) {
        // uninstall.exe is running: PowerShell removes it and the (then empty) folder once this program has ended.
        // Single-quoted strings: nothing in the path is expanded.
        let script = format!(
            "Start-Sleep -Seconds 2; Remove-Item -LiteralPath {} -Force; Remove-Item -LiteralPath {}",
            ps_quote(&me),
            ps_quote(&o.dir)
        );
        let _ = Command::new(system(POWERSHELL))
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .current_dir(std::env::temp_dir())
            .creation_flags(NO_WINDOW)
            .spawn();
    } else {
        let u = o.dir.join("uninstall.exe");
        if u.exists() {
            std::fs::remove_file(&u).map_err(|e| format!("Could not remove {}: {e}", u.display()))?;
        }
        let _ = std::fs::remove_dir(&o.dir);
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    let dir_arg = args
        .iter()
        .position(|a| a == "--dir")
        .and_then(|i| args.get(i + 1))
        .and_then(|d| std::path::absolute(d.replace('/', "\\")).ok());
    // uninstall.exe always uninstalls, so opening it from its folder never installs again
    let named_uninstall = std::env::current_exe()
        .ok()
        .and_then(|m| m.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case("uninstall.exe")))
        .unwrap_or(false);
    let uninstalling = has("--uninstall") || named_uninstall;
    // run as uninstall.exe from an install folder, the folder is where it sits
    let own = std::env::current_exe().ok().and_then(|m| m.parent().map(Path::to_path_buf)).filter(|p| p.join(MARKER).is_file());
    let Some(dir) = dir_arg.or(if uninstalling { own } else { None }).or_else(default_dir) else {
        MessageDialog::new().set_title(NAME).set_level(MessageLevel::Error).set_description("LOCALAPPDATA is not set, so there is no folder to install in. Give one with --dir.").show();
        return ExitCode::FAILURE;
    };
    let o = Options { quiet: has("--quiet"), dir, shortcuts: !has("--no-shortcuts"), uninstall: uninstalling };

    if o.uninstall {
        if !ask(&o, &format!("Remove {NAME} from {}?\n\nYour recordings and settings are kept.", o.dir.display())) {
            return ExitCode::SUCCESS;
        }
        return match uninstall(&o) {
            Ok(()) => {
                say(&o, MessageLevel::Info, &format!("{NAME} has been removed. Your recordings and settings are kept."));
                ExitCode::SUCCESS
            }
            Err(e) => {
                say(&o, MessageLevel::Error, &e);
                ExitCode::FAILURE
            }
        };
    }
    if !ask(
        &o,
        &format!(
            "Install {NAME} {VERSION} for this Windows user?\n\nIt goes in {}, with a Start menu entry. No administrator rights are needed, and it can be removed in Settings > Apps.",
            o.dir.display()
        ),
    ) {
        return ExitCode::SUCCESS;
    }
    match install(&o) {
        Ok(()) => {
            if o.quiet {
                println!("installed in {}", o.dir.display());
            } else if ask(&o, &format!("{NAME} {VERSION} is installed. Open it now?")) {
                let _ = Command::new(o.dir.join("openiaw.exe")).current_dir(&o.dir).spawn();
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            say(&o, MessageLevel::Error, &e);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_paths_cannot_end_the_string() {
        assert_eq!(ps_quote(Path::new(r"C:\Users\O'Neil\OpenIAW")), r"'C:\Users\O''Neil\OpenIAW'");
        // PowerShell also ends a string on the typographic quotes
        assert_eq!(ps_quote(Path::new("C:\\a\u{2019}b")), "'C:\\a\u{2019}\u{2019}b'");
        // nothing else is touched: $ and ` stay as they are inside single quotes
        assert_eq!(ps_quote(Path::new(r"C:\$env`x")), r"'C:\$env`x'");
    }

    #[test]
    fn uninstall_refuses_a_folder_it_did_not_make() {
        let dir = std::env::temp_dir().join(format!("openiaw-setup-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let keep = dir.join("openiaw.exe");
        std::fs::write(&keep, b"not ours").unwrap();
        let o = Options { quiet: true, dir: dir.clone(), shortcuts: false, uninstall: true };
        assert!(uninstall(&o).is_err());
        assert!(keep.exists(), "a file in a folder without the marker was removed");
        std::fs::remove_file(&keep).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
