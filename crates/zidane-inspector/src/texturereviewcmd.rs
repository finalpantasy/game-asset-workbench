use crate::relayoutjob::tool_script;
use std::{
    ffi::OsString,
    process::{Command, ExitCode},
};

pub const USAGE: &str = "  gaw lens uv MODEL.glb [--atlas NAME] [--probe X,Y] [--out-dir NEW]
      Audit UV folds, stretch, padding, and texel ownership.
  gaw distance review CAPTURES.json --out NEW
      Check detail retention, excess texture noise, and shimmer in registered captures.
      Both commands accept --python PATH. See tools/lens/requirements.txt for dependencies.";

pub fn run(command: &str, args: &[String]) -> ExitCode {
    let script = tool_script(if command == "lens" {
        "lens/lens.py"
    } else {
        "texture_review/scene_distance.py"
    });
    let mut python = std::env::var_os("GAW_PYTHON")
        .unwrap_or_else(|| OsString::from(if cfg!(windows) { "python" } else { "python3" }));
    let mut passthrough = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--python" {
            let Some(program) = args.next().filter(|arg| !arg.starts_with("--")) else {
                eprintln!("--python needs the path to a Python executable");
                return ExitCode::from(2);
            };
            python = OsString::from(program);
        } else {
            passthrough.push(arg);
        }
    }
    let mut child = Command::new(&python);
    child.arg("-B").arg(script).args(passthrough);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        child.creation_flags(0x0000_4000); // BELOW_NORMAL_PRIORITY_CLASS
    }
    match child.status() {
        Ok(status) => ExitCode::from(
            status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .unwrap_or(1),
        ),
        Err(error) => {
            eprintln!(
                "Could not run {}: {error}. Set --python to an interpreter with the review dependencies.",
                python.to_string_lossy()
            );
            ExitCode::FAILURE
        }
    }
}
