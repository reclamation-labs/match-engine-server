//! Every requirement has a test with its number in its name.

const TESTS: [&str; 17] = [
    include_str!("command_line.rs"),
    include_str!("connection.rs"),
    include_str!("crash.rs"),
    include_str!("example_clients.rs"),
    include_str!("hostile.rs"),
    include_str!("memory.rs"),
    include_str!("mmr.rs"),
    include_str!("protocol_document.rs"),
    include_str!("requests.rs"),
    include_str!("settings.rs"),
    include_str!("../src/conn.rs"),
    include_str!("../src/core/tests.rs"),
    include_str!("../src/disk.rs"),
    include_str!("../src/fields.rs"),
    include_str!("../src/protocol.rs"),
    include_str!("../src/store/tests.rs"),
    include_str!("../src/token.rs"),
];

#[test]
fn every_requirement_has_a_test_with_its_number() {
    let numbers: Vec<String> = include_str!("../docs/requirements.md")
        .lines()
        .filter_map(|line| line.strip_prefix("- **")?.split_once("**"))
        .map(|(number, _)| number.to_lowercase())
        .collect();
    assert_eq!(numbers.len(), 38, "{numbers:?}");
    for number in numbers {
        let first = format!("fn {number}_");
        let later = format!("_{number}_");
        let found = TESTS.iter().any(|file| {
            file.lines().any(|line| {
                let line = line.trim_start();
                line.starts_with(&first) || (line.starts_with("fn ") && line.contains(&later))
            })
        });
        assert!(found, "nothing tests {number}");
    }
}
