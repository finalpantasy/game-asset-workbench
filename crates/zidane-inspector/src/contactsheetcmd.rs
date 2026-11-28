use crate::Args;
use std::process::Command;

pub fn run(args: &Args) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("locating gaw: {e}"))?;
    let mut child = Command::new(if cfg!(windows) { "python" } else { "python3" });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        child.creation_flags(0x0800_4000); // no console window, below normal priority
    }
    let status = child
        .arg("-c")
        .arg(include_str!("../../../tools/contact_sheet.py"))
        .args(&args.0)
        .arg("--gaw")
        .arg(exe)
        .status()
        .map_err(|e| format!("could not start Python 3 for contact-sheet: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("contact-sheet exited with {status}"))
    }
}
