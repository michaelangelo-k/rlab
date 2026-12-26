use serde_json::Value;
use std::{
    fs,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

pub fn invoke(scene: &str, traffic: &str, objective: &str, args: &[&str], expected: i32) -> Value {
    let value = invoke_all(scene, traffic, objective, args, expected);
    if expected == 2 {
        value
    } else {
        value[0].clone()
    }
}

pub fn invoke_all(
    scene: &str,
    traffic: &str,
    objective: &str,
    args: &[&str],
    expected: i32,
) -> Value {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "rlab-case-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&path).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rlab"));
    cmd.arg(args[0]);
    for (name, data) in [("s", scene), ("w", traffic), ("i", objective)] {
        if args[0] == "describe" && name == "i" {
            continue;
        }
        let file = path.join(name);
        fs::write(&file, data).unwrap();
        cmd.arg(file);
    }
    let out = cmd.args(&args[1..]).arg("--json").output().unwrap();
    fs::remove_dir_all(&path).unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(expected),
        "{stdout} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
