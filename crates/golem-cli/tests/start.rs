//! Program se vůbec rozběhne (hlavní vlákno ve Windows má malý zásobník a jednou přetekl).

#[test]
fn help_and_unknown_command() {
    let run = |arg: &str| std::process::Command::new(env!("CARGO_BIN_EXE_golem")).arg(arg).output().unwrap();
    let help = run("--help");
    assert!(help.status.success(), "{}", String::from_utf8_lossy(&help.stderr));
    assert!(String::from_utf8_lossy(&help.stdout).contains("GOLEM"));
    assert_eq!(run("neexistuje").status.code(), Some(2));
}
