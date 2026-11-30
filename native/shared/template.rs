use std::collections::HashMap;
use std::hash::{Hash, Hasher};

pub fn render(
    input: &str,
    strings: &HashMap<String, String>,
    values: &HashMap<&str, String>,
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
                if choices.is_empty() {
                    None
                } else {
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    seed.hash(&mut hasher);
                    prefix.hash(&mut hasher);
                    strings
                        .get(choices[(hasher.finish() as usize) % choices.len()])
                        .cloned()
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
            output.truncate(8192);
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
            render("IP: {server}", &strings, &values, 1),
            "IP: host:25565"
        );
        let result = render("{random:splash}", &strings, &values, 1);
        assert!(result == "Привет, 2.9.1!" || result == "Снова здесь");
    }
}
