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
fn exit_codes() {
    assert_eq!(patina(&["check", "examples/stone.pat"], "4").0, 0);
    assert_eq!(patina(&["check", "examples/mistakes.pat"], "4").0, 3);
    assert_eq!(patina(&["check", "no_such_file.pat"], "4").0, 2);
}
