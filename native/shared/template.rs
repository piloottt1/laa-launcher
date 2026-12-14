use std::collections::HashMap;
use std::hash::{Hash, Hasher};

pub const DEFAULT_SPLASH_WEIGHT: u64 = 100;
pub const MAX_SPLASH_WEIGHT: u64 = 1_000_000;

pub fn splash_weight(weights: &serde_json::Value, key: &str) -> u64 {
    weights[key]
        .as_u64()
        .filter(|weight| (1..=MAX_SPLASH_WEIGHT).contains(weight))
        .unwrap_or(DEFAULT_SPLASH_WEIGHT)
}

pub fn render(
    input: &str,
    strings: &HashMap<String, String>,
    values: &HashMap<&str, String>,
    weights: &serde_json::Value,
    seed: u64,
) -> String {
    let mut current = input.to_owned();
    for _ in 0..4 {
        let mut output = String::new();
        let mut rest = current.as_str();
        let mut changed = false;
        while let Some(open) = rest.find('{') {
            output.push_str(&rest[..open]);
            let tail = &rest[open + 1..];
            let Some(close) = tail.find('}') else {
                output.push_str(&rest[open..]);
                rest = "";
                break;
            };
            let token = &tail[..close];
            let replacement = if let Some(prefix) = token.strip_prefix("random:") {
                let mut choices = strings
                    .keys()
                    .filter(|key| key.starts_with(prefix) && key.len() > prefix.len())
                    .collect::<Vec<_>>();
                choices.sort();
                let total: u64 = choices.iter().map(|key| splash_weight(weights, key)).sum();
                if total == 0 {
                    None
                } else {
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    seed.hash(&mut hasher);
                    prefix.hash(&mut hasher);
                    let mut roll = hasher.finish() % total;
                    choices.into_iter().find_map(|key| {
                        let weight = splash_weight(weights, key);
                        if roll < weight {
                            strings.get(key).cloned()
                        } else {
                            roll -= weight;
                            None
                        }
                    })
                }
            } else {
                values.get(token).cloned()
            };
            if let Some(value) = replacement {
                output.push_str(&value);
                changed = true;
            } else {
                output.push_str(&rest[open..open + close + 2]);
            }
            rest = &tail[close + 1..];
        }
        output.push_str(rest);
        if output.len() > 8192 {
            let mut boundary = 8192;
            while !output.is_char_boundary(boundary) {
                boundary -= 1;
            }
            output.truncate(boundary);
        }
        current = output;
        if !changed {
            break;
        }
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expands_config_and_random_translation_keys() {
        let strings = HashMap::from([
            ("splash1".into(), "Привет, {version}!".into()),
            ("splash2".into(), "Снова здесь".into()),
        ]);
        let values = HashMap::from([("version", "2.9.1".into()), ("server", "host:25565".into())]);
        assert_eq!(
            render(
                "IP: {server}",
                &strings,
                &values,
                &serde_json::Value::Null,
                1
            ),
            "IP: host:25565"
        );
        let result = render(
            "{random:splash}",
            &strings,
            &values,
            &serde_json::Value::Null,
            1,
        );
        assert!(result == "Привет, 2.9.1!" || result == "Снова здесь");
    }
    #[test]
    fn low_weight_makes_a_splash_rare_in_a_stable_draw() {
        let strings = HashMap::from([
            ("splash1".into(), "common".into()),
            ("splash2".into(), "rare".into()),
        ]);
        let weights = serde_json::json!({"splash2": 1});
        let rare = (0..10_000)
            .filter(|seed| {
                render(
                    "{random:splash}",
                    &strings,
                    &HashMap::new(),
                    &weights,
                    *seed,
                ) == "rare"
            })
            .count();
        assert!((60..145).contains(&rare), "{rare}");
    }
}
