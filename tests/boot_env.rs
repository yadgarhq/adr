//! The three `adr-db` settings have no compiled-in default (plan S6; as task
//! `src/main.rs:187,194` and `src/upstream.rs:343`): each one unset refuses the
//! boot, and the refusal names that variable. All three are read before
//! `shared.yaml`, so no mount namespace is needed.

mod support;

use std::process::Command;

use support::{cleartext_env, BIN};

#[test]
fn each_unset_adr_db_setting_refuses_the_boot_naming_that_variable() {
    for missing in [
        "ADR_DB_HOST",
        "ADR_DB_PORT",
        "ADR_DB_REQUEST_TIMEOUT_SECONDS",
    ] {
        let mut vars = cleartext_env();
        vars.retain(|(k, _)| *k != missing);
        let out = Command::new(BIN)
            .env_clear()
            .envs(vars.iter().copied())
            .output()
            .expect("the test rig could not start the binary");
        assert!(!out.status.success(), "{missing}: the boot must be refused");
        let stderr = String::from_utf8_lossy(&out.stderr);
        let line = stderr
            .lines()
            .rfind(|l| l.starts_with("Error: "))
            .unwrap_or_else(|| panic!("{missing}: no `Error: ` line on stderr: {stderr}"));
        assert!(
            line.contains(missing),
            "{missing}: the refusal names it: {line}"
        );
    }
}
