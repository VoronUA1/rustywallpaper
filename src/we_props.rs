//! Wallpaper Engine `project.json` user properties: the shape the inspector
//! reads and the display-condition language Wallpaper Engine evaluates.
//!
//! Modern scene and web projects keep them under `general.properties`, with
//! layout entries (headings, descriptions, images, groups and dividers) mixed
//! into the same ordered map. Localization lives next to them; Wallpaper
//! Engine's language codes differ from the app's, so they are mapped here.

use serde_json::{Map, Value};
use std::path::Path;

/// The editable property types that the engine receives as values. Layout
/// entries are deliberately not sent: they have no value and the engine's
/// `applyUserProperties` ignores unknown keys anyway, but keeping the map
/// clean makes new bindings easier to trace.
const VALUE_TYPES: &[&str] = &[
    "bool",
    "color",
    "slider",
    "combo",
    "textinput",
    "scenetexture",
    "usershortcut",
    "file",
    "directory",
];

fn we_language() -> &'static str {
    match crate::i18n::language() {
        "tr" => "tr-tr",
        "de" => "de-de",
        "es" => "es-es",
        "fr" => "fr-fr",
        "pt-BR" => "pt-br",
        "pt-PT" => "pt-pt",
        "ru" => "ru-ru",
        "zh-CN" => "zh-chs",
        "zh-TW" => "zh-cht",
        "ja" => "ja-jp",
        "ko" => "ko-kr",
        _ => "en-us",
    }
}

fn translated<'a>(localization: Option<&'a Value>, text: &'a str) -> &'a str {
    let Some(localization) = localization.and_then(Value::as_object) else {
        return text;
    };
    for code in [we_language(), "en-us"] {
        if let Some(value) = localization
            .get(code)
            .and_then(Value::as_object)
            .and_then(|map| map.get(text))
            .and_then(Value::as_str)
        {
            return value;
        }
    }
    text
}

fn resolve_localization(doc: &Value, def: &mut Value) {
    let localization = doc.pointer("/general/localization");
    if let Some(text) = def.get("text").and_then(Value::as_str) {
        let resolved = translated(localization, text).to_string();
        if resolved != text {
            def["text"] = Value::String(resolved);
        }
    }
    if let Some(options) = def.get_mut("options").and_then(Value::as_array_mut) {
        for option in options {
            let Some(label) = option.get("label").and_then(Value::as_str) else {
                continue;
            };
            let resolved = translated(localization, label).to_string();
            if resolved != label {
                option["label"] = Value::String(resolved);
            }
        }
    }
}

/// The project's user properties in display order, with localized text and
/// option labels already resolved. `general.properties` wins when present,
/// matching Wallpaper Engine's project format; older projects kept the map
/// at the top level.
pub fn property_defs(project_dir: &Path) -> Vec<(String, Value)> {
    if !project_dir.is_dir() {
        return Vec::new();
    }
    let path = project_dir.join("project.json");
    if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 8 * 1024 * 1024 {
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(doc) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let general = doc
        .pointer("/general/properties")
        .and_then(Value::as_object)
        .filter(|m| !m.is_empty());
    let props = general.or_else(|| doc.get("properties").and_then(Value::as_object));
    let Some(props) = props else {
        return Vec::new();
    };
    let mut list: Vec<(f64, String, Value)> = props
        .iter()
        .filter_map(|(name, def)| {
            // Every real entry is an object with a type; a malformed entry
            // must not become an editable row with an empty kind.
            if !def.is_object() || def.get("type").and_then(Value::as_str).is_none() {
                return None;
            }
            let mut def = def.clone();
            resolve_localization(&doc, &mut def);
            let order = def.get("order").and_then(Value::as_f64).unwrap_or(0.0);
            Some((order, name.clone(), def))
        })
        .collect();
    list.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
    });
    list.into_iter().map(|(_, name, def)| (name, def)).collect()
}

/// Default values for the engine, layout entries omitted.
pub fn property_defaults(project_dir: &Path) -> Map<String, Value> {
    property_defs(project_dir)
        .into_iter()
        .filter(|(_, def)| {
            def.get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| VALUE_TYPES.contains(&kind))
        })
        .filter_map(|(name, def)| def.get("value").cloned().map(|value| (name, value)))
        .collect()
}

