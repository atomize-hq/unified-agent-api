use serde_json::Value;

/// A setting's value as Codex takes it after `--config <name>=`. `None` when TOML cannot hold it, as it
/// has no `null` and no whole number above `i64::MAX`.
pub fn config_value(value: &Value) -> Option<String> {
    toml::Value::try_from(value)
        .ok()
        .map(|value| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_value_is_the_same_after_codex_reads_it() {
        for value in [
            json!("line one\nline \"two\" \\ 'three' = # \u{1} \u{e9}"),
            json!({"a b": {"c.d": [1, -2, 0.5, true], "": "x"}, "/tmp/it's \"here\"": {}}),
            json!([{"command": "run", "args": ["--x=1", "\t"]}, {}]),
            json!([]),
            json!({}),
        ] {
            let text = config_value(&value).unwrap();
            let read: toml::Table = format!("x = {text}").parse().unwrap();
            assert_eq!(serde_json::to_value(&read["x"]).unwrap(), value, "{text}");
        }
    }

    #[test]
    fn nothing_is_left_out_of_a_value_that_toml_cannot_hold() {
        for value in [
            json!(null),
            json!({"a": null, "b": 1}),
            json!([1, null]),
            json!({"a": u64::MAX}),
        ] {
            assert_eq!(config_value(&value), None, "{value}");
        }
    }
}
