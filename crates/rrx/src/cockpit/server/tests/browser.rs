//! Browser assets and the browser boundary: asset serving, T-RENDER and
//! T-PRIVATE-BROWSER.
use super::*;
use crate::cockpit::limits::{COCKPIT_OVERVIEW_PAGE_BYTES, COCKPIT_SNAPSHOT_BYTES};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::PathBuf};

/// SHA-256 of `package/lib/xterm.js` and `package/css/xterm.css` of the npm
/// package `@xterm/xterm` 5.5.0.
const XTERM_JS_SHA256: &str = "1f991ac3b4b283ebf96e60ae23a00a52765dd3a2e46fa6fdda9f1aab032f7495";
const XTERM_CSS_SHA256: &str = "ba8e6985669488981ccf40c0cefe3aba80722cb6c92de7ad628b0bd717faf2b6";
const XTERM_JS: &str = "/assets/vendor/xterm-5.5.0/xterm.js";
const XTERM_CSS: &str = "/assets/vendor/xterm-5.5.0/xterm.css";
const APP_JS: &str = "/assets/cockpit.js";

/// The assets the page may load, each with the only type it may have,
/// written independently of the served list.
const APPROVED_ASSETS: [(&str, &str); 5] = [
    (APP_JS, "text/javascript; charset=utf-8"),
    ("/assets/cockpit.css", "text/css; charset=utf-8"),
    (XTERM_JS, "text/javascript; charset=utf-8"),
    (XTERM_CSS, "text/css; charset=utf-8"),
    (
        "/assets/vendor/xterm-5.5.0/LICENSE",
        "text/plain; charset=utf-8",
    ),
];

/// The fields of a delivery entry in `revoked` and in the logout reply.
const DELIVERY_FIELDS: [&str; 4] = ["connection_id", "delivery_id", "outcome", "reason"];

/// The fields every delivery entry has.
const DELIVERY_REQUIRED: [&str; 3] = ["connection_id", "delivery_id", "outcome"];

/// The assets the page needs.
const REQUIRED_ASSETS: [&str; 4] = [APP_JS, "/assets/cockpit.css", XTERM_JS, XTERM_CSS];

/// Identifiers whose use would parse markup, run text as code, set an
/// attribute (and so an inline style or event handler), set text without
/// `visible`, reach a property by a computed name, or keep data in browser
/// storage.
const FORBIDDEN_IDENTIFIERS: [&str; 20] = [
    "innerHTML",
    "outerHTML",
    "insertAdjacentHTML",
    "innerText",
    "outerText",
    "eval",
    "Function",
    "setAttribute",
    "srcdoc",
    "createContextualFragment",
    "DOMParser",
    "parseFromString",
    "Reflect",
    "defineProperty",
    "defineProperties",
    "localStorage",
    "sessionStorage",
    "indexedDB",
    "cookie",
    "importScripts",
];

/// Words after which `[` opens an array or a destructuring pattern, not a
/// computed member, and `/` opens a regular expression.
const KEYWORDS: &str = "const let var return typeof case of in else do yield await void delete new";

/// The JSON key paths an overview page may carry, written independently of
/// the serialised types.
const OVERVIEW_PATHS: &str = "/banner /items /next /items/kind
    /items/scope /items/scope/goals /items/scope/tasks /items/issue /items/unknown
    /items/observed_at_ms /items/retained_rows /items/invalid_rows
    /items/id /items/version /items/state /items/age_ms /items/blocked_reason /items/withheld
    /items/project /items/goal /items/human_waits
    /items/title /items/title/is /items/title/value /items/title/reason
    /items/status /items/status/status /items/status/reason /items/status/observed_at_ms /items/status/age_ms
    /items/details /items/details/updated_at /items/details/issue /items/details/location_source
    /items/details/name /items/details/name/is /items/details/name/value /items/details/name/reason
    /items/details/root /items/details/root/is /items/details/root/value /items/details/root/reason
    /items/details/worktree_root /items/details/worktree_root/is /items/details/worktree_root/value /items/details/worktree_root/reason
    /items/details/base_branch /items/details/base_branch/is /items/details/base_branch/value /items/details/base_branch/reason
    /items/details/repository /items/details/repository/is /items/details/repository/reason
    /items/details/repository/value /items/details/repository/value/common_dir /items/details/repository/value/base_root_commits
    /items/details/phase /items/details/phase/is /items/details/phase/reason /items/details/phase/value
    /items/details/phase/value/stored /items/details/phase/value/stored/name
    /items/details/phase/value/pipeline_step /items/details/phase/value/pipeline_step/kind /items/details/phase/value/pipeline_step/state
    /items/details/title /items/details/title/is /items/details/title/value /items/details/title/reason
    /items/details/worktree /items/details/worktree/is /items/details/worktree/value /items/details/worktree/reason
    /items/details/branch /items/details/branch/is /items/details/branch/value /items/details/branch/reason
    /terminals /terminals/kind /terminals/server /terminals/reason /terminals/session /terminals/window
    /terminals/title /terminals/cwd /terminals/target_token /terminals/candidate_code
    /terminals/observed_at_ms /terminals/observation_ttl_ms";

const DISCOVER_PATHS: &str = "/terminals /terminals/title /terminals/working_directory
    /terminals/target_token /terminals/candidate_code /observed_at_ms /observation_ttl_ms
    /stale_bindings_partial";

/// Fields shared by an attached binding and an unobserved binding.
const BINDING_PATHS: &str = "/id /version /state /reason /detail
    /old /old/target /old/project /old/goal /old/issue /old/worktree /old/worktree_key
    /old/worktree_key/common_dir /old/worktree_key/git_dir /old/worktree_key/worktree_root
    /old/worktree_key/base_root_commits /old/worktree_key/root_dev /old/worktree_key/root_ino
    /current /current/target /current/worktree /current/worktree_key
    /current/worktree_key/common_dir /current/worktree_key/git_dir /current/worktree_key/worktree_root
    /current/worktree_key/base_root_commits /current/worktree_key/root_dev /current/worktree_key/root_ino";

/// How long a WebSocket test waits in total for one expected event.
const UNTIL: Duration = Duration::from_secs(10);

fn get(path: &str) -> Request<Full<Bytes>> {
    Request::builder()
        .uri(path)
        .header(header::HOST, HOST)
        .body(Full::default())
        .unwrap()
}

fn authorized(path: &str, value: Value, token: &str) -> Request<Full<Bytes>> {
    let mut request = api(path, value);
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    request
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The bytes served at a path of the closed list.
fn served(path: &str) -> &'static [u8] {
    http::ASSETS
        .iter()
        .find(|(name, _, _)| *name == path)
        .map(|&(_, _, bytes)| bytes)
        .unwrap_or_else(|| panic!("{path} is not served"))
}

/// The served assets of the app itself, as text.
fn app_sources() -> Vec<(&'static str, &'static str)> {
    http::ASSETS
        .iter()
        .filter(|(path, _, _)| !path.starts_with("/assets/vendor/"))
        .map(|&(path, _, bytes)| (path, std::str::from_utf8(bytes).unwrap()))
        .collect()
}