/// Whether a display condition (if any) is satisfied by the current values.
/// Wallpaper Engine treats a condition it cannot evaluate as absent, so a
/// parse or evaluation error leaves the entry visible.
pub fn condition_visible(def: &Value, values: &Map<String, Value>) -> bool {
    let Some(condition) = def.get("condition").and_then(Value::as_str) else {
        return true;
    };
    let condition = condition.trim();
    if condition.is_empty() {
        return true;
    }
    evaluate_condition(condition, values).unwrap_or(true)
}

/// Whether a property kind is a real setting rather than a layout entry.
pub fn is_value_type(kind: &str) -> bool {
    VALUE_TYPES.contains(&kind)
}

/// Wallpaper Engine keeps `schemecolor` in the properties map, but users
/// change it from the Scheme color dialog rather than the wallpaper's list.
pub fn is_internal_property(name: &str) -> bool {
    name == "schemecolor"
}

/// A Wallpaper Engine color string (`"0.2 0.4 0.8"`) as RGB channels.
pub fn color_rgb(value: &serde_json::Value) -> Option<(f32, f32, f32)> {
    let text = value.as_str()?;
    let mut parts = text.split_whitespace();
    let r: f32 = parts.next()?.parse().ok()?;
    let g: f32 = parts.next()?.parse().ok()?;
    let b: f32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !r.is_finite() || !g.is_finite() || !b.is_finite() {
        return None;
    }
    Some((r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)))
}

/// `#RRGGBB` for a Wallpaper Engine color value.
pub fn color_hex(value: &serde_json::Value) -> String {
    let (r, g, b) = color_rgb(value).unwrap_or((0.0, 0.0, 0.0));
    format!(
        "#{:02X}{:02X}{:02X}",
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8
    )
}

/// Parses the inspector's color field into the `"r g b"` shape Wallpaper
/// Engine writes. Accepts `#RRGGBB`, `RRGGBB` and three whitespace-separated
/// channels; channels above 1 are read as 0–255, otherwise as 0–1.
pub fn parse_color_input(text: &str) -> Option<String> {
    let text = text.trim();
    let hex = text.trim_start_matches('#');
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        let c = |range: std::ops::Range<usize>| -> f32 {
            u8::from_str_radix(&hex[range], 16).unwrap_or(0) as f32 / 255.0
        };
        return Some(format!("{:.4} {:.4} {:.4}", c(0..2), c(2..4), c(4..6)));
    }
    let nums: Vec<f32> = text
        .split_whitespace()
        .map(str::parse::<f32>)
        .collect::<Result<_, _>>()
        .ok()?;
    if nums.len() != 3 || nums.iter().any(|n| !n.is_finite()) {
        return None;
    }
    let scale = if nums.iter().any(|n| *n > 1.0) {
        255.0
    } else {
        1.0
    };
    Some(format!(
        "{:.4} {:.4} {:.4}",
        (nums[0] / scale).clamp(0.0, 1.0),
        (nums[1] / scale).clamp(0.0, 1.0),
        (nums[2] / scale).clamp(0.0, 1.0)
    ))
}

/// Formats a slider number for the inspector, using the decimal places the
/// property definition declares (`precision` is decimals + one).
pub fn slider_text(value: f64, def: &serde_json::Value) -> String {
    let fraction = def.get("fraction").and_then(|v| v.as_bool()).unwrap_or(false);
    if !fraction || value.fract() == 0.0 {
        return format!("{value:.0}");
    }
    let precision = def
        .get("precision")
        .and_then(|v| v.as_u64())
        .unwrap_or(2)
        .clamp(1, 4) as usize;
    format!("{:.*}", precision.saturating_sub(1), value)
}

/// Slider step for a property definition. Whole-number sliders move by one;
/// fractional ones carry `step`, else fall back to the precision.
pub fn slider_step(def: &serde_json::Value) -> f64 {
    if def.get("fraction").and_then(|v| v.as_bool()).unwrap_or(false) {
        if let Some(step) = def.get("step").and_then(|v| v.as_f64()) {
            return step.max(0.0001);
        }
        let precision = def
            .get("precision")
            .and_then(|v| v.as_u64())
            .unwrap_or(2)
            .clamp(1, 4);
        return 10f64.powi(1 - precision as i32);
    }
    1.0
}

// ---------------------------------------------------------------- condition language

const MAX_CONDITION_BYTES: usize = 8192;
const MAX_CONDITION_TOKENS: usize = 1024;
const MAX_PARSE_DEPTH: usize = 96;

#[derive(Clone, Debug, PartialEq)]
enum CondVal {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    List(Vec<CondVal>),
}

