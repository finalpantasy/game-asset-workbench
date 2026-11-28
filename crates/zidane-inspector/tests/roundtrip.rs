use std::fs;
use std::process::{Command, Stdio};

#[test]
fn publishes_one_verified_copy_and_preserves_existing_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("original.glb");
    let output = dir.path().join("new.glb");
    let json = br#"{"asset":{"version":"2.0"}} "#;
    assert_eq!(json.len() % 4, 0);
    let mut glb = b"glTF".to_vec();
    for word in [2, 20 + json.len() as u32, json.len() as u32, 0x4e4f534a] {
        glb.extend(word.to_le_bytes());
    }
    glb.extend(json);
    fs::write(&input, &glb).unwrap();
    let launch = || {
        Command::new(env!("CARGO_BIN_EXE_gaw"))
            .arg("roundtrip")
            .arg(&input)
            .arg("--out")
            .arg(&output)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let first = launch();
    let second = launch();
    let results = [
        first.wait_with_output().unwrap(),
        second.wait_with_output().unwrap(),
    ];
    assert_eq!(results.iter().filter(|r| r.status.success()).count(), 1);
    assert_eq!(fs::read(&output).unwrap(), glb);
    fs::write(&output, b"existing artist asset").unwrap();
    assert!(!launch().wait_with_output().unwrap().status.success());
    assert_eq!(fs::read(&output).unwrap(), b"existing artist asset");
    assert_eq!(fs::read(&input).unwrap(), glb);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}
