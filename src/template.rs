//! Small `{variable}` substitution used by greetings, custom commands and triggers.
//!
//! Supports named variables (`{user}`, `{space}`, ...) and `{random: a ~ b ~ c}`
//! where candidates are separated by `~` (or `,` when no `~` is present).
//! Also supports `{if: condition ? then : else}` conditionals and `{math: expr}`
//! integer expressions. Nested tokens in branches, choices and math are
//! expanded too, and unknown or malformed tokens are left as written.

/// Marks where a value was substituted, so the caller can find it in the output.
/// Conditions compare the value without it.
pub const MARK: char = '\u{E000}';

/// Replaces known `{...}` tokens in `template`. Unknown tokens are left as written.
pub fn render(template: &str, vars: &[(&str, &str)]) -> String {
    let mut counter = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as usize)
        .unwrap_or_default();
    render_with(template, vars, &mut |len| {
        // A tiny deterministic PRNG seeded from the clock; enough for greeting variety.
        counter = counter
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (counter >> 33) % len
    })
}

/// Like [`render`], with a caller-supplied picker for `{random: ...}` (used by tests).
pub fn render_with(
    template: &str,
    vars: &[(&str, &str)],
    pick: &mut dyn FnMut(usize) -> usize,
) -> String {
    let mut out = String::with_capacity(template.len());
    render_into(template, vars, pick, &mut out, 0);
    out
}

fn render_into(
    template: &str,
    vars: &[(&str, &str)],
    pick: &mut dyn FnMut(usize) -> usize,
    out: &mut String,
    depth: usize,
) {
    if depth > 16 {
        out.push_str(template);
        return;
    }
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = matching_brace(after) else {
            out.push_str(&rest[start..]);
            return;
        };
        let token = &after[..end];
        match expand(token, vars, pick, depth) {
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
}

/// The byte index of the `}` matching an already-opened `{`, allowing nested braces.
fn matching_brace(s: &str) -> Option<usize> {
    let mut depth = 1usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn expand(
    token: &str,
    vars: &[(&str, &str)],
    pick: &mut dyn FnMut(usize) -> usize,
    depth: usize,
) -> Option<String> {
    let trimmed = token.trim();
    if let Some(rest) = trimmed.strip_prefix("if:") {
        return render_if(rest, vars, pick, depth + 1);
    }
    if let Some(rest) = trimmed.strip_prefix("math:") {
        return eval_math(rest, vars, pick, depth + 1);
    }
    if let Some(list) = trimmed.strip_prefix("random:") {
        let sep = if list.contains('~') { '~' } else { ',' };
        let choices: Vec<&str> = list
            .split(sep)
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .collect();
        if choices.is_empty() {
            return None;
        }
        let index = pick(choices.len()).min(choices.len() - 1);
        let mut out = String::new();
        render_into(choices[index], vars, pick, &mut out, depth + 1);
        return Some(out);
    }
    vars.iter()
        .find(|(k, _)| *k == trimmed)
        .map(|(_, v)| (*v).to_string())
}

/// Finds the first top-level `needle`, skipping nested `{...}` and quoted strings.
fn split_top_level_once(s: &str, needle: char) -> Option<(&str, &str)> {
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, ch) in s.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            c if c == needle && depth == 0 => return Some((&s[..i], &s[i + c.len_utf8()..])),
            _ => {}
        }
    }
    None
}

fn render_if(
    rest: &str,
    vars: &[(&str, &str)],
    pick: &mut dyn FnMut(usize) -> usize,
    depth: usize,
) -> Option<String> {
    let rest = rest.trim();
    let (cond, branches) = split_top_level_once(rest, '?')?;
    let cond = cond.trim();
    if cond.is_empty() {
        return None;
    }
    let (then_src, else_src) = match split_top_level_once(branches, ':') {
        Some((then_src, else_src)) => (then_src, Some(else_src)),
        None => (branches, None),
    };
    let unmarked: Vec<(&str, String)> = vars
        .iter()
        .map(|(k, v)| (*k, v.replace(MARK, "")))
        .collect();
    let unmarked: Vec<(&str, &str)> = unmarked.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let truth = eval_condition(cond, &unmarked)?;
    let src = if truth {
        then_src
    } else {
        else_src.unwrap_or("")
    };
    let mut out = String::new();
    render_into(src.trim(), vars, pick, &mut out, depth);
    Some(out)
}

fn eval_math(
    expr: &str,
    vars: &[(&str, &str)],
    pick: &mut dyn FnMut(usize) -> usize,
    depth: usize,
) -> Option<String> {
    let mut rendered = String::new();
    render_into(expr, vars, pick, &mut rendered, depth);
    let rendered = substitute_math_vars(&rendered, vars);
    let value = MathParser::new(&rendered).parse()?;
    Some(value.to_string())
}

