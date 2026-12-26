use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

// Planning compiles the three documents together, including replica ranges.
// A model with an intentional reliability violation must still be runnable.
fn assert_runnable(files: [&Path; 3]) {
    let result = Command::new(env!("CARGO_BIN_EXE_rlab"))
        .arg("plan")
        .args(files)
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{files:?}\n{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(plan["ready"], true, "{files:?} exceeds the default budget");
    assert!(plan["planned"].as_u64().unwrap() > 0, "{files:?}");
}

fn entries(dir: &Path, include: fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| include(path))
        .collect();
    assert!(!paths.is_empty(), "no examples found in {dir:?}");
    paths.sort();
    paths
}

fn check_example(dir: &Path) {
    let inputs = entries(dir, |p| {
        matches!(
            p.extension().and_then(|s| s.to_str()),
            Some("yaml" | "yml" | "json")
        )
    });
    let defaults = ["scene", "scenarios", "invariants"].map(|name| {
        inputs
            .iter()
            .find(|file| file.file_stem() == Some(name.as_ref()))
            .unwrap_or_else(|| panic!("{dir:?} missing {name} input"))
            .as_path()
    });
    assert_runnable(defaults);

    // A control can replace either the scene or the scenario. Pass the
    // original files to the CLI so it also catches duplicate YAML keys.
    for file in &inputs {
        if defaults.contains(&file.as_path()) {
            continue;
        }
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_slice(&fs::read(file).unwrap())
            .unwrap_or_else(|e| panic!("{file:?}: {e}"));
        let slot = ["actors", "scenarios", "invariants"]
            .iter()
            .position(|key| doc.get(*key).is_some())
            .unwrap_or_else(|| panic!("unrecognized input {file:?}"));
        let mut variant = defaults;
        variant[slot] = file;
        assert_runnable(variant);
    }
}

#[test]
fn all_shipped_examples_and_alternate_inputs_compile() {
    for root in ["examples", "tests/fixtures"] {
        for dir in entries(Path::new(root), Path::is_dir) {
            check_example(&dir);
        }
    }
}
