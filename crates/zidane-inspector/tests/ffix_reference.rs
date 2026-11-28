//! Live catalog checks. Set GAW_FFIX_LIBRARY to the FFIX reference-library folder and run
//! cargo test -p zidane-inspector --test ffix_reference -- --ignored
use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn query(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_gaw"))
        .arg("ffix")
        .args(args)
        .arg("--json")
        .output()
        .expect("start gaw");
    assert!(
        output.status.success(),
        "ffix {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("a single JSON response")
}

#[test]
#[ignore = "requires the local FFIX reference library and Python 3"]
fn weapon_and_model_keys_resolve_to_the_same_dagger_export() {
    let hits = query(&["search", "Dagger"]);
    for (kind, key) in [("weapon", "1"), ("model", "476")] {
        let hit = hits
            .as_array()
            .unwrap()
            .iter()
            .find(|hit| hit["kind"] == kind && hit["key"] == key && hit["label"] == "Dagger")
            .expect("Dagger search result");
        let model = query(&["model", key, "--kind", kind]);
        assert_eq!(model["document"], hit["path"]);
        assert_eq!(model["model_id"], 476);
        assert!(Path::new(model["glb"].as_str().unwrap()).is_file());
    }
}

#[test]
#[ignore = "requires the local FFIX reference library and Python 3"]
fn canonical_weapon_key_wins_over_another_weapons_model_alias() {
    let weapon = query(&["model", "37", "--kind", "weapon"]);
    assert_eq!(weapon["title"], "Obelisk");
    assert_eq!(weapon["model_id"], 470);
    let model = query(&["model", "37"]);
    assert_eq!(model["title"], "Hammer");
    assert_eq!(model["weapon_id"], 0);
}

#[test]
#[ignore = "requires the local FFIX reference library and Python 3"]
fn scene_clues_lead_to_cinnas_stock_model() {
    let hits = query(&[
        "search",
        "--actor",
        "zidane",
        "--backdrop",
        "FBG_N00_TSHP_MAP002",
    ]);
    let cargo = hits
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["kind"] == "field" && h["label"] == "Prima Vista Cargo Room")
        .expect("cargo room field");
    let field = query(&["field", cargo["key"].as_str().unwrap()]);
    assert_eq!(field["document"], cargo["path"]);
    let cinna = field["model_refs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|model| model["geo"] == "GEO_SUB_F0_CNA")
        .expect("Cinna in cargo room");
    let id = cinna["model_id"].as_u64().unwrap().to_string();
    let model = query(&["model", &id]);
    assert_eq!(model["glb"], cinna["glb"]);
    assert_eq!(model["title"], "Cinna");
}

#[test]
#[ignore = "requires Python 3"]
fn library_helpers_import_siblings_and_request_read_only_storage() {
    let dir = tempfile::tempdir().unwrap();
    let index = dir.path().join("index");
    std::fs::create_dir(&index).unwrap();
    std::fs::write(index.join("companion.py"), "VALUE = 'sibling'\n").unwrap();
    std::fs::write(index.join("query.py"), concat!(
        "import json, os, sys\n",
        "from companion import VALUE\n",
        "print(json.dumps({'helper': VALUE, 'read_only': os.environ['FFIX_REFERENCE_READ_ONLY'], 'bytecode': not sys.dont_write_bytecode}))\n",
    )).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gaw"))
        .args(["ffix", "model", "1", "--json"])
        .env("GAW_FFIX_LIBRARY", dir.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["helper"], "sibling");
    assert_eq!(result["read_only"], "1");
    assert_eq!(result["bytecode"], false);
    assert!(!index.join("__pycache__").exists());
}