fn identifiers(source: &str) -> impl Iterator<Item = &str> {
    source
        .split(|c: char| !is_word(c))
        .filter(|word| !word.is_empty())
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

/// The text after each occurrence of the identifier `word`, without leading
/// whitespace.
fn after_word<'a>(source: &'a str, word: &'a str) -> impl Iterator<Item = &'a str> {
    source.match_indices(word).filter_map(move |(at, _)| {
        let before = source[..at].chars().next_back();
        let rest = &source[at + word.len()..];
        let bounded = !before.is_some_and(is_word) && !rest.chars().next().is_some_and(is_word);
        bounded.then(|| rest.trim_start())
    })
}

fn starts_assignment(code: &str) -> bool {
    code.strip_prefix('=')
        .is_some_and(|rest| !rest.starts_with(['=', '>']))
        || [
            "+=", "-=", "*=", "/=", "%=", "**=", "<<=", ">>=", ">>>=", "&=", "|=", "^=", "&&=",
            "||=", "??=",
        ]
        .iter()
        .any(|&operator| code.starts_with(operator))
}

/// The word that ends at the end of `code`, if it ends with one.
fn last_word(code: &str) -> &str {
    let start = code
        .char_indices()
        .rev()
        .take_while(|&(_, c)| is_word(c))
        .last()
        .map_or(code.len(), |(at, _)| at);
    &code[start..]
}

/// Whether a `/` or `[` after `code` (trailing whitespace removed) starts an
/// expression rather than continuing one.
fn starts_expression(code: &str) -> bool {
    let code = code.trim_end();
    match code.chars().next_back() {
        None => true,
        Some(c) if is_word(c) => {
            let word = last_word(code);
            KEYWORDS.split_whitespace().any(|keyword| keyword == word)
        }
        Some(c) => !matches!(c, ')' | ']'),
    }
}

/// Spaces for the bytes of `c` (a newline stays), so offsets keep matching
/// the source.
fn blank(out: &mut String, c: Option<char>) {
    match c {
        Some('\n') => out.push('\n'),
        Some(c) => {
            for _ in 0..c.len_utf8() {
                out.push(' ');
            }
        }
        None => {}
    }
}

/// The JavaScript source with the bodies of comments, string and template
/// literals and regular-expression literals replaced by spaces, byte for
/// byte. Quotes and slashes stay, so a literal still shows where it was;
/// template substitutions stay code.
fn code_only(source: &str) -> String {
    #[derive(Clone, Copy, PartialEq)]
    enum Mode {
        Code,
        Line,
        Block,
        Quoted(char),
        Template,
        Regex { class: bool },
    }
    let mut out = String::with_capacity(source.len());
    let mut mode = Mode::Code;
    // Brace depths of the open template substitutions.
    let mut substitutions: Vec<usize> = Vec::new();
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match mode {
            Mode::Code => match c {
                '/' if chars.peek() == Some(&'/') => {
                    chars.next();
                    out.push_str("  ");
                    mode = Mode::Line;
                }
                '/' if chars.peek() == Some(&'*') => {
                    chars.next();
                    out.push_str("  ");
                    mode = Mode::Block;
                }
                '/' if starts_expression(&out) => {
                    out.push('/');
                    mode = Mode::Regex { class: false };
                }
                '"' | '\'' => {
                    out.push(c);
                    mode = Mode::Quoted(c);
                }
                '`' => {
                    out.push('`');
                    mode = Mode::Template;
                }
                '{' => {
                    if let Some(depth) = substitutions.last_mut() {
                        *depth += 1;
                    }
                    out.push('{');
                }
                '}' => {
                    if let Some(depth) = substitutions.last_mut() {
                        if *depth == 0 {
                            substitutions.pop();
                            out.push(' ');
                            mode = Mode::Template;
                            continue;
                        }
                        *depth -= 1;
                    }
                    out.push('}');
                }
                _ => out.push(c),
            },
            Mode::Line => {
                blank(&mut out, Some(c));
                if c == '\n' {
                    mode = Mode::Code;
                }
            }
            Mode::Block => {
                if c == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    out.push_str("  ");
                    mode = Mode::Code;
                } else {
                    blank(&mut out, Some(c));
                }
            }
            Mode::Quoted(quote) => {
                if c == '\\' {
                    out.push(' ');
                    blank(&mut out, chars.next());
                } else if c == quote {
                    out.push(quote);
                    mode = Mode::Code;
                } else {
                    blank(&mut out, Some(c));
                }
            }
            Mode::Template => {
                if c == '\\' {
                    out.push(' ');
                    blank(&mut out, chars.next());
                } else if c == '`' {
                    out.push('`');
                    mode = Mode::Code;
                } else if c == '$' && chars.peek() == Some(&'{') {
                    chars.next();
                    out.push_str("  ");
                    substitutions.push(0);
                    mode = Mode::Code;
                } else {
                    blank(&mut out, Some(c));
                }
            }
            Mode::Regex { class } => {
                if c == '\\' {
                    out.push(' ');
                    blank(&mut out, chars.next());
                } else if c == '/' && !class {
                    out.push('/');
                    mode = Mode::Code;
                } else {
                    if c == '[' {
                        mode = Mode::Regex { class: true };
                    } else if c == ']' {
                        mode = Mode::Regex { class: false };
                    }
                    blank(&mut out, Some(c));
                }
            }
        }
    }
    out
}

/// `code_only` with the bodies of quoted string literals put back, so a check
/// can read the names a branch compares with; comments, template text and
/// regular expressions stay blank.
fn code_with_strings(source: &str) -> String {
    let code = code_only(source);
    let mut out = String::with_capacity(code.len());
    let mut open: Option<(char, usize)> = None;
    for (at, c) in code.char_indices() {
        match open {
            Some((quote, start)) if c == quote => {
                out.push_str(&source[start..at]);
                out.push(c);
                open = None;
            }
            Some(_) => {}
            None if c == '"' || c == '\'' => {
                out.push(c);
                open = Some((c, at + 1));
            }
            None => out.push(c),
        }
    }
    out
}

/// The index just after the bracket that closes the one at `open`.
fn closing(code: &str, open: usize, left: char, right: char) -> usize {
    let mut depth = 0usize;
    for (at, c) in code[open..].char_indices() {
        if c == left {
            depth += 1;
        } else if c == right {
            depth -= 1;
            if depth == 0 {
                return open + at + c.len_utf8();
            }
        }
    }
    panic!("unbalanced {left} at byte {open}");
}

/// Computed member accesses (`object[key]`) whose key holds a string or
/// template literal, or that are called or assigned. Each is returned with
/// its source text.
fn computed_member_misuse(code: &str) -> Vec<String> {
    let mut misuse = Vec::new();
    for (open, _) in code.match_indices('[') {
        if starts_expression(&code[..open]) {
            continue;
        }
        let end = closing(code, open, '[', ']');
        let key = &code[open + 1..end - 1];
        let next = code[end..].trim_start();
        let assigned = next.starts_with('=') && !next.starts_with("==") && !next.starts_with("=>");
        if key.contains(['"', '\'', '`']) || next.starts_with('(') || assigned {
            let line_start = code[..open].rfind('\n').map_or(0, |at| at + 1);
            misuse.push(code[line_start..end].trim().to_owned());
        }
    }
    misuse
}

/// The names declared with `function NAME(`.
fn declared_functions(code: &str) -> Vec<&str> {
    after_word(code, "function")
        .filter_map(|rest| {
            let name = &rest[..rest.find(|c: char| !is_word(c)).unwrap_or(rest.len())];
            (!name.is_empty()).then_some(name)
        })
        .collect()
}

/// The first argument of the call whose `(` begins `rest`.
fn first_argument(rest: &str) -> &str {
    let end = closing(rest, 0, '(', ')');
    let inner = &rest[1..end - 1];
    let mut depth = 0i32;
    for (at, c) in inner.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => return inner[..at].trim(),
            _ => {}
        }
    }
    inner.trim()
}

/// The body of `function name(…) { … }`, braces included.
fn function_body<'a>(code: &'a str, name: &str) -> &'a str {
    let declaration = format!("function {name}(");
    let at = code
        .find(&declaration)
        .unwrap_or_else(|| panic!("no function {name}"));
    let open = at + code[at..].find('{').unwrap();
    &code[open..closing(code, open, '{', '}')]
}

/// The code point of a regular-expression escape, after its backslash.
fn class_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> u32 {
    fn hex(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, count: usize) -> u32 {
        let digits: String = chars.by_ref().take(count).collect();
        u32::from_str_radix(&digits, 16).unwrap()
    }
    match chars.next().expect("an escape") {
        'u' if chars.peek() == Some(&'{') => {
            chars.next();
            let digits: String = chars.by_ref().take_while(|&c| c != '}').collect();
            u32::from_str_radix(&digits, 16).unwrap()
        }
        'u' => hex(chars, 4),
        'x' => hex(chars, 2),
        't' => 0x09,
        'n' => 0x0a,
        'v' => 0x0b,
        'f' => 0x0c,
        'r' => 0x0d,
        '0' => 0x00,
        other => {
            assert!(!other.is_ascii_alphanumeric(), "class escape \\{other}");
            other as u32
        }
    }
}

/// The code points a JavaScript regular expression made of alternatives,
/// each a character class or one literal character, matches.
struct Pattern {
    alternatives: Vec<(bool, Vec<(u32, u32)>)>,
}

impl Pattern {
    /// Parse the literal that begins `/` and ends at its closing `/`.
    fn parse(literal: &str) -> Self {
        let mut chars = literal.strip_prefix('/').unwrap().chars().peekable();
        let mut alternatives = Vec::new();
        loop {
            let (negated, ranges) = match chars.next().expect("a closing slash") {
                '/' => break,
                '|' => continue,
                '[' => {
                    let negated = chars.next_if_eq(&'^').is_some();
                    let mut ranges = Vec::new();
                    loop {
                        let low = match chars.next().expect("a closing bracket") {
                            ']' => break,
                            '\\' => class_escape(&mut chars),
                            c => c as u32,
                        };
                        let high = if chars.peek() == Some(&'-') {
                            chars.next();
                            match chars.next().expect("a range end") {
                                '\\' => class_escape(&mut chars),
                                ']' => panic!("an open range"),
                                c => c as u32,
                            }
                        } else {
                            low
                        };
                        ranges.push((low, high));
                    }
                    (negated, ranges)
                }
                '\\' => {
                    let c = class_escape(&mut chars);
                    (false, vec![(c, c)])
                }
                c => {
                    assert!(!"()*+?.^$".contains(c), "unsupported pattern syntax {c}");
                    (false, vec![(c as u32, c as u32)])
                }
            };
            alternatives.push((negated, ranges));
        }
        Self { alternatives }
    }

    fn matches(&self, c: char) -> bool {
        let point = c as u32;
        self.alternatives.iter().any(|(negated, ranges)| {
            ranges
                .iter()
                .any(|&(low, high)| (low..=high).contains(&point))
                != *negated
        })
    }
}

