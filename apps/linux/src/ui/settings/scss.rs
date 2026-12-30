// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Compiling SCSS. It is a program, and its compiler has no limits: one
//! that nests or recurses too deep overflows the stack, which ends the app
//! and its node, and one that loops may not end. What can do so is refused
//! by its text before it is compiled.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use gtk::glib;

/// The most bytes of SCSS.
const MAX_SCSS: usize = 64 << 10;
/// The most brackets inside one another.
const MAX_DEPTH: usize = 100;
/// What a `@for` counts to is less than this.
const MAX_COUNT: f64 = 1e6;
/// Holds what the longest SCSS nests without brackets.
const STACK: usize = 256 << 20;
/// How long it may take to compile.
const LIMIT: Duration = Duration::from_secs(10);
/// The most compiled at once: those over their time go on.
const MAX_RUNNING: usize = 4;

/// Those being compiled.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// The properties some browsers take only with `-webkit-`.
const WEBKIT: &[&str] = &[
    "background-clip",
    "mask",
    "mask-clip",
    "mask-image",
    "mask-origin",
    "mask-position",
    "mask-repeat",
    "mask-size",
    "user-select",
];

/// One of [`RUNNING`].
struct Running;

impl Running {
    fn start() -> Option<Running> {
        let running = Running;
        (RUNNING.fetch_add(1, Ordering::Relaxed) < MAX_RUNNING).then_some(running)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The CSS that SCSS makes, or what is wrong with it.
pub async fn compile(scss: String) -> Result<String, String> {
    let Some(running) = Running::start() else {
        return Err("Earlier SCSS is still compiling. Try again once the app has restarted".into());
    };
    let (done, css) = async_channel::bounded(1);
    let failed = |_| "The SCSS couldn't be compiled".to_owned();
    thread::Builder::new()
        .name("scss".into())
        .stack_size(STACK)
        .spawn(move || {
            let css = to_css(&scss);
            drop(running);
            // Nobody waits for it past its time.
            let _ = done.send_blocking(css);
        })
        .map_err(failed)?;
    match glib::future_with_timeout(LIMIT, css.recv()).await {
        Ok(css) => css.unwrap_or_else(|_| Err("The SCSS couldn't be compiled".into())),
        Err(_) => Err("The SCSS takes too long to compile".into()),
    }
}

/// The CSS that SCSS makes. It can't read files.
fn to_css(scss: &str) -> Result<String, String> {
    if let Some(why) = refuse(scss) {
        return Err(why);
    }
    let options = grass::Options::default().fs(&grass::NullFs).quiet(true);
    match grass::from_string(scss, &options) {
        Ok(css) => Ok(prefixed(&css)),
        Err(e) => Err(match e.kind() {
            grass::ErrorKind::ParseError { message, loc, .. } => {
                format!("Line {}: {message}", loc.begin.line + 1)
            }
            _ => "The SCSS couldn't be read".to_owned(),
        }),
    }
}

/// Adds the [`WEBKIT`] forms the CSS doesn't have. The compiler writes each
/// declaration on a line.
fn prefixed(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    for line in css.split_inclusive('\n') {
        let text = line.trim();
        let found = text.split_once(':').filter(|(property, value)| {
            WEBKIT.contains(property)
                && value.ends_with(';')
                && (*property != "background-clip" || value.contains("text"))
                && !css.contains(&format!("-webkit-{property}:"))
        });
        if found.is_some() {
            out.push_str(&line.replacen(text, &format!("-webkit-{text}"), 1));
        }
        out.push_str(line);
    }
    out
}

/// Why SCSS isn't compiled.
fn refuse(scss: &str) -> Option<String> {
    if scss.len() > MAX_SCSS {
        return Some(format!("At most {} KB of SCSS", MAX_SCSS >> 10));
    }
    let code = code(scss);
    if code.contains('\\') && code.contains('@') {
        // It spells the names of rules, functions and mixins otherwise.
        return Some("With @ rules, a \\ goes only in quotes".into());
    }
    if depth(&code) > MAX_DEPTH {
        return Some(format!("Brackets go at most {MAX_DEPTH} deep"));
    }
    if words(&code).any(|(_, word, _)| word == "@while") {
        return Some("@while may never end: use @for".into());
    }
    let counts = |header: &str| {
        header
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
            .any(|n| n.parse::<f64>().is_ok_and(|n| n >= MAX_COUNT))
    };
    if after(&code, "@for").any(|rest| counts(rest.split('{').next().unwrap_or_default())) {
        return Some("@for counts to less than a million".into());
    }
    recursion(&code).map(|name| format!("{name} uses itself"))
}

/// SCSS without its comments and what its strings say, but with what is
/// interpolated in them. A name is spelled with `-` for each `_`.
fn code(scss: &str) -> String {
    enum In {
        Quotes(char),
        /// An interpolation in quotes, with its open braces.
        Braces(usize),
    }
    let mut out = String::with_capacity(scss.len());
    let mut inside: Vec<In> = Vec::new();
    // In an unquoted URL, `//` is no comment.
    let mut url = false;
    let mut chars = scss.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(In::Quotes(quote)) = inside.last() {
            if c == '\\' {
                chars.next();
            } else if c == *quote {
                out.push(c);
                inside.pop();
            } else if c == '#' && chars.peek() == Some(&'{') {
                chars.next();
                out.push_str("#{");
                inside.push(In::Braces(0));
            }
            continue;
        }
        match (c, chars.peek()) {
            ('/', Some('*')) if !url => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                out.push(' ');
                continue;
            }
            ('/', Some('/')) if !url => {
                chars.by_ref().find(|c| matches!(c, '\n' | '\r' | '\x0c'));
                out.push('\n');
                continue;
            }
            ('"' | '\'', _) => inside.push(In::Quotes(c)),
            ('(', _) => url = out.ends_with("url"),
            (')', _) => url = false,
            ('{', _) => {
                if let Some(In::Braces(open)) = inside.last_mut() {
                    *open += 1;
                }
            }
            ('}', _) => match inside.last_mut() {
                Some(In::Braces(0)) => {
                    inside.pop();
                }
                Some(In::Braces(open)) => *open -= 1,
                _ => {}
            },
            _ => {}
        }
        out.push(if c == '_' { '-' } else { c });
    }
    out
}

