//! End-to-end tests of the patina binary.

use std::process::Command;

fn patina(args: &[&str], threads: &str) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_patina")).args(args).env("PATINA_THREADS", threads).output().unwrap();
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).to_string())
}

fn hash_of(json: &str) -> String {
    json.split("\"hash\":\"").nth(1).expect("hash in output").split('"').next().unwrap().to_string()
}

#[test]
fn same_result_with_any_thread_count() {
    for ex in ["examples/mossy_stone.pat", "examples/bark.pat", "examples/rusty_iron.pat"] {
        let one = hash_of(&patina(&["check", ex, "--size", "256", "--json"], "1").1);
        assert_eq!(one, hash_of(&patina(&["check", ex, "--size", "256", "--json"], "7").1), "{ex}");
        assert_eq!(one, hash_of(&patina(&["check", ex, "--size", "256", "--json"], "20").1), "{ex}");
    }
}

#[test]
fn same_files_with_any_thread_count() {
    let dir = std::env::temp_dir().join(format!("patina_cli_files_{}", std::process::id()));
    let mut first: Option<Vec<Vec<u8>>> = None;
    for t in ["1", "7", "20"] {
        let out = dir.join(t);
        let o = out.to_str().unwrap();
        assert_eq!(patina(&["eval", "examples/mossy_stone.pat", "--size", "256", "--out", o], t).0, 0);
        let files: Vec<Vec<u8>> = ["albedo.png", "roughness.png", "height.png", "normal.png", "preview.png"].iter().map(|f| std::fs::read(out.join(f)).unwrap()).collect();
        match &first {
            None => first = Some(files),
            Some(f) => assert!(f == &files, "files differ with {t} threads"),
        }
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn exit_codes() {
    assert_eq!(patina(&["check", "examples/stone.pat"], "4").0, 0);
    assert_eq!(patina(&["check", "examples/mistakes.pat"], "4").0, 3);
    assert_eq!(patina(&["check", "no_such_file.pat"], "4").0, 2);
}
