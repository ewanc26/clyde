//! Small `{variable}` substitution used by greetings, custom commands and triggers.
//!
//! Supports named variables (`{user}`, `{space}`, ...) and `{random: a ~ b ~ c}`
//! where candidates are separated by `~` (or `,` when no `~` is present).

/// Replaces known `{...}` tokens in `template`. Unknown tokens are left as written.
pub fn render(template: &str, vars: &[(&str, &str)]) -> String {
    let mut counter = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as usize)
        .unwrap_or_default();
    render_with(template, vars, &mut |len| {
        // A tiny deterministic PRNG seeded from the clock; enough for greeting variety.
        counter = counter.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (counter >> 33) % len
    })
}

/// Like [`render`], with a caller-supplied picker for `{random: ...}` (used by tests).
pub fn render_with(template: &str, vars: &[(&str, &str)], pick: &mut dyn FnMut(usize) -> usize) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let token = &after[..end];
        let value = expand(token, vars, pick);
        match value {
            Some(v) => out.push_str(&v),
            None => {
                out.push('{');
                out.push_str(token);
                out.push('}');
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn expand(token: &str, vars: &[(&str, &str)], pick: &mut dyn FnMut(usize) -> usize) -> Option<String> {
    let trimmed = token.trim();
    if let Some(list) = trimmed.strip_prefix("random:") {
        let sep = if list.contains('~') { '~' } else { ',' };
        let choices: Vec<&str> = list.split(sep).map(str::trim).filter(|c| !c.is_empty()).collect();
        if choices.is_empty() {
            return None;
        }
        let index = pick(choices.len()).min(choices.len() - 1);
        return Some(choices[index].to_string());
    }
    vars.iter().find(|(k, _)| *k == trimmed).map(|(_, v)| (*v).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_known_vars_and_keeps_unknown_ones() {
        let out = render("Hi {user} in {space}, {unknown}!", &[("user", "did:plc:a"), ("space", "did:plc:s")]);
        assert_eq!(out, "Hi did:plc:a in did:plc:s, {unknown}!");
    }

    #[test]
    fn random_picks_a_candidate_with_tilde_or_comma() {
        let mut zero = |_| 0;
        assert_eq!(render_with("{random: hi ~ bye ~ yo}", &[], &mut zero), "hi");
        let mut one = |_| 1;
        assert_eq!(render_with("{random: a, b}", &[], &mut one), "b");
    }

    #[test]
    fn unclosed_brace_is_left_alone() {
        assert_eq!(render("hi {user", &[("user", "x")]), "hi {user");
    }
}
