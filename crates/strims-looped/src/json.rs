// Copyright 2026 Strims contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The weights file (`strims-looped/1`, described in the crate docs): a
//! small JSON parser, the decoder that checks every shape against the
//! declared dimensions and reads `meta`'s string notes, and the encoder.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::{Embedding, Error, Head, Layer, Loops, Mask, Matrix, Net, Readout, default_scale};

/// The format tag a weights file carries.
pub const FORMAT: &str = "strims-looped/1";

/// The most containers a value may sit in. The format's own values sit in
/// seven (root, layers, a layer, heads, a head, a tensor, its data); the
/// rest is room for `meta`.
const MAX_DEPTH: usize = 16;

#[derive(Debug)]
enum Value<'a> {
    Null,
    Bool,
    /// A number's text, already checked against JSON's grammar.
    Number(&'a str),
    String(String),
    Array(Vec<Value<'a>>),
    Object(Vec<(String, Value<'a>)>),
}

impl Value<'_> {
    fn kind(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool => "a boolean",
            Value::Number(_) => "a number",
            Value::String(_) => "a string",
            Value::Array(_) => "an array",
            Value::Object(_) => "an object",
        }
    }
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn err<T>(&self, reason: &'static str) -> Result<T, Error> {
        Err(Error::Json {
            offset: self.pos,
            reason,
        })
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.peek() {
            self.pos += 1;
        }
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value<'a>, Error> {
        if depth > MAX_DEPTH {
            return self.err("nested too deeply");
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(Value::String),
            Some(b't') => self.literal("true", Value::Bool),
            Some(b'f') => self.literal("false", Value::Bool),
            Some(b'n') => self.literal("null", Value::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => self.err("expected a value"),
            None => self.err("unexpected end"),
        }
    }

    fn literal(&mut self, word: &'static str, v: Value<'a>) -> Result<Value<'a>, Error> {
        if self
            .src
            .get(self.pos..)
            .is_some_and(|s| s.starts_with(word))
        {
            self.pos += word.len();
            Ok(v)
        } else {
            self.err("expected a value")
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.pos;
        while let Some(b'0'..=b'9') = self.peek() {
            self.pos += 1;
        }
        self.pos - start
    }

    fn number(&mut self) -> Result<Value<'a>, Error> {
        let start = self.pos;
        self.eat(b'-');
        if self.eat(b'0') {
            if let Some(b'0'..=b'9') = self.peek() {
                return self.err("a number has a leading zero");
            }
        } else if self.digits() == 0 {
            return self.err("expected digits");
        }
        if self.eat(b'.') && self.digits() == 0 {
            return self.err("expected digits after the point");
        }
        if self.eat(b'e') || self.eat(b'E') {
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            if self.digits() == 0 {
                return self.err("expected exponent digits");
            }
        }
        match self.src.get(start..self.pos) {
            Some(text) => Ok(Value::Number(text)),
            None => self.err("expected a number"),
        }
    }

    fn hex4(&mut self) -> Result<u32, Error> {
        let Some(text) = self.src.get(self.pos..self.pos + 4) else {
            return self.err("short \\u escape");
        };
        if !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return self.err("bad \\u escape");
        }
        self.pos += 4;
        u32::from_str_radix(text, 16).or_else(|_| self.err("bad \\u escape"))
    }

    fn string(&mut self) -> Result<String, Error> {
        self.pos += 1;
        let mut out = String::new();
        loop {
            let rest = self.src.get(self.pos..).unwrap_or_default();
            let Some(c) = rest.chars().next() else {
                return self.err("unterminated string");
            };
            self.pos += c.len_utf8();
            match c {
                '"' => return Ok(out),
                '\\' => {
                    let Some(e) = self.peek() else {
                        return self.err("unterminated string");
                    };
                    self.pos += 1;
                    let c = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xd800..0xdc00).contains(&hi) {
                                if !(self.eat(b'\\') && self.eat(b'u')) {
                                    return self.err("unpaired surrogate");
                                }
                                let lo = self.hex4()?;
                                if !(0xdc00..0xe000).contains(&lo) {
                                    return self.err("unpaired surrogate");
                                }
                                0x10000 + ((hi - 0xd800) << 10) + (lo - 0xdc00)
                            } else {
                                hi
                            };
                            match char::from_u32(code) {
                                Some(c) => c,
                                None => return self.err("unpaired surrogate"),
                            }
                        }
                        _ => return self.err("bad escape"),
                    };
                    out.push(c);
                }
                c if u32::from(c) < 0x20 => return self.err("control character in a string"),
                c => out.push(c),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value<'a>, Error> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.eat(b']') {
            return Ok(Value::Array(items));
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.skip_ws();
            if self.eat(b']') {
                return Ok(Value::Array(items));
            }
            if !self.eat(b',') {
                return self.err("expected ',' or ']'");
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value<'a>, Error> {
        self.pos += 1;
        let mut fields: Vec<(String, Value<'a>)> = Vec::new();
        let mut keys = BTreeSet::new();
        self.skip_ws();
        if self.eat(b'}') {
            return Ok(Value::Object(fields));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return self.err("expected a key");
            }
            let key_at = self.pos;
            let key = self.string()?;
            if !keys.insert(key.clone()) {
                self.pos = key_at;
                return self.err("duplicate key");
            }
            self.skip_ws();
            if !self.eat(b':') {
                return self.err("expected ':'");
            }
            let v = self.value(depth + 1)?;
            fields.push((key, v));
            self.skip_ws();
            if self.eat(b'}') {
                return Ok(Value::Object(fields));
            }
            if !self.eat(b',') {
                return self.err("expected ',' or '}'");
            }
        }
    }
}

