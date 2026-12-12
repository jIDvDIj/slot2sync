//! Shared with `build.rs`, which checks at build time that the Android deep-link
//! config registers the scheme derived from the Google mobile client ID.

pub const GOOGLE_SCHEME_PREFIX: &str = "com.googleusercontent.apps.";

/// Google's Android/iOS clients redirect to the client ID in reverse domain
/// notation; the format is imposed by Google.
pub fn google_mobile_scheme(client_id: &str) -> String {
    let id = client_id.trim();
    let prefix = id.strip_suffix(".apps.googleusercontent.com").unwrap_or(id);
    format!("{GOOGLE_SCHEME_PREFIX}{prefix}")
}

/// `plugin_config` is the deep-link plugin config as JSON (`{"mobile": [...]}`).
pub fn deep_link_registers_scheme(plugin_config: &str, scheme: &str) -> Result<bool, String> {
    let config: serde_json::Value =
        serde_json::from_str(plugin_config).map_err(|e| e.to_string())?;
    let entries = config["mobile"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    Ok(entries
        .iter()
        .filter_map(|entry| entry["scheme"].as_array())
        .flatten()
        .filter_map(|s| s.as_str())
        .any(|s| s.eq_ignore_ascii_case(scheme)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheme_drops_the_googleusercontent_suffix() {
        assert_eq!(
            google_mobile_scheme("123456-abcdef.apps.googleusercontent.com"),
            "com.googleusercontent.apps.123456-abcdef"
        );
    }

    #[test]
    fn scheme_accepts_a_bare_prefix() {
        assert_eq!(
            google_mobile_scheme("123456-abcdef"),
            "com.googleusercontent.apps.123456-abcdef"
        );
    }

    #[test]
    fn scheme_ignores_surrounding_whitespace() {
        assert_eq!(
            google_mobile_scheme(" 123-abc.apps.googleusercontent.com\n"),
            "com.googleusercontent.apps.123-abc"
        );
    }

    #[test]
    fn registered_when_any_mobile_entry_lists_the_scheme() {
        let config = r#"{"mobile":[
            {"scheme":["msauth"],"host":"com.slot2sync.app"},
            {"scheme":["com.googleusercontent.apps.123-abc"],"pathPrefix":["/oauth2redirect"]}
        ]}"#;
        assert_eq!(
            deep_link_registers_scheme(config, "com.googleusercontent.apps.123-abc"),
            Ok(true)
        );
    }

    #[test]
    fn scheme_match_ignores_case() {
        let config = r#"{"mobile":[{"scheme":["com.googleusercontent.apps.123-ABC"]}]}"#;
        assert_eq!(
            deep_link_registers_scheme(config, "com.googleusercontent.apps.123-abc"),
            Ok(true)
        );
    }

    #[test]
    fn not_registered_when_only_other_schemes_exist() {
        let config = r#"{"mobile":[{"scheme":["msauth"],"host":"com.slot2sync.app"}]}"#;
        assert_eq!(
            deep_link_registers_scheme(config, "com.googleusercontent.apps.123-abc"),
            Ok(false)
        );
    }

    #[test]
    fn not_registered_when_mobile_is_missing() {
        assert_eq!(
            deep_link_registers_scheme(r#"{"desktop":{"schemes":["x"]}}"#, "x"),
            Ok(false)
        );
    }

    #[test]
    fn invalid_json_is_an_error() {
        assert!(deep_link_registers_scheme("not json", "x").is_err());
    }
}
