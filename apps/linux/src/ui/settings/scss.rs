// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Compiling SCSS. It is a program, and its compiler has no limits: one
//! that recurses without end overflows the stack, which ends the app and its
//! node, and one that loops may not end. The user can write either by
//! mistake, so what recurses or loops freely is refused by its text.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use gtk::glib;

/// The most bytes of SCSS, which can hold small pictures.
const MAX_SCSS: usize = 1 << 20;
/// The compiler recurses into what is nested.
const STACK: usize = 64 << 20;
/// How long it may take to compile.
const LIMIT: Duration = Duration::from_secs(10);
/// The most compiled at once: those over their time go on.
const MAX_RUNNING: usize = 4;

/// Those being compiled.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// The properties some browsers take only with `-webkit-`.
const WEBKIT: &[&str] = &[
    "background-clip",
    "box-decoration-break",
    "mask",
    "mask-clip",
    "mask-image",
    "mask-origin",
    "mask-position",
    "mask-repeat",
    "mask-size",
    "text-decoration",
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
    if words(&code).any(|(word, _)| word == "@while") {
        return Some("@while may never end: use @for".into());
    }
    recursion(&code).map(|name| format!("{name} uses itself"))
}

/// SCSS without its comments and what its strings say. A name is spelled
/// with `-` for each `_`.
fn code(scss: &str) -> String {
    let mut out = String::with_capacity(scss.len());
    // In an unquoted URL, `//` is no comment.
    let mut url = false;
    let mut chars = scss.chars().peekable();
    while let Some(c) = chars.next() {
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
            ('"' | '\'', _) => {
                while let Some(inner) = chars.next().filter(|inner| *inner != c) {
                    if inner == '\\' {
                        chars.next();
                    }
                }
            }
            ('(', _) => url = out.ends_with("url"),
            (')', _) => url = false,
            _ => {}
        }
        out.push(if c == '_' { '-' } else { c });
    }
    out
}

fn in_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || !c.is_ascii()
}

/// The names in the code, each with the `@`, `$` or `.` it starts with and
/// what comes after it.
fn words(code: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let start = at + code.get(at..)?.find(in_name)?;
        at = start
            + code
                .get(start..)?
                .find(|c| !in_name(c))
                .unwrap_or(code.len() - start);
        let marked = code.get(..start)?.ends_with(['@', '$', '.']);
        Some((code.get(start - usize::from(marked)..at)?, code.get(at..)?))
    })
}

/// What follows each `rule`.
fn after<'a>(code: &'a str, rule: &'a str) -> impl Iterator<Item = &'a str> {
    words(code)
        .filter(move |(word, _)| *word == rule)
        .map(|(_, rest)| rest)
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
        let calls = words(block(rest)).filter(|(_, rest)| rest.starts_with('('));
        functions
            .entry(own)
            .or_default()
            .extend(calls.map(|(called, _)| called));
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
            "@function f() { /* } */ @return f(); } .a { width: f(); }",
            "@function f() { // }\n @return f(); } .a { width: f(); }",
            "@function f() { // }\r @return f(); } .a { width: f(); }",
            "@function/**/f() { @return f(); } .a { width: f(); }",
            "@function f() { $a: url(//b); @return f(); } .a { width: f(); }",
            "@mixin m { .b { @include m; } } .a { @include m; }",
            "@mixin m { @include /**/ m; } .a { @include m; }",
            "@mixin m { @include n; } @mixin n { @include m; } .a { @include m; }",
        ] {
            let e = css(scss).unwrap_err();
            assert!(e.ends_with(" uses itself"), "{scss}: {e}");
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
    fn scss_that_may_not_end_is_refused() {
        let e = css("$i: 1; @while $i > 0 { $i: $i + 1; }").unwrap_err();
        assert!(e.starts_with("@while"), "{e}");
        assert!(css(&" ".repeat(MAX_SCSS + 1)).is_err());
        let made = css("$n: 3; @for $i from 1 through $n { .a#{$i} { width: $i; } }");
        assert!(made.unwrap().contains(".a3"));
    }

    #[test]
    fn real_sheets_compile() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let chat = std::fs::read_to_string(root.join("src/styles/chat.scss")).unwrap();
        let made = css(&chat).unwrap();
        assert!(made.contains(".chat__emote_container--wide {"), "{made}");
        let picture = "A".repeat(200 << 10);
        for scss in [
            r"@keyframes a { to { top: 0; } } .\31 st\:b { animation: a 1s; }",
            &format!(".a {{ background: url(data:image/png;base64,{picture}); }}"),
            "@mixin m($n) { a: $n; } .a { background: url(//b.c/d.png) } .b { @include m(1) }",
            "@supports (mask: none) { .a { @media (hover) { &:hover { b: c; } } } }",
        ] {
            css(scss).unwrap();
        }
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