/// The regular-expression literal assigned to `const name`, as written.
fn regex_literal<'a>(source: &'a str, name: &str) -> &'a str {
    let declaration = format!("const {name} = ");
    let at = source
        .find(&declaration)
        .unwrap_or_else(|| panic!("no const {name}"));
    let literal = &source[at + declaration.len()..];
    assert!(literal.starts_with('/'), "{name} is not a regex literal");
    let mut class = false;
    let mut escaped = false;
    for (at, c) in literal.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '[' => class = true,
            ']' => class = false,
            '/' if !class => return &literal[..=at],
            _ => {}
        }
    }
    panic!("unterminated {name}");
}

/// The flags written after the regular-expression literal of `const name`.
fn regex_flags<'a>(source: &'a str, name: &str) -> &'a str {
    let literal = regex_literal(source, name);
    let end = literal.as_ptr() as usize - source.as_ptr() as usize + literal.len();
    let rest = &source[end..];
    &rest[..rest.find(|c: char| !is_word(c)).unwrap_or(rest.len())]
}

/// Whether a call argument is a function expression: `function …`,
/// `async function …` or an arrow function (`(…) =>`, `name =>`, optionally
/// `async`). A name is never accepted here, whatever it begins with.
fn is_function_expression(argument: &str) -> bool {
    let rest = argument
        .strip_prefix("async")
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map_or(argument, str::trim_start);
    if let Some(tail) = rest.strip_prefix("function") {
        return tail.starts_with(|c: char| c.is_whitespace() || c == '(' || c == '*');
    }
    let parameters = if rest.starts_with('(') {
        closing(rest, 0, '(', ')')
    } else {
        rest.find(|c: char| !is_word(c)).unwrap_or(rest.len())
    };
    parameters > 0 && rest[parameters..].trim_start().starts_with("=>")
}

type Tag = (String, Vec<(String, Option<String>)>);

/// The opening tags of an HTML page: each name with its attributes, names in
/// lower case. Whitespace may surround `=`, and values may be quoted with
/// either quote or unquoted.
fn tags(page: &str) -> Vec<Tag> {
    let mut found = Vec::new();
    let mut rest = page;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            rest = &comment[comment.find("-->").map_or(comment.len(), |end| end + 3)..];
            continue;
        }
        if rest.starts_with(['/', '!']) {
            continue;
        }
        let name_end = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .unwrap_or(rest.len());
        let name = rest[..name_end].to_ascii_lowercase();
        rest = &rest[name_end..];
        let mut attributes = Vec::new();
        loop {
            rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
            if rest.is_empty() || rest.starts_with('>') {
                break;
            }
            let end = rest
                .find(|c: char| c.is_ascii_whitespace() || matches!(c, '=' | '>' | '/'))
                .unwrap_or(rest.len());
            let attribute = rest[..end].to_ascii_lowercase();
            rest = rest[end..].trim_start();
            let mut value = None;
            if let Some(after) = rest.strip_prefix('=') {
                rest = after.trim_start();
                let (text, remaining) = match rest.chars().next() {
                    Some(quote @ ('"' | '\'')) => {
                        let body = &rest[1..];
                        let close = body.find(quote).unwrap_or(body.len());
                        (&body[..close], &body[(close + 1).min(body.len())..])
                    }
                    _ => {
                        let close = rest
                            .find(|c: char| c.is_ascii_whitespace() || c == '>')
                            .unwrap_or(rest.len());
                        (&rest[..close], &rest[close..])
                    }
                };
                value = Some(text.to_owned());
                rest = remaining;
            }
            attributes.push((attribute, value));
        }
        found.push((name, attributes));
    }
    found
}

/// A JSON key path as its keys, each kept whole.
type KeyPath = Vec<String>;

/// Every JSON key path of `value` below `path`; array elements share their
/// array's path.
fn key_paths(value: &Value, path: &mut KeyPath, seen: &mut BTreeSet<KeyPath>) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                path.push(key.clone());
                seen.insert(path.clone());
                key_paths(value, path, seen);
                path.pop();
            }
        }
        Value::Array(values) => {
            for value in values {
                key_paths(value, path, seen);
            }
        }
        _ => {}
    }
}

/// Every JSON key path of `value`.
fn all_key_paths(value: &Value) -> BTreeSet<KeyPath> {
    let mut seen = BTreeSet::new();
    key_paths(value, &mut Vec::new(), &mut seen);
    seen
}

/// An approved path written `/key/key`, as its keys. Approved keys have no
/// `/`.
fn approved_path(written: &str) -> KeyPath {
    let path: KeyPath = written.split('/').skip(1).map(str::to_owned).collect();
    assert!(path.iter().all(|key| !key.is_empty()), "{written}");
    path
}

fn approved_response_paths(fields: &str, binding_roots: &[&str]) -> BTreeSet<KeyPath> {
    let mut paths: BTreeSet<_> = fields.split_whitespace().map(approved_path).collect();
    for root in binding_roots {
        paths.insert(approved_path(root));
        paths.extend(
            BINDING_PATHS
                .split_whitespace()
                .map(|path| approved_path(&format!("{root}{path}"))),
        );
    }
    paths.insert(approved_path("/terminals/association"));
    for field in [
        "project",
        "worktree",
        "branch",
        "goal",
        "issue",
        "task",
        "phase",
        "worktree_task",
    ] {
        let root = format!("/terminals/association/{field}");
        paths.insert(approved_path(&root));
        for key in ["is", "reason"] {
            paths.insert(approved_path(&format!("{root}/{key}")));
        }
    }
    paths
}

fn approved_overview_paths() -> BTreeSet<KeyPath> {
    let mut paths = approved_response_paths(OVERVIEW_PATHS, &["/terminals/binding"]);
    for field in ["state", "agent", "last_activity", "elapsed_seconds"] {
        let root = format!("/terminals/{field}");
        paths.insert(approved_path(&root));
        for key in ["is", "reason", "value", "rule_id", "observed_at_ms"] {
            paths.insert(approved_path(&format!("{root}/{key}")));
        }
    }
    paths
}