impl CondVal {
    fn truthy(&self) -> bool {
        match self {
            CondVal::Null => false,
            CondVal::Bool(v) => *v,
            CondVal::Num(v) => *v != 0.0 && !v.is_nan(),
            CondVal::Str(v) => !v.is_empty(),
            CondVal::List(v) => !v.is_empty(),
        }
    }

    fn number(&self) -> Option<f64> {
        match self {
            CondVal::Num(v) => Some(*v),
            _ => None,
        }
    }
}

fn cond_value(value: &Value) -> CondVal {
    match value {
        Value::Null => CondVal::Null,
        Value::Bool(v) => CondVal::Bool(*v),
        Value::Number(n) => CondVal::Num(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => CondVal::Str(s.clone()),
        Value::Array(items) => CondVal::List(items.iter().map(cond_value).collect()),
        Value::Object(_) => CondVal::Null,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Op(String),
    LParen,
    RParen,
    Comma,
    Question,
    Colon,
}

fn tokenize(input: &str) -> Option<Vec<Tok>> {
    let chars: Vec<char> = input.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) {
            let start = i;
            let mut dots = 0;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                if chars[i] == '.' {
                    dots += 1;
                }
                i += 1;
            }
            if dots > 1 {
                return None;
            }
            let text: String = chars[start..i].iter().collect();
            out.push(Tok::Num(text.parse().ok()?));
            continue;
        }
        if c == '"' || c == '\'' {
            let quote = c;
            i += 1;
            let mut text = String::new();
            while i < chars.len() && chars[i] != quote {
                if chars[i] == '\\' {
                    i += 1;
                    let esc = *chars.get(i)?;
                    text.push(match esc {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        other => other,
                    });
                } else {
                    text.push(chars[i]);
                }
                i += 1;
            }
            if i >= chars.len() {
                return None;
            }
            i += 1;
            out.push(Tok::Str(text));
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Tok::Ident(chars[start..i].iter().collect()));
            continue;
        }
        if c == '(' {
            out.push(Tok::LParen);
            i += 1;
            continue;
        }
        if c == ')' {
            out.push(Tok::RParen);
            i += 1;
            continue;
        }
        if c == ',' {
            out.push(Tok::Comma);
            i += 1;
            continue;
        }
        if c == '?' {
            out.push(Tok::Question);
            i += 1;
            continue;
        }
        if c == ':' {
            out.push(Tok::Colon);
            i += 1;
            continue;
        }
        let rest: String = chars[i..].iter().take(3).collect();
        let op = ["===", "\u{21}==", "==", "\u{21}=", "<=", ">=", "&&", "||", ".", "<", ">", "\u{21}", "+", "-"]
            .into_iter()
            .find(|op| rest.starts_with(op))?;
        for _ in 0..op.chars().count() {
            i += 1;
        }
        if op == "." {
            out.push(Tok::Op(".".into()));
        } else {
            out.push(Tok::Op(op.to_string()));
        }
    }
    Some(out)
}

#[derive(Clone, Debug)]
enum Expr {
    Lit(CondVal),
    Var(String),
    Unary(String, Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
    Member(Box<Expr>, String, Vec<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<Tok> {
        let tok = self.toks.get(self.pos).cloned();
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn eat_op(&mut self, op: &str) -> bool {
        if matches!(self.peek(), Some(Tok::Op(current)) if current == op) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn eat(&mut self, tok: &Tok) -> bool {
        if self.peek() == Some(tok) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_expr(&mut self) -> Option<Expr> {
        if self.depth >= MAX_PARSE_DEPTH {
            return None;
        }
        self.depth += 1;
        let expr = self.parse_ternary();
        self.depth -= 1;
        expr
    }

    fn parse_ternary(&mut self) -> Option<Expr> {
        let cond = self.parse_or()?;
        if self.eat(&Tok::Question) {
            let yes = self.parse_expr()?;
            if !self.eat(&Tok::Colon) {
                return None;
            }
            let no = self.parse_expr()?;
            return Some(Expr::Cond(Box::new(cond), Box::new(yes), Box::new(no)));
        }
        Some(cond)
    }

    fn parse_or(&mut self) -> Option<Expr> {
        let mut left = self.parse_and()?;
        while self.eat_op("||") {
            let right = self.parse_and()?;
            left = Expr::Binary("||".into(), Box::new(left), Box::new(right));
        }
        Some(left)
    }

    fn parse_and(&mut self) -> Option<Expr> {
        let mut left = self.parse_equality()?;
        while self.eat_op("&&") {
            let right = self.parse_equality()?;
            left = Expr::Binary("&&".into(), Box::new(left), Box::new(right));
        }
        Some(left)
    }

    fn parse_equality(&mut self) -> Option<Expr> {
        let mut left = self.parse_comparison()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op(op))
                    if matches!(op.as_str(), "==" | "\u{21}=" | "===" | "\u{21}==") =>
                {
                    op.clone()
                }
                _ => break,
            };
            self.pos += 1;
            let right = self.parse_comparison()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Some(left)
    }

    fn parse_comparison(&mut self) -> Option<Expr> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op(op)) if matches!(op.as_str(), "<" | ">" | "<=" | ">=") => op.clone(),
                _ => break,
            };
            self.pos += 1;
            let right = self.parse_unary()?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Some(left)
    }