fn depth(code: &str) -> usize {
    let (mut depth, mut most) = (0_usize, 0);
    for c in code.chars() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        most = most.max(depth);
    }
    most
}

fn in_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || !c.is_ascii()
}

/// The names in the code, each with the `@`, `$` or `.` it starts with and
/// what comes before and after it.
fn words(code: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let rest = code.get(at..)?;
        let start = at + rest.find(in_name)?;
        let word = code.get(start..)?;
        let len = word.find(|c| !in_name(c)).unwrap_or(word.len());
        at = start + len;
        let before = code.get(..start)?;
        let start = start - usize::from(before.ends_with(['@', '$', '.']));
        Some((code.get(..start)?, code.get(start..at)?, code.get(at..)?))
    })
}

/// What follows each `rule`.
fn after<'a>(code: &'a str, rule: &'a str) -> impl Iterator<Item = &'a str> {
    words(code)
        .filter(move |(_, word, _)| *word == rule)
        .map(|(.., rest)| rest)
}

/// The name that `code` starts with, and what follows it.
fn name(code: &str) -> (&str, &str) {
    let code = code.trim_start();
    code.split_at(code.find(|c| !in_name(c)).unwrap_or(code.len()))
}

/// What is left of a definition: its arguments and its block.
fn block(code: &str) -> &str {
    let mut depth = 0_usize;
    for (at, c) in code.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth <= 1 => return code.get(..at).unwrap_or(code),
            '}' => depth -= 1,
            _ => {}
        }
    }
    code
}

/// A name, and the names it uses.
type Uses<'a> = BTreeMap<&'a str, BTreeSet<&'a str>>;

/// A function or mixin that uses itself, on its own or through others.
fn recursion(code: &str) -> Option<String> {
    let mut functions = Uses::new();
    for rest in after(code, "@function") {
        let (own, rest) = name(rest);
        let calls = words(block(rest)).filter(|(.., rest)| rest.starts_with('('));
        for (_, called, _) in calls {
            // It calls a function by a name that may be made up as it runs.
            if called.trim_start_matches('.') == "call" {
                return Some(own.to_owned());
            }
            functions.entry(own).or_default().insert(called);
        }
    }
    let mut mixins = Uses::new();
    for rest in after(code, "@mixin") {
        let (own, rest) = name(rest);
        let used = after(block(rest), "@include").map(|rest| name(rest).0);
        mixins.entry(own).or_default().extend(used);
    }
    [functions, mixins].iter().find_map(|uses| {
        let mut done = BTreeSet::new();
        uses.keys()
            .find_map(|name| cycle(name, uses, &mut Vec::new(), &mut done))
    })
}

