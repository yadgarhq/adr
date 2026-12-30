//! `adr` holds no store (D4, plan S6): a logic service reaches its data only
//! over the `-db` API. A store SDK in the dependency tree would mean it could
//! open its own connection, which is what the twin exists to prevent.

/// The lines of `text` that are not comments.
fn code(text: &str) -> String {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn cargo_toml_has_no_sqlx_and_no_yadgar_store_dependency() {
    let manifest = code(&std::fs::read_to_string("Cargo.toml").expect("Cargo.toml"));
    for banned in ["sqlx", "yadgar-store", "yadgar_store"] {
        assert!(
            !manifest.contains(banned),
            "Cargo.toml names {banned}: adr has no store (D4)"
        );
    }
}

#[test]
fn the_resolved_tree_has_no_sqlx_and_no_yadgar_store_package() {
    let lock = std::fs::read_to_string("Cargo.lock").expect("Cargo.lock");
    for banned in ["sqlx", "yadgar-store"] {
        let needle = format!("name = \"{banned}");
        assert!(
            !lock.contains(&needle),
            "Cargo.lock resolves a {banned} package: adr has no store (D4)"
        );
    }
}