    fn parse_unary(&mut self) -> Option<Expr> {
        if self.depth >= MAX_PARSE_DEPTH {
            return None;
        }
        self.depth += 1;
        let expr = if self.eat_op("\u{21}") {
            Some(Expr::Unary(
                "\u{21}".into(),
                Box::new(self.parse_unary()?),
            ))
        } else if self.eat_op("-") {
            Some(Expr::Unary("-".into(), Box::new(self.parse_unary()?)))
        } else {
            self.parse_postfix()
        };
        self.depth -= 1;
        expr
    }

    fn parse_postfix(&mut self) -> Option<Expr> {
        let mut expr = self.parse_primary()?;
        while self.eat_op(".") {
            let Some(Tok::Ident(name)) = self.next() else {
                return None;
            };
            let mut args = Vec::new();
            if self.eat(&Tok::LParen) {
                if !self.eat(&Tok::RParen) {
                    loop {
                        args.push(self.parse_expr()?);
                        if self.eat(&Tok::RParen) {
                            break;
                        }
                        if !self.eat(&Tok::Comma) {
                            return None;
                        }
                    }
                }
            }
            expr = Expr::Member(Box::new(expr), name, args);
        }
        Some(expr)
    }

    fn parse_primary(&mut self) -> Option<Expr> {
        match self.next()? {
            Tok::Num(v) => Some(Expr::Lit(CondVal::Num(v))),
            Tok::Str(v) => Some(Expr::Lit(CondVal::Str(v))),
            Tok::Ident(name) => match name.as_str() {
                "true" => Some(Expr::Lit(CondVal::Bool(true))),
                "false" => Some(Expr::Lit(CondVal::Bool(false))),
                "null" | "undefined" => Some(Expr::Lit(CondVal::Null)),
                _ => Some(Expr::Var(name)),
            },
            Tok::LParen => {
                let expr = self.parse_expr()?;
                if !self.eat(&Tok::RParen) {
                    return None;
                }
                Some(expr)
            }
            _ => None,
        }
    }
}

fn vals_equal(a: &CondVal, b: &CondVal) -> bool {
    match (a, b) {
        (CondVal::Bool(x), CondVal::Bool(y)) => x == y,
        (CondVal::Num(x), CondVal::Num(y)) => x == y,
        (CondVal::Str(x), CondVal::Str(y)) => x == y,
        (CondVal::Null, CondVal::Null) => true,
        (CondVal::List(x), CondVal::List(y)) => x == y,
        // A missing condition key counts as no value; a missing `.value` on
        // a key that is otherwise false should compare equal to null.
        _ => false,
    }
}