fn cycle<'a>(
    name: &'a str,
    uses: &Uses<'a>,
    path: &mut Vec<&'a str>,
    done: &mut BTreeSet<&'a str>,
) -> Option<String> {
    if path.contains(&name) {
        return Some(name.to_owned());
    }
    if done.contains(name) {
        return None;
    }
    path.push(name);
    let found = uses
        .get(name)
        .and_then(|used| used.iter().find_map(|n| cycle(n, uses, path, done)));
    path.pop();
    done.insert(name);
    found
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// As [`compile`] runs it.
    fn css(scss: &str) -> Result<String, String> {
        let scss = scss.to_owned();
        let thread = thread::Builder::new().stack_size(STACK);
        thread.spawn(move || to_css(&scss)).unwrap().join().unwrap()
    }

    #[test]
    fn scss_compiles_to_css() {
        let made = css("$w: 4px; .emote { &:hover { width: $w * 2 } }").unwrap();
        assert!(made.contains(".emote:hover"), "{made}");
        assert!(made.contains("width: 8px"), "{made}");
        assert_eq!(css("").unwrap(), "");
    }

    #[test]
    fn scss_errors_name_their_line() {
        let e = css(".a { }\n.b { width: $nope }").unwrap_err();
        assert!(e.starts_with("Line 2: "), "{e}");
    }

    #[test]
    fn scss_reads_no_files() {
        let file = concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui/css/chat.css");
        for rule in ["import", "use"] {
            let scss = format!("@{rule} \"{}\";", file.trim_end_matches(".css"));
            assert!(css(&scss).is_err(), "{scss}");
        }
    }

    #[test]
    fn scss_that_uses_itself_is_refused() {
        for scss in [
            "@function f($x) { @return f($x); } .a { width: f(1); }",
            "@function f($x: f()) { @return 1; } .a { width: f(); }",
            "@function a-b() { @return a_b(); } .a { width: a-b(); }",
            "@function é() { @return é(); } .a { width: é(); }",
            "@function f() { @return g(); } @function g() { @return f(); } .a { width: f(); }",
            "@function f() { $a: '}'; @return f(); } .a { width: f(); }",
            "@function f() { @return '#{f()}'; } .a { width: f(); }",
            "@function f() { /* } */ @return f(); } .a { width: f(); }",
            "@function f() { // }\n @return f(); } .a { width: f(); }",
            "@function f() { // }\r @return f(); } .a { width: f(); }",
            "@function/**/f() { @return f(); } .a { width: f(); }",
            "@function f() { $a: url(//b); @return f(); } .a { width: f(); }",
            "@mixin m { .b { @include m; } } .a { @include m; }",
            "@mixin m { @include /**/ m; } .a { @include m; }",
            "@mixin m { @include n; } @mixin n { @include m; } .a { @include m; }",
            "@function f() { @return call(get-function('f')); } .a { width: f(); }",
            "@use 'sass:meta'; @function f() { @return meta.call('f'); } .a { width: f(); }",
        ] {
            let e = css(scss).unwrap_err();
            assert!(e.ends_with(" uses itself"), "{scss}: {e}");
        }
        for scss in [
            r"@function f() { @return \66(); } .a { width: f(); }",
            r"@\66unction f() { @return f(); } .a { width: f(); }",
        ] {
            assert!(css(scss).unwrap_err().contains("in quotes"), "{scss}");
        }
    }

    #[test]
    fn scss_may_use_what_is_defined_later() {
        let made = css("@use 'sass:math';
            // It's not a string: {
            @mixin shake($w) { animation: shake 1s; width: half($w); @content; }
            @function half($w) { @return div($w, 2); }
            @function div($a, $b) { @return math.div($a, $b); }
            .a::after { content: '\\201C@while'; @include shake(4px) { @include shake(8px); } }")
        .unwrap();
        assert!(made.contains("width: 2px"), "{made}");
        assert!(made.contains("width: 4px"), "{made}");
    }

    #[test]
    fn scss_that_nests_too_deep_is_refused() {
        for (open, close) in [("(", ")"), ("[", "]"), ("#{", "}"), ("g(", ")")] {
            let nested = |n: usize| {
                let (open, close) = (open.repeat(n), close.repeat(n));
                css(&format!(".a {{ width: {open}1{close}; }}"))
            };
            assert!(nested(MAX_DEPTH - 1).is_ok(), "{open}");
            let e = nested(MAX_DEPTH).unwrap_err();
            assert!(e.contains("100 deep"), "{open}: {e}");
        }
    }

    #[test]
    fn scss_that_nests_without_brackets_fits_the_stack() {
        for sign in ["+", "- ", "-+", "not ", "1+", "1 and ", "/ "] {
            let signs = sign.repeat((MAX_SCSS - 100) / sign.len());
            css(&format!(".a {{ width: {signs}1; }}")).unwrap();
        }
        assert!(css(&" ".repeat(MAX_SCSS + 1)).is_err());
    }

    #[test]
    fn scss_that_may_not_end_is_refused() {
        for scss in [
            "$i: 1; @while $i > 0 { $i: $i + 1; }",
            ".a { @for $i from 1 through 1000000 { b: $i; } }",
            ".a { @for $i from 1 through 1e9 { b: $i; } }",
        ] {
            assert!(refuse(scss).is_some(), "{scss}");
        }
        let made = css("$n: 3; @for $i from 1 through $n { .a#{$i} { width: $i; } }");
        assert!(made.unwrap().contains(".a3"));
    }

    #[test]
    fn css_has_the_prefixes_browsers_need() {
        let made = css(".a { mask-image: url(b); user-select: none; background-clip: text; }");
        assert_eq!(
            made.unwrap(),
            ".a {
  -webkit-mask-image: url(b);
  mask-image: url(b);
  -webkit-user-select: none;
  user-select: none;
  -webkit-background-clip: text;
  background-clip: text;
}
"
        );
        let own = ".a {\n  -webkit-mask-image: url(b);\n  mask-image: url(c);\n}\n";
        assert_eq!(css(own).unwrap(), own);
        let plain = ".a {\n  background-clip: border-box;\n}\n";
        assert_eq!(css(plain).unwrap(), plain);
    }
}
