use std::process::Command;
#[test]
fn malformed_locks_never_produce_a_locks_held_result() {
    let root = std::env::temp_dir().join(format!("gaw-lock-validation-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let valid = serde_json::json!({"position":[0,1,2],"vertices":[{"mesh":0,"vertex":0}]});
    let cases = [
        serde_json::json!({"places":[]}),
        serde_json::json!({"places":[{"position":[0,1],"vertices":[{"mesh":0,"vertex":0}]}]}),
        serde_json::json!({"places":[{"position":[0,1,2],"vertices":[]}]}),
        serde_json::json!({"places":[{"position":[0,1,2],"vertices":[{"mesh":-1,"vertex":0}]}]}),
        serde_json::json!({"places":[valid.clone()],"tolerance":-1}),
        serde_json::json!({"places":[valid],"tolerance":"large"}),
    ];
    for locked in cases {
        std::fs::write(root.join("request.json"), serde_json::to_vec(&serde_json::json!({"locked":locked})).unwrap()).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_gaw")).env_remove("GAW_PROJECT")
            .args(["requests", "locks"]).arg(&root).arg(root.join("missing.glb"))
            .arg("--project").arg(&root).output().unwrap();
        assert!(!result.status.success());
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains("locked") || error.contains("lock tolerance"), "{error}");
        assert!(!String::from_utf8_lossy(&result.stdout).contains("Locks held"));
    }
    std::fs::remove_dir_all(root).unwrap();
}