fn eval(expr: &Expr, values: &Map<String, Value>) -> Option<CondVal> {
    match expr {
        Expr::Lit(v) => Some(v.clone()),
        Expr::Var(name) => Some(
            values
                .get(name)
                .map(cond_value)
                .unwrap_or(CondVal::Null),
        ),
        Expr::Unary(op, inner) => {
            let v = eval(inner, values)?;
            match op.as_str() {
                "\u{21}" => Some(CondVal::Bool(!v.truthy())),
                "-" => Some(CondVal::Num(-v.number()?)),
                _ => None,
            }
        }
        Expr::Binary(op, a, b) => match op.as_str() {
            "&&" => {
                let av = eval(a, values)?;
                if !av.truthy() {
                    return Some(CondVal::Bool(false));
                }
                Some(CondVal::Bool(eval(b, values)?.truthy()))
            }
            "||" => {
                let av = eval(a, values)?;
                if av.truthy() {
                    return Some(CondVal::Bool(true));
                }
                Some(CondVal::Bool(eval(b, values)?.truthy()))
            }
            _ => {
                let av = eval(a, values)?;
                let bv = eval(b, values)?;
                match op.as_str() {
                    "==" | "===" => Some(CondVal::Bool(vals_equal(&av, &bv))),
                    "\u{21}=" | "\u{21}==" => Some(CondVal::Bool(!vals_equal(&av, &bv))),
                    "<" | ">" | "<=" | ">=" => {
                        let ord = if let (Some(x), Some(y)) = (av.number(), bv.number()) {
                            x.partial_cmp(&y)?
                        } else if let (CondVal::Str(x), CondVal::Str(y)) = (&av, &bv) {
                            x.cmp(y)
                        } else {
                            return None;
                        };
                        Some(CondVal::Bool(match op.as_str() {
                            "<" => ord.is_lt(),
                            ">" => ord.is_gt(),
                            "<=" => ord.is_le(),
                            ">=" => ord.is_ge(),
                            _ => false,
                        }))
                    }
                    _ => None,
                }
            }
        },
        Expr::Cond(cond, yes, no) => {
            if eval(cond, values)?.truthy() {
                eval(yes, values)
            } else {
                eval(no, values)
            }
        }
        Expr::Member(obj, name, args) => {
            let base = eval(obj, values)?;
            let argv: Option<Vec<CondVal>> = args.iter().map(|a| eval(a, values)).collect();
            let argv = argv?;
            match (name.as_str(), base, argv.as_slice()) {
                // `key.value` is how Wallpaper Engine spells reading a
                // property; the variable lookup already returned its value.
                ("value", base, []) => Some(base),
                ("length", CondVal::Str(s), []) => Some(CondVal::Num(s.chars().count() as f64)),
                ("length", CondVal::List(items), []) => Some(CondVal::Num(items.len() as f64)),
                ("includes", CondVal::Str(s), [CondVal::Str(needle)]) => {
                    Some(CondVal::Bool(s.contains(needle.as_str())))
                }
                ("includes", CondVal::List(items), [needle]) => {
                    Some(CondVal::Bool(items.iter().any(|item| vals_equal(item, needle))))
                }
                ("startsWith", CondVal::Str(s), [CondVal::Str(prefix)]) => {
                    Some(CondVal::Bool(s.starts_with(prefix.as_str())))
                }
                ("endsWith", CondVal::Str(s), [CondVal::Str(suffix)]) => {
                    Some(CondVal::Bool(s.ends_with(suffix.as_str())))
                }
                ("indexOf", CondVal::Str(s), [CondVal::Str(needle)]) => Some(CondVal::Num(
                    s.find(needle.as_str())
                        .map(|i| s[..i].chars().count() as f64)
                        .unwrap_or(-1.0),
                )),
                ("split", CondVal::Str(s), [CondVal::Str(sep)]) => Some(CondVal::List(
                    if sep.is_empty() {
                        s.chars().map(|c| CondVal::Str(c.to_string())).collect()
                    } else {
                        s.split(sep.as_str())
                            .map(|part| CondVal::Str(part.to_string()))
                            .collect()
                    },
                )),
                _ => None,
            }
        }
    }
}