/// Replaces bare variable names in a math expression with their values.
fn substitute_math_vars(input: &str, vars: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let ch = input[i..].chars().next().expect("non-empty rest");
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < input.len() {
                let c = input[i..].chars().next().expect("non-empty rest");
                if c.is_ascii_alphanumeric() || c == '_' || c == '.' {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let word = &input[start..i];
            if let Some((_, value)) = vars.iter().find(|(key, _)| *key == word) {
                out.push_str(value);
            } else {
                out.push_str(word);
            }
        } else {
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Val {
    Bool(bool),
    Num(i64),
    Str(String),
}

impl Val {
    fn parse(text: &str) -> Self {
        if text.eq_ignore_ascii_case("true") {
            Self::Bool(true)
        } else if text.eq_ignore_ascii_case("false") {
            Self::Bool(false)
        } else if let Ok(n) = text.parse::<i64>() {
            Self::Num(n)
        } else {
            Self::Str(text.to_string())
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Num(n) => *n != 0,
            Self::Str(s) => {
                let t = s.trim();
                !t.is_empty() && !t.eq_ignore_ascii_case("false") && t != "0"
            }
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Bool(b) => b.to_string(),
            Self::Num(n) => n.to_string(),
            Self::Str(s) => s.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Or,
    And,
    Not,
    LParen,
    RParen,
    Eq,
    Ne,
    Gt,
    Lt,
    Ge,
    Le,
    Val(Val),
}

fn lex_condition(input: &str, vars: &[(&str, &str)]) -> Option<Vec<Tok>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < input.len() {
        let rest = &input[i..];
        let ch = rest.chars().next()?;
        if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        }
        if rest.starts_with("&&") {
            out.push(Tok::And);
            i += 2;
            continue;
        }
        if rest.starts_with("||") {
            out.push(Tok::Or);
            i += 2;
            continue;
        }
        if rest.starts_with("==") {
            out.push(Tok::Eq);
            i += 2;
            continue;
        }
        if rest.starts_with("!=") {
            out.push(Tok::Ne);
            i += 2;
            continue;
        }
        if rest.starts_with(">=") {
            out.push(Tok::Ge);
            i += 2;
            continue;
        }
        if rest.starts_with("<=") {
            out.push(Tok::Le);
            i += 2;
            continue;
        }
        match ch {
            '!' => {
                out.push(Tok::Not);
                i += 1;
            }
            '>' => {
                out.push(Tok::Gt);
                i += 1;
            }
            '<' => {
                out.push(Tok::Lt);
                i += 1;
            }
            '(' => {
                out.push(Tok::LParen);
                i += 1;
            }
            ')' => {
                out.push(Tok::RParen);
                i += 1;
            }
            '\'' | '"' => {
                let quote = ch;
                i += 1;
                let mut value = String::new();
                let mut closed = false;
                while i < input.len() {
                    let c = input[i..].chars().next()?;
                    i += c.len_utf8();
                    if c == quote {
                        closed = true;
                        break;
                    }
                    if c == '\\' {
                        if i >= input.len() {
                            return None;
                        }
                        let escaped = input[i..].chars().next()?;
                        i += escaped.len_utf8();
                        value.push(escaped);
                    } else {
                        value.push(c);
                    }
                }
                if !closed {
                    return None;
                }
                out.push(Tok::Val(Val::parse(&value)));
            }
            '{' => {
                let inside = &rest[1..];
                let end = matching_brace(inside)?;
                let key = inside[..end].trim();
                let value = vars.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)?;
                out.push(Tok::Val(Val::parse(value)));
                i += 1 + end + 1;
            }
            _ => {
                let start = i;
                while i < input.len() {
                    let c = input[i..].chars().next()?;
                    if c.is_whitespace()
                        || matches!(c, '&' | '|' | '=' | '!' | '>' | '<' | '(' | ')' | '?' | ':')
                    {
                        break;
                    }
                    i += c.len_utf8();
                }
                if start == i {
                    return None;
                }
                let word = &input[start..i];
                let val = vars
                    .iter()
                    .find(|(k, _)| *k == word)
                    .map(|(_, v)| Val::parse(v))
                    .unwrap_or_else(|| Val::parse(word));
                out.push(Tok::Val(val));
            }
        }
    }
    Some(out)
}

fn values_equal(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Num(x), Val::Num(y)) => x == y,
        (Val::Bool(x), Val::Bool(y)) => x == y,
        _ => a.text() == b.text(),
    }
}