fn parse(src: &str) -> Result<Value<'_>, Error> {
    let mut p = Parser { src, pos: 0 };
    let v = p.value(0)?;
    p.skip_ws();
    if p.pos != src.len() {
        return p.err("trailing data");
    }
    Ok(v)
}

/// An object's fields, whatever their keys.
fn fields<'v, 'a>(v: &'v Value<'a>, path: &str) -> Result<Fields<'v, 'a>, Error> {
    let Value::Object(fields) = v else {
        return Err(Error::weights(
            path,
            format!("is {}, expected an object", v.kind()),
        ));
    };
    Ok(Fields {
        path: path.to_owned(),
        fields,
    })
}

/// An object's fields, refusing keys outside `allowed`.
fn object<'v, 'a>(v: &'v Value<'a>, path: &str, allowed: &[&str]) -> Result<Fields<'v, 'a>, Error> {
    let f = fields(v, path)?;
    f.only(allowed)?;
    Ok(f)
}

struct Fields<'v, 'a> {
    path: String,
    fields: &'v [(String, Value<'a>)],
}

impl<'v, 'a> Fields<'v, 'a> {
    fn path(&self, key: &str) -> String {
        key_path(&self.path, key)
    }

    /// Refuses keys outside `allowed`.
    fn only(&self, allowed: &[&str]) -> Result<(), Error> {
        match self
            .fields
            .iter()
            .find(|(k, _)| !allowed.contains(&k.as_str()))
        {
            Some((k, _)) => Err(Error::weights(self.path(k), "is not a key of the format")),
            None => Ok(()),
        }
    }

    fn get(&self, key: &str) -> Option<&'v Value<'a>> {
        self.fields.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn req(&self, key: &str) -> Result<&'v Value<'a>, Error> {
        self.get(key)
            .ok_or_else(|| Error::weights(self.path(key), "is missing"))
    }

    fn usize(&self, key: &str) -> Result<usize, Error> {
        as_usize(self.req(key)?, &self.path(key))
    }

    fn u32(&self, key: &str) -> Result<u32, Error> {
        let path = self.path(key);
        u32::try_from(as_usize(self.req(key)?, &path)?)
            .map_err(|_| Error::weights(path, "is too large"))
    }

    fn matrix(&self, key: &str, rows: usize, cols: usize) -> Result<Matrix, Error> {
        let path = self.path(key);
        let data = tensor(self.req(key)?, &path, &[rows, cols])?;
        Ok(Matrix { rows, cols, data })
    }

    fn vector(&self, key: &str, len: usize) -> Result<Vec<f64>, Error> {
        tensor(self.req(key)?, &self.path(key), &[len])
    }
}

/// The path of `key` within the value at `path` (`""` for the top level).
fn key_path(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

fn as_usize(v: &Value<'_>, path: &str) -> Result<usize, Error> {
    let Value::Number(text) = v else {
        return Err(Error::weights(
            path,
            format!("is {}, expected an integer", v.kind()),
        ));
    };
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::weights(
            path,
            format!("{text} is not a non-negative integer"),
        ));
    }
    text.parse()
        .map_err(|_| Error::weights(path, format!("{text} is too large")))
}