/// Evaluates a Wallpaper Engine display condition. Returns `None` when the
/// expression is malformed or uses something outside the supported subset.
pub fn evaluate_condition(expression: &str, values: &Map<String, Value>) -> Option<bool> {
    if expression.len() > MAX_CONDITION_BYTES {
        return None;
    }
    let toks = tokenize(expression)?;
    if toks.len() > MAX_CONDITION_TOKENS {
        return None;
    }
    let mut parser = Parser { toks, pos: 0, depth: 0 };
    let expr = parser.parse_expr()?;
    if parser.pos != parser.toks.len() {
        return None;
    }
    Some(eval(&expr, values)?.truthy())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn values(pairs: &[(&str, Value)]) -> Map<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn evaluates_the_documented_conditions() {
        let v = values(&[
            ("showclock", json!(true)),
            ("clockstyle", json!("digital")),
            ("clockopacity", json!(0.4)),
            ("customurl", json!("https://example.com")),
            ("off", json!(false)),
        ]);
        for (expr, want) in [
            ("showclock.value == true", true),
            ("showclock.value == false", false),
            ("clockstyle.value == \"digital\"", true),
            ("clockstyle.value \u{21}= \"analog\"", true),
            ("clockopacity.value > 0", true),
            ("showclock.value && clockstyle.value \u{21}= \"analog\"", true),
            ("off.value || showclock.value", true),
            ("\u{21}(clockopacity.value > 1)", true),
            ("customurl.value.startsWith(\"https://\")", true),
            ("customurl.value.includes(\"example\")", true),
            ("customurl.value.length > 5", true),
            ("showclock.value ? clockopacity.value : 2", true),
        ] {
            assert_eq!(evaluate_condition(expr, &v), Some(want), "{expr}");
        }
    }

    #[test]
    fn broken_conditions_count_as_visible() {
        let v = values(&[("showclock", json!(true))]);
        assert!(condition_visible(&json!({"condition": "showclock.value ==="}), &v));
        assert!(!condition_visible(&json!({"condition": "showclock.value == false"}), &v));
        assert!(condition_visible(&json!({"text": "No condition"}), &v));
    }

    #[test]
    fn missing_keys_compare_like_absent_values() {
        let v = values(&[]);
        assert_eq!(evaluate_condition("missing.value == null", &v), Some(true));
        assert_eq!(evaluate_condition("missing.value == true", &v), Some(false));
    }

    #[test]
    fn string_and_number_methods_work() {
        let v = values(&[
            ("url", json!("https://example.com/a/b")),
            ("level", json!(-2)),
            ("items", json!(["one", "two"])),
        ]);
        assert_eq!(evaluate_condition("url.value.split(\"/\").length == 5", &v), Some(true));
        assert_eq!(evaluate_condition("url.value.indexOf(\"example\") == 8", &v), Some(true));
        assert_eq!(evaluate_condition("url.value.endsWith(\"/b\")", &v), Some(true));
        assert_eq!(evaluate_condition("url.value.includes(\"nope\")", &v), Some(false));
        assert_eq!(evaluate_condition("items.value.includes(\"two\")", &v), Some(true));
        assert_eq!(evaluate_condition("items.value.length == 2", &v), Some(true));
        assert_eq!(evaluate_condition("level.value < 0", &v), Some(true));
        assert_eq!(evaluate_condition("level.value == -2", &v), Some(true));
    }

    #[test]
    fn oversized_and_deep_conditions_are_rejected() {
        let v = values(&[("showclock", json!(true))]);
        let deep = format!("{}true{}", "(".repeat(300), ")".repeat(300));
        assert_eq!(evaluate_condition(&deep, &v), None);
        let long_unary = format!("{}true", "\u{21}".repeat(500));
        assert_eq!(evaluate_condition(&long_unary, &v), None);
        let long = format!("showclock.value{}\"\"", " ".repeat(9000));
        assert_eq!(evaluate_condition(&long, &v), None);
        let many = format!(
            "showclock.value == true{}",
            " && showclock.value == true".repeat(1200)
        );
        assert_eq!(evaluate_condition(&many, &v), None);
        assert!(condition_visible(&json!({"condition": deep}), &v));
    }

    #[test]
    fn color_and_slider_formatting() {
        assert_eq!(color_hex(&json!("0.2 0.4 0.8")), "#3366CC");
        assert_eq!(color_hex(&json!("NaN 0 0")), "#000000");
        assert_eq!(color_hex(&json!("1 0 0 0")), "#000000");
        assert_eq!(parse_color_input("#3366cc").as_deref(), Some("0.2000 0.4000 0.8000"));
        assert_eq!(parse_color_input("255 0 128").as_deref(), Some("1.0000 0.0000 0.5020"));
        assert_eq!(parse_color_input("NaN 0 0"), None);
        assert_eq!(parse_color_input("inf 0 0"), None);
        assert_eq!(parse_color_input("#12345"), None);
        assert_eq!(slider_text(3.0, &json!({})), "3");
        assert_eq!(slider_text(1.24, &json!({"fraction": true, "precision": 2})), "1.2");
        assert_eq!(slider_text(1.234, &json!({"fraction": true, "precision": 4})), "1.234");
        assert_eq!(slider_step(&json!({})), 1.0);
        assert_eq!(slider_step(&json!({"fraction": true, "precision": 2})), 0.1);
        assert_eq!(slider_step(&json!({"fraction": true, "precision": 4})), 0.001);
        assert_eq!(slider_step(&json!({"fraction": true, "step": 0.25})), 0.25);
    }
}