fn compare_values(op: &Tok, left: &Val, right: &Val) -> Option<bool> {
    match op {
        Tok::Eq => Some(values_equal(left, right)),
        Tok::Ne => Some(!values_equal(left, right)),
        Tok::Gt | Tok::Lt | Tok::Ge | Tok::Le => {
            let ordering = match (left, right) {
                (Val::Num(a), Val::Num(b)) => a.cmp(b),
                _ => left.text().cmp(&right.text()),
            };
            Some(match op {
                Tok::Gt => ordering.is_gt(),
                Tok::Lt => ordering.is_lt(),
                Tok::Ge => ordering.is_ge(),
                Tok::Le => ordering.is_le(),
                _ => return None,
            })
        }
        _ => None,
    }
}

struct CondParser<'a> {
    toks: &'a [Tok],
    pos: usize,
}

impl CondParser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<&Tok> {
        let tok = self.toks.get(self.pos)?;
        self.pos += 1;
        Some(tok)
    }

    fn parse_or(&mut self) -> Option<Val> {
        let mut value = self.parse_and()?;
        while matches!(self.peek(), Some(Tok::Or)) {
            self.pos += 1;
            let right = self.parse_and()?;
            value = Val::Bool(value.truthy() || right.truthy());
        }
        Some(value)
    }

    fn parse_and(&mut self) -> Option<Val> {
        let mut value = self.parse_not()?;
        while matches!(self.peek(), Some(Tok::And)) {
            self.pos += 1;
            let right = self.parse_not()?;
            value = Val::Bool(value.truthy() && right.truthy());
        }
        Some(value)
    }

    fn parse_not(&mut self) -> Option<Val> {
        if matches!(self.peek(), Some(Tok::Not)) {
            self.pos += 1;
            let value = self.parse_not()?;
            Some(Val::Bool(!value.truthy()))
        } else {
            self.parse_compare()
        }
    }

    fn parse_compare(&mut self) -> Option<Val> {
        let left = self.parse_atom()?;
        let op = self
            .peek()
            .filter(|t| matches!(t, Tok::Eq | Tok::Ne | Tok::Gt | Tok::Lt | Tok::Ge | Tok::Le))
            .cloned();
        match op {
            Some(op) => {
                self.pos += 1;
                let right = self.parse_atom()?;
                Some(Val::Bool(compare_values(&op, &left, &right)?))
            }
            None => Some(left),
        }
    }

    fn parse_atom(&mut self) -> Option<Val> {
        match self.next()? {
            Tok::LParen => {
                let value = self.parse_or()?;
                if !matches!(self.next(), Some(Tok::RParen)) {
                    return None;
                }
                Some(Val::Bool(value.truthy()))
            }
            Tok::Val(value) => Some(value.clone()),
            _ => None,
        }
    }
}

fn eval_condition(input: &str, vars: &[(&str, &str)]) -> Option<bool> {
    let toks = lex_condition(input, vars)?;
    if toks.is_empty() {
        return None;
    }
    let mut parser = CondParser {
        toks: &toks,
        pos: 0,
    };
    let value = parser.parse_or()?;
    if parser.pos != toks.len() {
        return None;
    }
    Some(value.truthy())
}

struct MathParser<'a> {
    input: &'a str,
    pos: usize,
}