// T-SEP mutation: add a browser handler for either binding mutation.
#[tokio::test]
async fn binding_mutations_have_no_http_routes() {
    let server = server(State::disabled());
    let issued = server.state.issue(true).unwrap();
    let session = server.state.exchange(&issued.code).unwrap();
    for path in [
        "/api/bind",
        "/api/unbind",
        "/api/terminal/bind",
        "/api/terminal/unbind",
    ] {
        let reply = dispatch(&server, authorized(path, json!({}), &session.token)).await;
        assert_eq!(reply.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

// Asset mutations: serve any path under `/assets/` (by prefix or from a
// directory), give an asset another type, answer another method, keep the
// connection of an asset reply, or route assets before the Host check.
#[tokio::test]
async fn t_assets_closed_list_with_fixed_types_after_the_host_check() {
    let server = server(State::disabled());
    for (path, content_type, bytes) in http::ASSETS {
        let approved = APPROVED_ASSETS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|&(_, approved)| approved);
        assert_eq!(approved, Some(content_type), "{path} is not approved");
        let reply = dispatch(&server, get(path)).await;
        assert_eq!(reply.status(), StatusCode::OK, "{path}");
        let headers = reply.headers();
        assert_eq!(headers[header::CONTENT_TYPE], content_type);
        assert_eq!(headers[header::CONNECTION], "close");
        assert_eq!(headers["x-rrx-build"], BUILD_ID);
        for (name, value) in POLICY {
            assert_eq!(headers[name], value, "{path} {name}");
        }
        assert_eq!(body(reply).await.as_ref(), bytes);

        let mut request = get(path);
        *request.method_mut() = Method::POST;
        let reply = dispatch(&server, request).await;
        assert_eq!(reply.status(), StatusCode::METHOD_NOT_ALLOWED, "{path}");
        assert_eq!(reply.headers()[header::ALLOW], "GET");

        let mut request = get(path);
        request
            .headers_mut()
            .insert(header::HOST, "localhost:34567".parse().unwrap());
        let reply = dispatch(&server, request).await;
        assert_eq!(reply.status(), StatusCode::MISDIRECTED_REQUEST, "{path}");
        assert_eq!(body(reply).await.as_ref(), HOST_REFUSED);
    }
    for path in REQUIRED_ASSETS {
        served(path);
    }
    for path in [
        "/assets",
        "/assets/",
        "/assets/cockpit.js/",
        "/assets/cockpit.js.map",
        "/assets/COCKPIT.JS",
        "/assets/./cockpit.js",
        "/assets/index.html",
        "/assets/vendor/xterm-5.5.0/",
        "/assets/vendor/xterm-5.5.0/xterm.js.map",
        "/assets/vendor/xterm-5.5.0/../../cockpit.js",
        "/assets/%2e%2e/cockpit.js",
        "/index.html",
    ] {
        let reply = dispatch(&server, get(path)).await;
        assert_eq!(reply.status(), StatusCode::NOT_FOUND, "{path}");
        assert_eq!(reply.headers()[header::CONNECTION], "close");
    }
}

// T-RENDER mutations, each failing this test: serve the build placeholder;
// load a resource outside the closed list (quoted, single-quoted or
// unquoted); add an inline script, a `<style>` element, a `style` attribute
// (also written `style = "…"` or in upper case) or an event attribute (also
// `onclick = …`); add a `javascript:` URL.
// Move autofocus from the grant's Cancel button to Allow input.
#[tokio::test]
async fn t_render_index_names_the_build_and_loads_only_listed_assets() {
    let server = server(State::disabled());
    let reply = dispatch(&server, get("/")).await;
    assert_eq!(reply.status(), StatusCode::OK);
    let page = String::from_utf8(body(reply).await.to_vec()).unwrap();
    let build = format!(r#"<meta name="rrx-build" content="{BUILD_ID}">"#);
    assert!(page.contains(&build));
    assert!(!page.contains("__RRX_COCKPIT_BUILD_ID__"));
    let lower = page.to_ascii_lowercase();
    assert!(!lower.contains("javascript:"));
    let tags = tags(&page);
    assert!(tags.iter().any(|(name, _)| name == "script"));
    for (id, autofocus) in [("grant-cancel", true), ("grant-confirm", false)] {
        let (_, attributes) = tags
            .iter()
            .find(|(name, attributes)| {
                name == "button"
                    && attributes
                        .iter()
                        .any(|(key, value)| key == "id" && value.as_deref() == Some(id))
            })
            .unwrap_or_else(|| panic!("missing button {id}"));
        assert_eq!(
            attributes.iter().any(|(key, _)| key == "autofocus"),
            autofocus,
            "unexpected autofocus on {id}"
        );
    }
    let mut references = Vec::new();
    for (name, attributes) in &tags {
        let forbidden = [
            "style", "iframe", "object", "embed", "base", "form", "frame",
        ];
        assert!(!forbidden.contains(&name.as_str()), "<{name}>");
        for (attribute, value) in attributes {
            let refused = attribute == "style"
                || attribute.starts_with("on")
                || ["srcdoc", "formaction"].contains(&attribute.as_str());
            assert!(!refused, "<{name} {attribute}>");
            if attribute == "src" || attribute == "href" {
                references.push(value.clone().unwrap_or_default());
            }
        }
        if name == "script" {
            assert!(
                attributes.iter().any(|(attribute, _)| attribute == "src"),
                "an inline script"
            );
        }
    }
    // A script element has no body.
    for script in lower.split("<script").skip(1) {
        let (_, rest) = script.split_once('>').unwrap();
        assert!(rest.starts_with("</script>"), "an inline script body");
    }
    assert!(references.iter().any(|reference| reference == APP_JS));
    for reference in &references {
        served(reference);
    }
}

// T-RENDER mutations, each failing this test: render a title with an HTML
// sink, also reached as `el["inner" + "HTML"]` or `document["write"](…)`;
// call or assign any computed member (`el[name] = …`, `document[name](…)`);
// pass a string, or a variable holding one, to `setTimeout` or
// `setInterval`, also a variable named `asyncText`, `functionText` or
// `arrowText`; assign `textContent` without `visible`; set text with
// `innerText`; keep the token in browser storage.
// Remove xterm.js's no-op link handler or add code to activate; use
// window.open or assign to location, .href, .src or .action.
#[test]
fn t_render_app_assets_have_no_markup_or_code_sinks() {
    let sources = app_sources();
    for (path, source) in &sources {
        for word in identifiers(source) {
            assert!(!FORBIDDEN_IDENTIFIERS.contains(&word), "{path} uses {word}");
        }
        for needle in [
            "document.write",
            "javascript:",
            "@import",
            "url(",
            "expression(",
        ] {
            assert!(!source.contains(needle), "{path} contains {needle}");
        }
    }
    let script = sources
        .iter()
        .find(|(path, _)| *path == APP_JS)
        .map(|&(_, source)| source)
        .unwrap();
    let code = code_only(script);
    assert_eq!(code.len(), script.len());
    // A computed member never names its property with a literal and is
    // never called or assigned, so no sink is reached by a built name.
    assert_eq!(computed_member_misuse(&code), Vec::<String>::new());
    // The page uses history.replaceState to strip the launch fragment from
    // the current history entry.
    for rest in after_word(&code, "window") {
        let opened = rest
            .strip_prefix("?.")
            .or_else(|| rest.strip_prefix('.'))
            .and_then(|member| member.trim_start().strip_prefix("open"))
            .is_some_and(|tail| !tail.starts_with(is_word));
        assert!(!opened, "the app uses window.open");
    }
    assert!(
        !after_word(&code, "location").any(starts_assignment),
        "the app assigns to location"
    );
    for member in code.split('.').skip(1).map(str::trim_start) {
        for property in ["href", "src", "action"] {
            let assigned = member
                .strip_prefix(property)
                .is_some_and(|tail| starts_assignment(tail.trim_start()));
            assert!(!assigned, "the app assigns to .{property}");
        }
    }
    let terminal = function_body(&code, "newTerminal");
    let options = first_argument(after_word(terminal, "Terminal").next().unwrap());
    let options: String = options.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        options.contains("linkHandler:{activate(){}}"),
        "xterm.js must have a no-op link handler"
    );
    // A timer runs only a function: a function expression, an arrow or the
    // name of a declared function, never a string or a variable holding one,
    // whatever its name.
    let functions = declared_functions(&code);
    for timer in ["setTimeout", "setInterval"] {
        for rest in after_word(&code, timer) {
            assert!(rest.starts_with('('), "{timer} is only called");
            let argument = first_argument(rest);
            assert!(
                is_function_expression(argument) || functions.contains(&argument),
                "{timer}({argument})"
            );
        }
    }
    // External text reaches the page only through `visible`.
    let assignments: Vec<&str> = after_word(&code, "textContent").collect();
    assert!(!assignments.is_empty());
    for rest in assignments {
        let value = rest
            .strip_prefix('=')
            .filter(|value| !value.starts_with('='))
            .map(str::trim_start)
            .expect("textContent is only assigned");
        assert!(value.starts_with("visible("), "textContent = {value:.40}");
    }
}

// T-RENDER mutations, each failing this test: make the body of `visible`
// `return String(value);` (keeping `CONTROL`), replace with something other
// than `\xNN`, or drop C0, DEL or C1 code points (any of the representative
// ones below) from `CONTROL`; let `CONTROL` match printable text.
// Drop any tested bidi or zero-width format character from CONTROL or stop
// escaping them as \u{...}.
// Remove the `g` flag of `CONTROL` (only the first match would be escaped)
// or add another flag; remove `.padStart(2, "0")` or `.padStart(4, "0")`, or
// change a width, the `0xff` boundary, `charCodeAt` or the radix of
// `toString`.
#[test]
fn t_render_visible_escapes_control_characters_and_keeps_text() {
    let script = std::str::from_utf8(served(APP_JS)).unwrap();
    let code = code_only(script);
    // Every match is replaced, not only the first.
    assert_eq!(regex_flags(script, "CONTROL"), "g", "the flags of CONTROL");
    // `visible` returns its argument with every `CONTROL` match replaced by
    // this function. The tests cannot run JavaScript, so the replacement is
    // checked as written here, and its output in a headed browser (#123).
    let body = function_body(&code, "visible");
    // `code_only` keeps byte offsets, so the same range of the source is the
    // body as written, with its literals.
    let start = body.as_ptr() as usize - code.as_ptr() as usize;
    let written: String = script[start..start + body.len()]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert_eq!(
        written,
        concat!(
            r#"{returnString(value).replace(CONTROL,(c)=>{"#,
            r#"constpoint=c.charCodeAt(0);"#,
            r#"consthex=point.toString(16);"#,
            r#"returnpoint<=0xff?"\\x"+hex.padStart(2,"0"):"\\u{"+hex.padStart(4,"0")+"}";"#,
            r#"});}"#,
        ),
        "the replacement of visible"
    );
    // The code points `CONTROL` matches, read from the pattern itself.
    let control = Pattern::parse(regex_literal(script, "CONTROL"));
    for point in [
        0x00, 0x01, 0x07, 0x08, 0x09, 0x0a, 0x0d, 0x1b, 0x1f, 0x7f, 0x80, 0x85, 0x9b, 0x9d, 0x9f,
        0x061c, 0x200b, 0x200d, 0x200f, 0x202a, 0x202e, 0x2066, 0x2069, 0xfeff,
    ] {
        let c = char::from_u32(point).unwrap();
        assert!(control.matches(c), "U+{point:04X} is not escaped");
    }
    for c in [
        'a', 'Z', '0', ' ', '<', '>', '&', '"', '\'', '/', '~', 'é', '日',
    ] {
        assert!(!control.matches(c), "{c:?} is escaped");
    }
    // A title with markup, controls and format characters as the replacement
    // above shows it, applied to every match.
    let title =
        "<b onclick=\"x\">Title</b> \u{1b}[31mred\u{7}\u{7f}\u{9b}2J & é\u{202e}\u{200b}\u{61c}";
    let shown: String = title
        .chars()
        .map(|c| match (control.matches(c), c as u32) {
            (true, point @ 0..=0xff) => format!("\\x{point:02x}"),
            (true, point) => format!("\\u{{{point:04x}}}"),
            (false, _) => c.to_string(),
        })
        .collect();
    assert_eq!(
        shown,
        r#"<b onclick="x">Title</b> \x1b[31mred\x07\x7f\x9b2J & é\u{202e}\u{200b}\u{061c}"#
    );
}

// Mutations, each failing this test: keep the 64-page bound, or any bound
// other than the pages of a full snapshot plus one; keep a cursor between
// polls (`overview.… = cursor`) or start a poll from a saved cursor.
#[test]
fn t_overview_poll_reads_one_whole_snapshot() {
    let script = std::str::from_utf8(served(APP_JS)).unwrap();
    let code = code_only(script);
    let declaration = "const OVERVIEW_PAGES = ";
    let at = code.find(declaration).expect("const OVERVIEW_PAGES") + declaration.len();
    let digits = &code[at..at + code[at..].find(';').unwrap()];
    let pages: usize = digits.parse().unwrap();
    assert_eq!(
        pages,
        COCKPIT_SNAPSHOT_BYTES.div_ceil(COCKPIT_OVERVIEW_PAGE_BYTES) + 1
    );
    // Each poll starts from the first page and keeps nothing for the next.
    let body = function_body(&code, "readOverview");
    let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("letcursor=null;"),
        "readOverview: {compact:.80}"
    );
    for rest in after_word(body, "overview") {
        let member = rest.strip_prefix('.').map(str::trim_start).unwrap_or("");
        let name = &member[..member.find(|c: char| !is_word(c)).unwrap_or(member.len())];
        let assigned = starts_assignment(member[name.len()..].trim_start());
        assert!(!assigned, "readOverview keeps overview.{name}");
    }
}

// A tmux card shows `last_activity` (whole seconds since the epoch) as a
// local time, and only a positive value that is a valid date. Mutations, each
// failing this test: drop `epochClock` from the `last_activity` line, also
// render `last_activity` through the shared list (any quote), drop the
// safe-integer guard, the sign check or the bound, let 0 through, or change
// the bound.
#[test]
fn terminal_last_activity_is_shown_as_a_local_time() {
    let script = std::str::from_utf8(served(APP_JS)).unwrap();
    let code = code_with_strings(script);
    let compact = |text: &str| -> String { text.chars().filter(|c| !c.is_whitespace()).collect() };
    let fields = compact(function_body(&code, "terminalFields"));
    assert!(
        fields.contains(r#"["last_activity",sourceText(item.last_activity,epochClock)]"#),
        "terminalFields: {fields}"
    );
    // In the body as written, so a name in any kind of quote is counted: the
    // name of the line and `item.last_activity`, nothing else. The body's
    // range comes from `code_only`, whose braces exclude comments and
    // literals and whose byte offsets are those of the source.
    let blank = code_only(script);
    let body = function_body(&blank, "terminalFields");
    let start = body.as_ptr() as usize - blank.as_ptr() as usize;
    let raw = &script[start..start + body.len()];
    assert_eq!(
        raw.matches("last_activity").count(),
        2,
        "terminalFields renders last_activity once: {raw}"
    );
    let formatter = compact(function_body(&code, "epochClock"));
    for guard in [
        "Number.isSafeInteger(seconds)",
        "seconds>0",
        "seconds<=MAX_DATE_SECONDS",
        "?clock(seconds*1000):String(seconds)",
    ] {
        assert!(
            formatter.contains(guard),
            "epochClock lacks {guard}: {formatter}"
        );
    }
    // The bound is the largest ECMAScript time value (8.64e15 ms) in seconds.
    let declaration = "constMAX_DATE_SECONDS=";
    let whole = compact(&code);
    let at = whole.find(declaration).expect("const MAX_DATE_SECONDS") + declaration.len();
    let bound: f64 = whole[at..at + whole[at..].find(';').unwrap()]
        .parse()
        .unwrap();
    assert_eq!(bound * 1000.0, 8.64e15);
}

// Sol r3 M4 mutations, each failing this test: describe a Ghostty Discover
// candidate from `overview.tasks` (read it in `taskIdText` or
// `associationGroup`, or pass it from `discoverGhostty` or `renderGhostty`).
// The page then joins a Discover reply with an earlier overview and shows its
// values as runtime. B2 r1 M4 mutation: draw an expired or refused reply with
// its associations (`const association = terminal.association`).
#[test]
fn t_discover_candidates_join_no_other_reply() {
    let script = std::str::from_utf8(served(APP_JS)).unwrap();
    let code = code_only(script);
    for name in [
        "discoverGhostty",
        "renderGhostty",
        "ghosttyAfterRefusal",
        "ghosttyAfterDiscover",
        "ghosttyRows",
        "associationGroup",
        "taskIdText",
    ] {
        let body = function_body(&code, name);
        assert!(
            after_word(body, "overview").next().is_none(),
            "{name} reads the overview state"
        );
    }
    let body = function_body(&code, "discoverGhostty");
    let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("renderGhostty(ghosttyAfterDiscover(ghosttyShown.value,value),null)"),
        "discoverGhostty: {compact:.80}"
    );
    let body = function_body(&code, "renderGhostty");
    let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("constassociation=live?terminal.association:null;")
            && compact.contains("associationGroup(groups,association,\"\",worktrees,null)"),
        "renderGhostty: {compact:.80}"
    );
}

