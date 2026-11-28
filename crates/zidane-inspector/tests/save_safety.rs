use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!("gaw-save-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&p).unwrap(); Self(p)
    }
}
impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
fn minimal_glb() -> Vec<u8> {
    let mut json = br#"{"asset":{"version":"2.0"}}"#.to_vec();
    while json.len() % 4 != 0 { json.push(b' '); }
    let mut bytes = b"glTF".to_vec();
    bytes.extend_from_slice(&2u32.to_le_bytes());
    bytes.extend_from_slice(&((20 + json.len()) as u32).to_le_bytes());
    bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0x4e4f534au32.to_le_bytes());
    bytes.extend(json); bytes
}
#[test]
fn roundtrip_never_replaces_an_existing_output() {
    let dir = Temp::new();
    let input = dir.0.join("input.glb"); let output = dir.0.join("only-copy.glb");
    std::fs::write(&input, minimal_glb()).unwrap();
    std::fs::write(&output, b"irreplaceable").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_gaw")).env_remove("GAW_PROJECT")
        .arg("roundtrip").arg(&input).arg("--project").arg(&dir.0).arg("--out").arg(&output).output().unwrap();
    assert!(!out.status.success(), "existing output was accepted");
    assert_eq!(std::fs::read(&output).unwrap(), b"irreplaceable");
}
#[test]
fn roundtrip_writes_a_new_file_and_preserves_input() {
    let dir = Temp::new();
    let input = dir.0.join("input.glb"); let output = dir.0.join("new.glb");
    let bytes = minimal_glb(); std::fs::write(&input, &bytes).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_gaw")).env_remove("GAW_PROJECT")
        .arg("roundtrip").arg(&input).arg("--project").arg(&dir.0).arg("--out").arg(&output).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read(&input).unwrap(), bytes);
    assert_eq!(std::fs::read(&output).unwrap(), bytes);
}