impl<'a> MathParser<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, pos: 0 }
    }

    fn parse(mut self) -> Option<i64> {
        let value = self.expr()?;
        self.skip_ws();
        if self.pos != self.input.len() {
            return None;
        }
        Some(value)
    }

    fn peek(&self) -> Option<char> {
        self.input.get(self.pos..)?.chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(c) if c.is_whitespace()) {
            self.bump();
        }
    }

    fn expr(&mut self) -> Option<i64> {
        let mut value = self.term()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some('+') => {
                    self.bump();
                    value = value.checked_add(self.term()?)?;
                }
                Some('-') => {
                    self.bump();
                    value = value.checked_sub(self.term()?)?;
                }
                _ => break,
            }
        }
        Some(value)
    }

    fn term(&mut self) -> Option<i64> {
        let mut value = self.unary()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some('*') => {
                    self.bump();
                    value = value.checked_mul(self.unary()?)?;
                }
                Some('/') => {
                    self.bump();
                    let rhs = self.unary()?;
                    if rhs == 0 {
                        return None;
                    }
                    value = value.checked_div(rhs)?;
                }
                Some('%') => {
                    self.bump();
                    let rhs = self.unary()?;
                    if rhs == 0 {
                        return None;
                    }
                    value = value.checked_rem(rhs)?;
                }
                _ => break,
            }
        }
        Some(value)
    }

    fn unary(&mut self) -> Option<i64> {
        self.skip_ws();
        match self.peek() {
            Some('-') => {
                self.bump();
                self.unary()?.checked_neg()
            }
            Some('+') => {
                self.bump();
                self.unary()
            }
            _ => self.primary(),
        }
    }

    fn primary(&mut self) -> Option<i64> {
        self.skip_ws();
        match self.peek()? {
            '(' => {
                self.bump();
                let value = self.expr()?;
                self.skip_ws();
                if self.bump()? != ')' {
                    return None;
                }
                Some(value)
            }
            c if c.is_ascii_digit() => {
                let start = self.pos;
                while matches!(self.peek(), Some(ch) if ch.is_ascii_digit()) {
                    self.pos += 1;
                }
                self.input[start..self.pos].parse::<i64>().ok()
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_known_vars_and_keeps_unknown_ones() {
        let out = render(
            "Hi {user} in {space}, {unknown}!",
            &[("user", "did:plc:a"), ("space", "did:plc:s")],
        );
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
    fn random_choices_render_variables() {
        let mut one = |_| 1;
        assert_eq!(
            render_with(
                "{random: Hi {user} ~ Bye {user}}",
                &[("user", "did:plc:a")],
                &mut one
            ),
            "Bye did:plc:a"
        );
    }

    #[test]
    fn unclosed_brace_is_left_alone() {
        assert_eq!(render("hi {user", &[("user", "x")]), "hi {user");
    }

    #[test]
    fn conditionals_compare_values_and_truthiness() {
        let vars = [("count", "3"), ("name", "Ada"), ("user", "did:plc:a")];
        assert_eq!(render("{if: count > 2 ? many : few}", &vars), "many");
        assert_eq!(render("{if: count == 3 ? yes : no}", &vars), "yes");
        assert_eq!(render("{if: {count} < 2 ? yes : no}", &vars), "no");
        assert_eq!(
            render("{if: name == \"Ada\" ? hi {user} : bye}", &vars),
            "hi did:plc:a"
        );
        assert_eq!(render("{if: name != \"Ada\" ? hi : bye}", &vars), "bye");
        assert_eq!(render("{if: count && !false ? yes : no}", &vars), "yes");
        assert_eq!(render("{if: count == 0 || name ? yes : no}", &vars), "yes");
        assert_eq!(render("{if: count > 1 ? yes}", &vars), "yes");
        assert_eq!(render("{if: count < 1 ? yes}", &vars), "");
    }

    #[test]
    fn conditionals_expand_nested_tokens() {
        let mut pick = |_| 0;
        let vars = [("count", "1")];
        let out = render_with(
            "{if: count > 0 ? {math: count + 1} {random: x ~ y} : none}",
            &vars,
            &mut pick,
        );
        assert_eq!(out, "2 x");
    }

    #[test]
    fn malformed_conditionals_are_left_unchanged() {
        let vars = [("count", "1")];
        assert_eq!(
            render("{if: count > ? yes : no}", &vars),
            "{if: count > ? yes : no}"
        );
        assert_eq!(render("{if: ? yes : no}", &vars), "{if: ? yes : no}");
        assert_eq!(render("{if: missing == 1 ? yes : no}", &vars), "no");
        assert_eq!(
            render("{if: {missing} == 1 ? yes : no}", &vars),
            "{if: {missing} == 1 ? yes : no}"
        );
        assert_eq!(render("{if: count > 0 yes}", &vars), "{if: count > 0 yes}");
    }

    #[test]
    fn math_evaluates_with_precedence_parens_and_variables() {
        let vars = [("count", "4")];
        assert_eq!(render("{math: 2 + 3 * 4}", &vars), "14");
        assert_eq!(render("{math: (2 + 3) * 4}", &vars), "20");
        assert_eq!(render("{math: count * 2 + 1}", &vars), "9");
        assert_eq!(render("{math: {count} - 10}", &vars), "-6");
        assert_eq!(render("{math: -count + 10 % 6}", &vars), "0");
        assert_eq!(render("{math: 7 / 2}", &vars), "3");
    }

    #[test]
    fn invalid_math_is_left_unchanged() {
        let vars = [("count", "4")];
        assert_eq!(render("{math: 1 / 0}", &vars), "{math: 1 / 0}");
        assert_eq!(render("{math: 1 +}", &vars), "{math: 1 +}");
        assert_eq!(render("{math: nope}", &vars), "{math: nope}");
        assert_eq!(render("{math:}", &vars), "{math:}");
    }
}
