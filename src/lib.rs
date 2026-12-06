//! You Talk 2 Much: paces unit voice lines (see README.md).

pub mod logs;
pub mod model;
#[cfg(windows)]
mod plugin;

#[cfg(test)]
mod manifest_tests {
    #[test]
    fn plugin_json_passes_the_managers_rules_and_matches_the_crate() {
        let raw = include_bytes!("../plugin.json");
        let m = w2r_formats::manifest::validate(raw).expect("plugin.json is valid");
        let json = std::str::from_utf8(raw).unwrap();
        assert!(json.contains(&format!("\"version\": \"{}\"", env!("CARGO_PKG_VERSION"))));
        assert!(json.contains("\"entry\": \"w2r_youtalk2much.dll\""));
        let _ = m;
    }
}