fn as_f64(v: &Value<'_>, path: &str) -> Result<f64, Error> {
    f64_of(v).map_err(|reason| Error::weights(path, reason))
}

/// A finite f64, or why the value isn't one.
fn f64_of(v: &Value<'_>) -> Result<f64, String> {
    let Value::Number(text) = v else {
        return Err(format!("is {}, expected a number", v.kind()));
    };
    match text.parse::<f64>() {
        Ok(x) if x.is_finite() => Ok(x),
        _ => Err(format!("{text} is not a finite f64")),
    }
}

fn as_array<'v, 'a>(v: &'v Value<'a>, path: &str) -> Result<&'v [Value<'a>], Error> {
    match v {
        Value::Array(items) => Ok(items),
        _ => Err(Error::weights(
            path,
            format!("is {}, expected an array", v.kind()),
        )),
    }
}

/// `{"shape": [...], "data": [...]}` with `shape` equal to `expected` and
/// as many values as its product.
fn tensor(v: &Value<'_>, path: &str, expected: &[usize]) -> Result<Vec<f64>, Error> {
    let f = object(v, path, &["shape", "data"])?;
    let shape = as_array(f.req("shape")?, &f.path("shape"))?
        .iter()
        .enumerate()
        .map(|(i, x)| as_usize(x, &format!("{path}.shape[{i}]")))
        .collect::<Result<Vec<_>, _>>()?;
    if shape != expected {
        return Err(Error::weights(
            path,
            format!("shape {shape:?}, expected {expected:?}"),
        ));
    }
    let Some(len) = expected
        .iter()
        .try_fold(1usize, |acc, &x| acc.checked_mul(x))
    else {
        return Err(Error::weights(
            path,
            format!("shape {expected:?} has more values than this target can address"),
        ));
    };
    let data = as_array(f.req("data")?, &f.path("data"))?;
    if data.len() != len {
        return Err(Error::weights(
            path,
            format!("{} values for shape {expected:?}", data.len()),
        ));
    }
    data.iter()
        .enumerate()
        .map(|(i, x)| {
            f64_of(x).map_err(|reason| Error::weights(format!("{path}.data[{i}]"), reason))
        })
        .collect()
}