// B2 r1 M4 mutations, each failing this test: let an expired tmux row drop
// its binding (`binding: null`); let an expired or refused Ghostty row draw
// its binding as current (`showBinding(item, terminal.binding, …)` alone);
// stop redrawing the last Ghostty list on a busy or rate-limited Discover.
// B2 r1 M8 mutations: show an Issue that is not a decimal string, or show the
// stored Issue without `bindingIssue`.
#[test]
fn t_binding_display_is_never_none_after_a_failed_or_expired_read() {
    let script = std::str::from_utf8(served(APP_JS)).unwrap();
    let code = code_only(script);
    let compact = |name: &str| -> String {
        function_body(&code, name)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect()
    };
    assert!(
        compact("currentTerminal").contains("binding:expiredBinding(item.binding),"),
        "an expired tmux row keeps a binding state"
    );
    let expired = compact("expiredBinding");
    assert!(
        expired.starts_with("{if(!binding||typeofbinding!==\"\"){return{state:\"\",reason};}"),
        "no binding becomes unknown: {expired:.80}"
    );
    let render = compact("renderGhostty");
    assert!(
        render.contains("if(live){showBinding(item,terminal.binding,terminal.candidate_code);}else{showBinding(item,expiredBinding(terminal.binding,reason));}"),
        "renderGhostty: {render:.80}"
    );
    let discover = compact("discoverGhostty");
    assert!(
        discover.contains(
            "renderGhostty(ghosttyAfterRefusal(ghosttyShown.value,value,reason),reason);"
        ),
        "a failed Discover redraws the last list: {discover:.80}"
    );
    assert!(
        compact("checkTerminals").contains("renderGhostty(ghosttyShown.value,null);"),
        "the expiry timer redraws the Ghostty list"
    );
    assert!(
        script.contains(r##"return typeof issue === "string" && /^[0-9]+$/.test(issue) ? "#" + issue : "unknown";"##),
        "an Issue is shown only as a decimal string"
    );
    let show = compact("showBinding");
    assert!(
        show.contains("bindingIssue(old.issue)"),
        "showBinding: {show:.80}"
    );
    assert!(
        !show.contains(".issue??"),
        "showBinding shows a raw Issue value"
    );
}

// B2 r2 M4 mutations, each failing this test: drop `terminal_binding` from
// the kinds `renderOverview` hands to `renderTerminals` (a closed pane's
// binding row then never reaches the terminals list); stop drawing that row
// in `renderTerminals`; draw a failed Discover from anything but the shown
// state merged with the reply (`ghosttyAfterRefusal`), so the shown Goal and
// Issue vanish. This checks the data flow in the served script, with string
// literals read; no JavaScript engine runs in these tests.
#[test]
fn closed_pane_and_failed_discover_bindings_stay_on_the_page() {
    let script = std::str::from_utf8(served(APP_JS)).unwrap();
    let code = code_with_strings(script);
    let compact = |name: &str| -> String {
        function_body(&code, name)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect()
    };
    let overview = compact("renderOverview");
    assert!(
        overview.contains(
            r#"item.kind==="worktree"||item.kind==="terminal_binding"){terminals.push(item);}"#
        ),
        "renderOverview drops closed panes' binding rows: {overview:.120}"
    );
    assert!(overview.ends_with("renderTerminals(terminals);}"));
    let terminals = compact("renderTerminals");
    assert!(
        terminals.contains(
            r#"showBinding(box,item.binding,item.candidate_code);if(item.kind==="terminal_binding"){nodes.push(box);continue;}"#
        ),
        "renderTerminals: {terminals:.120}"
    );
    assert!(terminals.contains(r#"$("terminals").replaceChildren(...nodes);"#));
    let discover = compact("discoverGhostty");
    assert!(
        discover.contains(
            r#"constreason=status===429?"rate_limited":reasonOf(value,status);renderGhostty(ghosttyAfterRefusal(ghosttyShown.value,value,reason),reason);ghosttyRefusal(status,value);return;}"#
        ),
        "a failed Discover keeps the last list: {discover:.160}"
    );
    // A kept list is drawn with each binding stale or unknown for the reason.
    let render = compact("renderGhostty");
    assert!(render.contains("showBinding(item,expiredBinding(terminal.binding,reason));"));
    assert!(render.contains(r#"$("ghostty-list").replaceChildren("#));
}

/// The byte range of `inner` within `outer`, which it borrows from.
fn span(outer: &str, inner: &str) -> std::ops::Range<usize> {
    let start = inner.as_ptr() as usize - outer.as_ptr() as usize;
    start..start + inner.len()
}

// B2 r3 M4 mutations, each failing this test:
// - set `ghosttyShown.value` anywhere but `renderGhostty` (the drawn state)
//   and `retireSession` (the session ends), e.g. back to `null` after a
//   refusal that carries rows, so a later failure or `429` finds no list
//   and the rows go;
// - write `ghostty-list` anywhere but those two, e.g. draw a refusal's
//   `stale_bindings` alone, or empty the list after drawing it;
// - in `ghosttyAfterRefusal`, drop `expiredBinding(binding, reason)` for a
//   shown row the reply does not carry, drop the push of a carried row not
//   yet shown, or return the reply's rows instead of the shown state;
// - in `ghosttyAfterDiscover`, return the reply alone when
//   `stale_bindings_partial` is set, or drop the shown rows it does not carry;
// - in `renderGhostty`, stop drawing the state's `stale_bindings`.
// The harness runs no JavaScript: this reads every write to the shown
// Ghostty state in the served script and the data flow of both merges.
// The rendered sequences were run once outside the tests (see
// doc/verification/issue-122-assoc.md, "Step B2 round 3 fix").
#[test]
fn ghostty_rows_are_replaced_only_by_rows_or_kept_with_a_reason() {
    let script = std::str::from_utf8(served(APP_JS)).unwrap();
    let code = code_with_strings(script);
    let writers = [
        span(&code, function_body(&code, "renderGhostty")),
        span(&code, function_body(&code, "retireSession")),
    ];
    let inside_writer = |at: usize| writers.iter().any(|range| range.contains(&at));
    for (at, _) in code.match_indices("ghosttyShown") {
        let rest = code[at + "ghosttyShown".len()..].trim_start();
        let Some(member) = rest.strip_prefix('.') else {
            continue;
        };
        let member = member.trim_start();
        let name = &member[..member.find(|c: char| !is_word(c)).unwrap_or(member.len())];
        if name == "value" && starts_assignment(member[name.len()..].trim_start()) {
            assert!(inside_writer(at), "ghosttyShown.value set at byte {at}");
        }
    }
    let lists: Vec<usize> = code
        .match_indices(r#""ghostty-list""#)
        .map(|(at, _)| at)
        .collect();
    assert_eq!(lists.len(), 2, "ghostty-list is written by two functions");
    for at in lists {
        assert!(inside_writer(at), "ghostty-list written at byte {at}");
    }

    let compact = |name: &str| -> String {
        function_body(&code, name)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect()
    };
    let render = compact("renderGhostty");
    assert!(render.contains("...ghosttyStaleBindings(value),);ghosttyShown.value=value;"));
    let refused = compact("ghosttyAfterRefusal");
    for part in [
        ".map((binding)=>take(binding)??expiredBinding(binding,reason));",
        "if(id===null||!placed.has(id)){stale.push(binding);}",
        "returnObject.assign({},shown,{terminals,stale_bindings:stale});",
    ] {
        assert!(refused.contains(part), "ghosttyAfterRefusal lacks {part}");
    }
    let partial = compact("ghosttyAfterDiscover");
    for part in [
        "if(value.stale_bindings_partial!==true){returnvalue;}",
        r#"for(constbindingofghosttyRows(shown)){constid=ghosttyBindingId(binding);if(id!==null&&!carried.has(id)){carried.add(id);stale.push(expiredBinding(binding,"stale_bindings_partial"));}}"#,
        "returnObject.assign({},value,{stale_bindings:stale});",
    ] {
        assert!(partial.contains(part), "ghosttyAfterDiscover lacks {part}");
    }
}

// Mutations: narrow PASTE_CONTROL to CR and LF, include tab, or bypass the
// confirmation guard so dismissing it allows a delivery.
// Add the `g` (or `y`) flag to PASTE_CONTROL: `.test()` would then keep
// `lastIndex` and miss a control character before it in a later paste.
#[test]
fn t_paste_requires_confirmation_for_non_tab_controls() {
    let script = std::str::from_utf8(served(APP_JS)).unwrap();
    assert_eq!(
        regex_flags(script, "PASTE_CONTROL"),
        "",
        "the flags of PASTE_CONTROL"
    );
    let controls = Pattern::parse(regex_literal(script, "PASTE_CONTROL"));
    for point in (0x00..=0x1f).chain(0x7f..=0x9f) {
        let c = char::from_u32(point).unwrap();
        assert_eq!(controls.matches(c), c != '\t', "paste of U+{point:04X}");
    }
    for c in [' ', '~', 'é', '日'] {
        assert!(!controls.matches(c), "paste of {c:?}");
    }
    let code = code_only(script);
    let body = function_body(&code, "bindInput");
    let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact
            .contains(r#"if(PASTE_CONTROL.test(pasted)&&!window.confirm("")){return;}sendBytes("#),
        "the paste handler must stop on cancellation before sending"
    );
}

// Vendored asset mutations: change a byte of the vendored xterm.js or
// xterm.css, or serve another file at a vendored path.
#[test]
fn t_render_vendored_xterm_matches_the_recorded_digests() {
    let js = include_bytes!("../../assets/vendor/xterm-5.5.0/xterm.js");
    let css = include_bytes!("../../assets/vendor/xterm-5.5.0/xterm.css");
    assert_eq!(sha256(js), XTERM_JS_SHA256);
    assert_eq!(sha256(css), XTERM_CSS_SHA256);
    assert_eq!(sha256(served(XTERM_JS)), XTERM_JS_SHA256);
    assert_eq!(sha256(served(XTERM_CSS)), XTERM_CSS_SHA256);
}

// T-PRIVATE-BROWSER mutations: echo the view token or the launch code in an
// overview page (for example its cursor), an error body or a Ghostty reply,
// or return the launch code with the token.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t_private_browser_http_credentials_only_in_their_carrying_messages() {
    let (overview, start) = OverviewClient::channel();
    // A state directory that does not exist: discovery reports `rrxd_absent`.
    let absent = format!("rrx-cockpit-absent-{}", Uuid::new_v4());
    let sweep = start(std::env::temp_dir().join(absent));
    let server = Arc::new(Server {
        host: HOST.into(),
        origin: ORIGIN.into(),
        state: State::disabled(),
        overview,
    });
    let code = server.state.issue(true).unwrap().code;
    let reply = dispatch(&server, api("/api/session", json!({ "code": code }))).await;
    assert_eq!(reply.status(), StatusCode::OK);
    let exchange = body(reply).await;
    let session: Value = serde_json::from_slice(&exchange).unwrap();
    let token = session["token"].as_str().unwrap().to_owned();
    let exchange = String::from_utf8_lossy(&exchange);
    assert!(exchange.contains(&token));
    assert!(!exchange.contains(&code));

    let mut replies = Vec::new();
    let mut page = Value::Null;
    for _ in 0..200 {
        let request = authorized("/api/overview", json!({ "cursor": token }), &token);
        let reply = dispatch(&server, request).await;
        assert_eq!(reply.status(), StatusCode::OK);
        let bytes = body(reply).await;
        page = serde_json::from_slice(&bytes).unwrap();
        replies.push(bytes);
        if page["banner"] == "rrxd_absent" {
            break;
        }
        time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(page["banner"], "rrxd_absent");
    let fields = page.as_object().unwrap();
    assert!(
        fields
            .keys()
            .all(|key| ["banner", "items", "next"].contains(&key.as_str()))
    );

    let focus_target = "ab".repeat(32);
    for request in [
        authorized("/api/overview", json!({ "extra": code }), &token),
        authorized("/api/overview", json!({}), &code),
        authorized("/api/ghostty/discover", json!({}), &token),
        authorized(
            "/api/ghostty/focus",
            json!({ "target_token": focus_target }),
            &token,
        ),
        authorized(
            "/api/ghostty/focus",
            json!({ "target_token": token }),
            &token,
        ),
        authorized("/api/control", json!({ "token": token }), &token),
        api("/api/session", json!({ "code": code })),
        api("/api/session", json!({ "code": token })),
    ] {
        let reply = dispatch(&server, request).await;
        assert!(!reply.status().is_success(), "{}", reply.status());
        replies.push(body(reply).await);
    }
    let reply = dispatch(&server, authorized("/api/session/end", json!({}), &token)).await;
    assert_eq!(reply.status(), StatusCode::OK);
    replies.push(body(reply).await);
    let reply = dispatch(&server, authorized("/api/overview", json!({}), &token)).await;
    assert_eq!(reply.status(), StatusCode::UNAUTHORIZED);
    replies.push(body(reply).await);
    sweep.abort();

    for reply in &replies {
        let text = String::from_utf8_lossy(reply);
        assert!(!text.contains(&token), "{text:.200}");
        assert!(!text.contains(&code), "{text:.200}");
    }
}

/// The overview pages of the populated rows, read to the end, with the
/// session's credentials.
struct PopulatedPages {
    texts: Vec<String>,
    pages: Vec<Value>,
    token: String,
    code: String,
}

/// Serves the populated projection with the selected terminal adapters.
async fn populated_server(public: &str, private: &str, state: Arc<State>) -> Arc<Server> {
    let overview = crate::cockpit::projection::tests::populated_overview(public, private).await;
    Arc::new(Server {
        host: HOST.into(),
        origin: ORIGIN.into(),
        state,
        overview,
    })
}

/// Read every overview page using a newly exchanged session token.
async fn populated_pages(server: &Arc<Server>) -> PopulatedPages {
    let code = server.state.issue(true).unwrap().code;
    let reply = dispatch(server, api("/api/session", json!({ "code": code }))).await;
    let session: Value = serde_json::from_slice(&body(reply).await).unwrap();
    let token = session["token"].as_str().unwrap().to_owned();
    let mut texts = Vec::new();
    let mut pages = Vec::new();
    let mut cursor = Value::Null;
    loop {
        let request = authorized("/api/overview", json!({ "cursor": cursor }), &token);
        let reply = dispatch(server, request).await;
        assert_eq!(reply.status(), StatusCode::OK);
        let bytes = body(reply).await;
        let page: Value = serde_json::from_slice(&bytes).unwrap();
        texts.push(String::from_utf8(bytes.to_vec()).unwrap());
        let next = page["next"].clone();
        pages.push(page);
        if next.is_null() {
            break;
        }
        cursor = next;
    }
    PopulatedPages {
        texts,
        pages,
        token,
        code,
    }
}

// Mutations, each failing this test: join the keys of a path into one
// string (so a single key `details/name` reads as the approved `details`
// then `name`), or approve a path by prefix.
#[test]
fn t_private_browser_key_paths_keep_key_boundaries() {
    let allowed = approved_overview_paths();
    let nested = json!({ "items": [{ "details": { "name": { "is": "absent" } } }] });
    assert!(all_key_paths(&nested).is_subset(&allowed));
    for joined in [
        json!({ "items": [{ "details/name": { "is": "absent" } }] }),
        json!({ "items": [{ "details": { "name/is": "absent" } }] }),
        json!({ "items/details": [] }),
    ] {
        let paths = all_key_paths(&joined);
        assert!(!paths.is_subset(&allowed), "{paths:?} is approved");
    }
}

// T-PRIVATE-BROWSER mutations, each failing this test: add a key at any depth
// of an overview item (a Project's details or repository, a Goal's status, a
// Task's phase or location), also a single key that contains `/`; serialise
// a raw stored row into an item or a native identity into a binding; drop
// a binding or candidate from either adapter's response; drop a public marker.
#[tokio::test(start_paused = true)]
async fn t_private_browser_http_overview_of_populated_rows_has_approved_key_paths() {
    use crate::{
        cockpit::{
            binding::DisplayIndex,
            ghostty::{Fixture, LISTED},
            tmux::browser_binding_fixture,
        },
        domain::{BindingId, GoalId, ProjectId},
        runtime::control::{
            TerminalBinding, TerminalBindingState, TerminalBindingTarget, WorktreeKey,
        },
    };

    let public = format!("synthetic-public-{}", Uuid::new_v4());
    let private = format!("synthetic-private-{}", Uuid::new_v4());
    let (tmux, tmux_targets) = browser_binding_fixture().await;
    let ghostty = Fixture::proven(&[LISTED]);
    let ghostty_targets =
        ["fixture-terminal", "unobserved-ghostty-terminal"].map(|id| ghostty.binding_target(id));
    let mut bindings = DisplayIndex::default();
    let root = PathBuf::from("/synthetic/bound-worktree");
    let targets = tmux_targets.iter().chain(&ghostty_targets);
    let mut ids = Vec::new();
    for target in targets.clone() {
        let id = BindingId::new();
        ids.push(id);
        bindings
            .insert(TerminalBinding {
                id,
                version: 7,
                project_id: ProjectId::new(),
                goal: Some(GoalId::new()),
                issue: Some(122),
                target: target.clone(),
                worktree: WorktreeKey {
                    common_dir: root.join(".git"),
                    git_dir: root.join(".git"),
                    worktree_root: root.clone(),
                    root_dev: 1,
                    root_ino: 2,
                    base_root_commits: vec!["a".repeat(40)],
                },
                confirmed_at: 0,
                updated_at: 0,
                state: TerminalBindingState::Live,
            })
            .unwrap();
    }
    let state = State::with_terminals(tmux.adapter.clone(), ghostty.adapter());
    state.bindings.publish_fixture(bindings);
    let server = populated_server(&public, &private, state).await;
    let read = populated_pages(&server).await;
    let reply = dispatch(
        &server,
        authorized("/api/ghostty/discover", json!({}), &read.token),
    )
    .await;
    assert_eq!(reply.status(), StatusCode::OK);
    let discover_text = String::from_utf8(body(reply).await.to_vec()).unwrap();
    let discover: Value = serde_json::from_str(&discover_text).unwrap();

    let assert_binding = |binding: &Value, id: BindingId, target: &str| {
        assert_eq!(binding["id"], json!(id));
        assert_eq!(binding["state"], "stale", "{binding}");
        assert_eq!(binding["old"]["target"], "bound", "{binding}");
        assert_eq!(binding["old"]["worktree_key"]["worktree_root"], json!(root));
        assert_eq!(binding["current"]["target"], target, "{binding}");
    };
    let assert_code = |row: &Value| {
        let code = row["candidate_code"].as_str().expect("candidate code");
        assert_eq!(code.len(), 8);
    };
    let tmux_rows = read.pages[0]["terminals"].as_array().unwrap();
    let pane = tmux_rows
        .iter()
        .find(|row| row["kind"] == "terminal")
        .unwrap();
    let unobserved = tmux_rows
        .iter()
        .find(|row| row["kind"] == "terminal_binding")
        .unwrap();
    assert_binding(&pane["binding"], ids[0], "same");
    assert_code(pane);
    assert_binding(&unobserved["binding"], ids[1], "not_observed");
    assert_binding(&discover["terminals"][0]["binding"], ids[2], "same");
    assert_code(&discover["terminals"][0]);
    assert_binding(&discover["stale_bindings"][0], ids[3], "not_observed");

    // Values are checked as well as keys, including leaks inside an allowed string field.
    for target in targets {
        let markers = match target {
            TerminalBindingTarget::Tmux {
                generation,
                session_id,
                window_id,
                pane_id,
                pane_pid,
            } => vec![
                generation.socket_path.as_str(),
                session_id.as_str(),
                window_id.as_str(),
                pane_id.as_str(),
                pane_pid.as_str(),
                generation.server_pid.as_str(),
                generation.start_time.as_str(),
            ],
            TerminalBindingTarget::Ghostty {
                generation,
                terminal_id,
            } => vec![
                generation.executable_path.to_str().unwrap(),
                terminal_id.as_str(),
            ],
        };
        for text in read.texts.iter().chain(std::iter::once(&discover_text)) {
            for &marker in &markers {
                let leaked = if marker.bytes().all(|byte| byte.is_ascii_digit()) {
                    text.contains(&format!("\"{marker}\""))
                } else {
                    text.contains(marker)
                };
                assert!(!leaked, "native identity value {marker:?}");
            }
        }
    }
    let approved_discover =
        approved_response_paths(DISCOVER_PATHS, &["/terminals/binding", "/stale_bindings"]);
    for path in all_key_paths(&discover) {
        assert!(approved_discover.contains(&path), "Discover path {path:?}");
    }

    let items: Vec<&Value> = read
        .pages
        .iter()
        .flat_map(|page| page["items"].as_array().unwrap())
        .collect();

    // The populated rows are there before their keys are checked.
    let of = |kind: &str| -> Vec<&Value> {
        items
            .iter()
            .copied()
            .filter(|item| item["kind"] == kind)
            .collect()
    };
    assert_eq!(of("scope").len(), 3, "Projects, Goals and Tasks scopes");
    let projects = of("project");
    assert_eq!(projects.len(), 1);
    let details = &projects[0]["details"];
    assert!(details["root"]["value"].is_string());
    assert!(details["repository"]["value"]["base_root_commits"][0].is_string());
    assert!(projects[0]["observed_at_ms"].is_number());
    let goals = of("goal");
    assert_eq!(goals.len(), 1);
    assert!(goals[0]["title"]["value"].is_string());
    assert!(goals[0]["status"]["observed_at_ms"].is_number());
    let tasks = of("task");
    assert_eq!(tasks.len(), 3);
    let phases: Vec<&Value> = tasks
        .iter()
        .map(|task| &task["details"]["phase"]["value"])
        .collect();
    let stored = |phase: &&Value| phase["stored"]["name"].is_string();
    let step = |phase: &&Value| phase["pipeline_step"]["kind"].is_string();
    let located = |task: &&Value| task["details"]["worktree"]["value"].is_string();
    assert!(phases.iter().any(stored));
    assert!(phases.iter().any(step));
    assert!(tasks.iter().any(located));
    assert!(tasks.iter().any(|task| task["withheld"] == "too_large"));

    // The public synthetic marker reaches each public text field.
    let carries = |field: &Value, expected: String| {
        assert_eq!(field["value"].as_str(), Some(expected.as_str()), "{field}");
    };
    carries(&details["name"], format!("Project {public}"));
    carries(&details["root"], format!("/synthetic/{public}/root"));
    carries(&goals[0]["title"], format!("Goal {public}"));
    let readable: Vec<&&Value> = tasks
        .iter()
        .filter(|task| task["details"].is_object())
        .collect();
    assert_eq!(readable.len(), 2);
    for task in readable {
        carries(&task["details"]["title"], format!("Task {public}"));
        carries(
            &task["details"]["worktree"],
            format!("/synthetic/{public}/worktrees/task"),
        );
    }

    let allowed = approved_overview_paths();
    for page in &read.pages {
        for path in all_key_paths(page) {
            assert!(allowed.contains(&path), "overview path {path:?}");
        }
    }
}

// T-PRIVATE-BROWSER mutations, each failing this test: put the rrxd identity
// (its state path) into an overview page or its banner; echo the view token
// or the launch code into a page, for example in its cursor.
#[tokio::test(start_paused = true)]
async fn t_private_browser_http_overview_carries_no_private_marker_or_credential() {
    let public = format!("synthetic-public-{}", Uuid::new_v4());
    let private = format!("synthetic-private-{}", Uuid::new_v4());
    let server = populated_server(&public, &private, State::disabled()).await;
    let read = populated_pages(&server).await;
    // The pages are the populated ones, so the absences below are not of an
    // empty read.
    assert!(read.texts.iter().any(|text| text.contains(&public)));
    for text in &read.texts {
        assert!(!text.contains(&private), "{text:.200}");
        assert!(!text.contains(&read.token), "{text:.200}");
        assert!(!text.contains(&read.code), "{text:.200}");
    }
}

/// Read messages up to the next one of this type, keeping the text of each.
/// Fails within `UNTIL`, naming the missing type and the types received, even
/// while other messages (frames) keep arriving.
async fn until(client: &mut Memory, seen: &mut Vec<String>, kind: &str) -> Value {
    let start = seen.len();
    let wait = async {
        loop {
            let Message::Text(text) = next_ws(client).await else {
                panic!("the connection ended before {kind}");
            };
            seen.push(text.as_str().to_owned());
            let value: Value = serde_json::from_str(text.as_str()).unwrap();
            if value["type"] == kind {
                return value;
            }
        }
    };
    let result = time::timeout(UNTIL, wait).await;
    result.unwrap_or_else(|_| {
        let types: Vec<String> = seen[start..].iter().map(|text| type_of(text)).collect();
        panic!("no {kind} within {UNTIL:?}; received {types:?}")
    })
}

fn type_of(text: &str) -> String {
    let message: Value = serde_json::from_str(text).unwrap();
    message["type"].to_string()
}

/// The next started delivery, within `UNTIL`.
async fn next_spawn(spawned: &mut mpsc::UnboundedReceiver<Spawned>) -> Spawned {
    time::timeout(UNTIL, spawned.recv())
        .await
        .expect("no delivery started within UNTIL")
        .expect("the spawner ended")
}

/// The fields each server message may carry; nested keys are listed as
/// paths.
fn allowed_paths(kind: &str) -> Vec<String> {
    let fields: &[&str] = match kind {
        "ready" => &["connection_id", "type"],
        "frame" => &[
            "alternate_on",
            "cells",
            "cursor",
            "frame_id",
            "height",
            "mode_on",
            "target_token",
            "type",
            "width",
        ],
        "grant" => &["grant_id", "type"],
        "refused" => &["delivery_id", "reason", "type"],
        "delivery" => &["connection_id", "delivery_id", "outcome", "reason", "type"],
        "revoked" => &["deliveries", "reason", "type"],
        other => panic!("unexpected message type {other}"),
    };
    let mut paths: Vec<String> = fields.iter().map(|field| format!("/{field}")).collect();
    if kind == "revoked" {
        for field in DELIVERY_FIELDS {
            paths.push(format!("/deliveries/{field}"));
        }
    }
    paths
}

/// The delivery entries of a list, each checked to be a full entry with only
/// the approved fields.
fn delivery_entries(list: &Value) -> &Vec<Value> {
    let entries = list.as_array().expect("a delivery list");
    for entry in entries {
        let fields = entry.as_object().unwrap();
        for key in DELIVERY_REQUIRED {
            assert!(fields.contains_key(key), "{entry}");
        }
        assert!(
            fields
                .keys()
                .all(|key| DELIVERY_FIELDS.contains(&key.as_str())),
            "{entry}"
        );
    }
    entries
}

// T-PRIVATE-BROWSER mutations, each failing this test: echo the view token
// in `ready` or a refusal; add a field to a frame (for example a serialised
// pane identity); add a key to a `revoked` delivery entry only (not to
// `delivery`) or to a logout reply entry; carry a credential in a delivery
// report, `revoked`, the logout reply or the delivery ring. Every expected
// message is waited for with a deadline, so dropping one fails in bounded
// time.
#[tokio::test]
async fn t_private_browser_websocket_messages_carry_no_credentials() {
    let (state, fake, mut spawned) = fixture();
    let code = state.issue(true).unwrap().code;
    let token = state.exchange(&code).unwrap().token;
    let session = state.authenticate(&token).unwrap();
    let (mut client, worker) = memory_handler(&state, fake.target).await;
    send_ws_json(&mut client, json!({ "type": "auth", "token": token })).await;
    let mut seen = Vec::new();
    until(&mut client, &mut seen, "ready").await;
    let frame = until(&mut client, &mut seen, "frame").await;
    let request = json!({ "type": "grant_request", "target_token": fake.target });
    send_ws_json(&mut client, request).await;
    let grant = until(&mut client, &mut seen, "grant").await;
    send_ws_json(&mut client, json!({ "type": "input", "token": token })).await;
    until(&mut client, &mut seen, "refused").await;
    send_input(&mut client, &grant, &frame).await;
    next_spawn(&mut spawned)
        .await
        .finish(Outcome::AcceptedByTmux);
    until(&mut client, &mut seen, "delivery").await;

    // A second delivery is in flight when the session ends (logout), so
    // `revoked` and the logout reply each list it.
    let frame = until(&mut client, &mut seen, "frame").await;
    let input = json!({
        "type": "input", "grant_id": grant["grant_id"], "delivery_id": 2,
        "seen_frame_id": frame["frame_id"], "bytes": MARKER.as_bytes(),
    });
    send_ws_json(&mut client, input).await;
    let held = next_spawn(&mut spawned).await;
    let end = tokio::spawn({
        let server = server(state.clone());
        let token = token.clone();
        async move {
            let reply = dispatch(&server, authorized("/api/session/end", json!({}), &token)).await;
            assert_eq!(reply.status(), StatusCode::OK);
            body(reply).await
        }
    });
    time::timeout(UNTIL, async {
        while state.session_live(session) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the session ended");
    held.finish(Outcome::Unknown);
    let revoked = until(&mut client, &mut seen, "revoked").await;
    let ended = time::timeout(UNTIL, end)
        .await
        .expect("the logout reply within UNTIL")
        .unwrap();
    while let Message::Text(text) = next_ws(&mut client).await {
        seen.push(text.as_str().to_owned());
    }
    drop(client);
    worker.await.unwrap();

    // Each message type and each delivery list is there before it is checked.
    for kind in ["ready", "frame", "grant", "refused", "delivery", "revoked"] {
        let typed = format!(r#""type":"{kind}""#);
        assert!(seen.iter().any(|text| text.contains(&typed)), "no {kind}");
    }
    let listed = delivery_entries(&revoked["deliveries"]);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["delivery_id"], 2);
    let ended_text = String::from_utf8(ended.to_vec()).unwrap();
    let ended: Value = serde_json::from_str(&ended_text).unwrap();
    let fields = ended.as_object().unwrap();
    assert!(fields.keys().all(|key| key == "deliveries"));
    let listed = delivery_entries(&ended["deliveries"]);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["delivery_id"], 2);

    let ring = state.ring_fixture();
    for text in seen.iter().chain([&ring, &ended_text]) {
        assert!(!text.contains(&token), "{text:.200}");
        assert!(!text.contains(&code), "{text:.200}");
    }
    for text in &seen {
        let message: Value = serde_json::from_str(text).unwrap();
        let allowed: BTreeSet<KeyPath> = allowed_paths(message["type"].as_str().unwrap())
            .iter()
            .map(String::as_str)
            .map(approved_path)
            .collect();
        for path in all_key_paths(&message) {
            assert!(allowed.contains(&path), "{path:?} in {text:.200}");
        }
    }
}
