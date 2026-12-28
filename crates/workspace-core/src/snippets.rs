//! Safe, local-only snippet template validation and preview rendering.
use std::collections::BTreeSet;

pub fn parameters(template: &str) -> Result<Vec<String>, &'static str> {
    if template.is_empty() || template.len() > 8192 || template.chars().any(char::is_control) {
        return Err("Snippet contains invalid control characters or is too long.");
    }
    let mut names = BTreeSet::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let end = after
            .find("}}")
            .ok_or("Snippet has an unclosed parameter.")?;
        let name = after[..end].trim();
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(
                "Snippet parameter names must contain only letters, numbers, and underscores.",
            );
        }
        names.insert(name.to_owned());
        rest = &after[end + 2..];
    }
    if rest.contains("}}") {
        return Err("Snippet has an unmatched parameter terminator.");
    }
    Ok(names.into_iter().collect())
}

pub fn render(template: &str, values: &[(String, String)]) -> Result<String, &'static str> {
    let names = parameters(template)?;
    let provided: std::collections::BTreeMap<_, _> = values
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    for name in &names {
        let value = provided
            .get(name.as_str())
            .ok_or("A snippet parameter is missing.")?;
        if value.chars().any(char::is_control) || value.len() > 4096 {
            return Err("Snippet parameter contains invalid control characters or is too long.");
        }
    }
    if provided
        .keys()
        .any(|key| !names.iter().any(|name| name == key))
    {
        return Err("An unknown snippet parameter was provided.");
    }
    let mut output = template.to_owned();
    for name in names {
        output = output.replace(&format!("{{{{{name}}}}}"), provided[name.as_str()]);
    }
    Ok(output)
}

/// Builds the exact payload sent to a terminal after the user confirms a snippet.
///
/// Snippets are typed into an interactive shell, so control characters are never
/// accepted from the rendered command. The carriage return is added by the app
/// after validation to submit the command deliberately.
pub fn terminal_input(command: &str) -> Result<Vec<u8>, &'static str> {
    if command.trim().is_empty() || command.len() > 8192 || command.chars().any(char::is_control) {
        return Err("Snippet command contains invalid control characters or is too long.");
    }
    let mut input = Vec::with_capacity(command.len() + 1);
    input.extend_from_slice(command.as_bytes());
    input.push(b'\r');
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extracts_and_renders_preview() {
        let template = "journalctl -u {{service}} -n {{lines}}";
        assert_eq!(parameters(template).unwrap(), vec!["lines", "service"]);
        assert_eq!(
            render(
                template,
                &[
                    ("service".into(), "nginx".into()),
                    ("lines".into(), "50".into())
                ]
            )
            .unwrap(),
            "journalctl -u nginx -n 50"
        );
    }
    #[test]
    fn rejects_missing_unknown_and_control() {
        assert!(render("echo {{name}}", &[]).is_err());
        assert!(render("echo {{name}}", &[("other".into(), "x".into())]).is_err());
        assert!(parameters("echo {{name").is_err());
        assert!(render("echo {{name}}", &[("name".into(), "x\n".into())]).is_err());
    }

    #[test]
    fn terminal_input_appends_enter_and_rejects_control_characters() {
        assert_eq!(terminal_input("echo ready").unwrap(), b"echo ready\r");
        assert!(terminal_input("  ").is_err());
        assert!(terminal_input("echo unsafe\nnext").is_err());
    }
}