impl Net {
    /// Reads a `strims-looped/1` weights file, checking every shape against
    /// the declared dimensions.
    pub fn from_json(src: &str) -> Result<Net, Error> {
        let root = parse(src)?;
        let top = fields(&root, "")?;
        // The tag is read before the keys, so a file of a later format with
        // keys of its own is refused as that format.
        match top.req("format")? {
            Value::String(s) if s == FORMAT => {}
            Value::String(s) => {
                return Err(Error::weights(
                    "format",
                    format!("\"{s}\", expected \"{FORMAT}\""),
                ));
            }
            v => {
                return Err(Error::weights(
                    "format",
                    format!("is {}, expected a string", v.kind()),
                ));
            }
        }
        top.only(&[
            "format",
            "d",
            "numeric",
            "categorical",
            "out",
            "loops",
            "embedding",
            "layers",
            "readout",
            "meta",
        ])?;
        let d = top.usize("d")?;
        let numeric = top.usize("numeric")?;
        let categorical = as_array(top.req("categorical")?, "categorical")?
            .iter()
            .enumerate()
            .map(|(i, v)| as_usize(v, &format!("categorical[{i}]")))
            .collect::<Result<Vec<_>, _>>()?;
        let out = top.usize("out")?;

        let l = object(top.req("loops")?, "loops", &["c", "lin", "div", "log2"])?;
        let loops = Loops {
            c: l.u32("c")?,
            lin: l.u32("lin")?,
            div: l.u32("div")?,
            log2: l.u32("log2")?,
        };

        let e = object(
            top.req("embedding")?,
            "embedding",
            &["bias", "numeric", "tables"],
        )?;
        let tables_v = as_array(e.req("tables")?, "embedding.tables")?;
        if tables_v.len() != categorical.len() {
            return Err(Error::weights(
                "embedding.tables",
                format!(
                    "{} tables for {} categorical fields",
                    tables_v.len(),
                    categorical.len()
                ),
            ));
        }
        let tables = tables_v
            .iter()
            .zip(&categorical)
            .enumerate()
            .map(|(c, (t, &values))| {
                let path = format!("embedding.tables[{c}]");
                tensor(t, &path, &[values, d]).map(|data| Matrix {
                    rows: values,
                    cols: d,
                    data,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let embedding = Embedding {
            bias: e.vector("bias", d)?,
            numeric: e.matrix("numeric", numeric, d)?,
            tables,
        };

        let layers = as_array(top.req("layers")?, "layers")?
            .iter()
            .enumerate()
            .map(|(i, v)| layer(v, &format!("layers[{i}]"), d))
            .collect::<Result<Vec<_>, _>>()?;

        let r = object(top.req("readout")?, "readout", &["w", "b"])?;
        let readout = Readout {
            w: r.matrix("w", out, d)?,
            b: r.vector("b", out)?,
        };
        let mut net = Net::new(d, embedding, layers, loops, readout)?;
        if let Some(Value::Object(notes)) = top.get("meta") {
            for (key, v) in notes {
                if let Value::String(s) = v {
                    net = net.with_meta(key, s);
                }
            }
        }
        Ok(net)
    }

    /// Writes the net as a `strims-looped/1` weights file that
    /// [`Net::from_json`] reads back to an equal net.
    pub fn to_json(&self) -> String {
        let e = self.embedding();
        let mut s = String::new();
        let _ = write!(
            s,
            "{{\"format\": \"{FORMAT}\", \"d\": {}, \"numeric\": {}, \"categorical\": [",
            self.d(),
            self.numeric_fields()
        );
        join(&mut s, e.tables.iter().map(|t| t.rows.to_string()));
        let l = self.loop_rule();
        let _ = write!(
            s,
            "], \"out\": {},\n\"loops\": {{\"c\": {}, \"lin\": {}, \"div\": {}, \"log2\": {}}},\n",
            self.out_len(),
            l.c,
            l.lin,
            l.div,
            l.log2
        );
        s.push_str("\"embedding\": {\"bias\": ");
        vector_json(&mut s, &e.bias);
        s.push_str(",\n\"numeric\": ");
        matrix_json(&mut s, &e.numeric);
        s.push_str(",\n\"tables\": [");
        for (i, t) in e.tables.iter().enumerate() {
            if i > 0 {
                s.push_str(",\n");
            }
            matrix_json(&mut s, t);
        }
        s.push_str("]},\n\"layers\": [");
        for (i, layer) in self.layers().iter().enumerate() {
            if i > 0 {
                s.push_str(",\n");
            }
            let _ = write!(
                s,
                "{{\"d_k\": {}, \"d_hidden\": {}, \"heads\": [",
                layer.d_k,
                layer.d_hidden()
            );
            for (j, h) in layer.heads.iter().enumerate() {
                if j > 0 {
                    s.push_str(",\n");
                }
                let mask = match h.mask {
                    Mask::None => "none",
                    Mask::Causal => "causal",
                };
                let _ = write!(
                    s,
                    "{{\"mask\": \"{mask}\", \"scale\": {:?},\n\"q\": ",
                    h.scale
                );
                matrix_json(&mut s, &h.q);
                s.push_str(",\n\"k\": ");
                matrix_json(&mut s, &h.k);
                s.push_str(",\n\"v\": ");
                matrix_json(&mut s, &h.v);
                s.push('}');
            }
            s.push_str("],\n\"o\": ");
            matrix_json(&mut s, &layer.o);
            s.push_str(",\n\"w1\": ");
            matrix_json(&mut s, &layer.w1);
            s.push_str(",\n\"b1\": ");
            vector_json(&mut s, &layer.b1);
            s.push_str(",\n\"w2\": ");
            matrix_json(&mut s, &layer.w2);
            s.push_str(",\n\"b2\": ");
            vector_json(&mut s, &layer.b2);
            s.push('}');
        }
        s.push_str("],\n\"readout\": {\"w\": ");
        matrix_json(&mut s, &self.readout().w);
        s.push_str(",\n\"b\": ");
        vector_json(&mut s, &self.readout().b);
        s.push('}');
        let mut notes = self.meta_entries().peekable();
        if notes.peek().is_some() {
            s.push_str(",\n\"meta\": {");
            for (i, (key, value)) in notes.enumerate() {
                if i > 0 {
                    s.push_str(", ");
                }
                string_json(&mut s, key);
                s.push_str(": ");
                string_json(&mut s, value);
            }
            s.push('}');
        }
        s.push_str("}\n");
        s
    }
}

fn layer(v: &Value<'_>, path: &str, d: usize) -> Result<Layer, Error> {
    let f = object(
        v,
        path,
        &["d_k", "d_hidden", "heads", "o", "w1", "b1", "w2", "b2"],
    )?;
    let d_k = f.usize("d_k")?;
    let dh = f.usize("d_hidden")?;
    let heads = as_array(f.req("heads")?, &f.path("heads"))?
        .iter()
        .enumerate()
        .map(|(i, v)| head(v, &format!("{path}.heads[{i}]"), d, d_k))
        .collect::<Result<Vec<_>, _>>()?;
    let width = heads.len().saturating_mul(d_k);
    Ok(Layer {
        d_k,
        o: f.matrix("o", width, d)?,
        heads,
        w1: f.matrix("w1", dh, d)?,
        b1: f.vector("b1", dh)?,
        w2: f.matrix("w2", d, dh)?,
        b2: f.vector("b2", d)?,
    })
}

fn head(v: &Value<'_>, path: &str, d: usize, d_k: usize) -> Result<Head, Error> {
    let f = object(v, path, &["q", "k", "v", "scale", "mask"])?;
    let scale = match f.get("scale") {
        Some(v) => as_f64(v, &f.path("scale"))?,
        None => default_scale(d_k),
    };
    let mask = match f.get("mask") {
        None => Mask::None,
        Some(Value::String(s)) if s == "none" => Mask::None,
        Some(Value::String(s)) if s == "causal" => Mask::Causal,
        Some(Value::String(s)) => {
            return Err(Error::weights(
                f.path("mask"),
                format!("\"{s}\", expected \"none\" or \"causal\""),
            ));
        }
        Some(v) => {
            return Err(Error::weights(
                f.path("mask"),
                format!("is {}, expected \"none\" or \"causal\"", v.kind()),
            ));
        }
    };
    Ok(Head {
        q: f.matrix("q", d, d_k)?,
        k: f.matrix("k", d, d_k)?,
        v: f.matrix("v", d, d_k)?,
        scale,
        mask,
    })
}

fn join(s: &mut String, items: impl Iterator<Item = String>) {
    for (i, item) in items.enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        s.push_str(&item);
    }
}

/// `text` as a JSON string: quotes, backslashes and control characters
/// escaped, everything else as it is.
fn string_json(s: &mut String, text: &str) {
    s.push('"');
    for c in text.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            '\r' => s.push_str("\\r"),
            '\t' => s.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(s, "\\u{:04x}", u32::from(c));
            }
            c => s.push(c),
        }
    }
    s.push('"');
}

/// f64's `Debug` form is the shortest text that reads back to the same
/// value, and for a finite value always a JSON number.
fn data_json(s: &mut String, data: &[f64]) {
    s.push('[');
    for (i, x) in data.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        let _ = write!(s, "{x:?}");
    }
    s.push(']');
}

fn matrix_json(s: &mut String, m: &Matrix) {
    let _ = write!(s, "{{\"shape\": [{}, {}], \"data\": ", m.rows, m.cols);
    data_json(s, &m.data);
    s.push('}');
}

fn vector_json(s: &mut String, v: &[f64]) {
    let _ = write!(s, "{{\"shape\": [{}], \"data\": ", v.len());
    data_json(s, v);
    s.push('}');
}
