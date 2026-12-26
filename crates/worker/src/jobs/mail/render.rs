//! The `django.template` subset that `utils/utils.py:send_template_mail` meets in μLearn's `mails/*.html`, rendered
//! as Django 4.2's `render_to_string` does (autoescape on, `string_if_invalid` ""): text, `{# #}`, `{{ var|filter }}`
//! with `title`, `upper`, `default` and `date`, `if`/`elif`/`else` with `or`, `and`, `not`, `==` and `!=`, and
//! `extends`/`block`. Anything else is a [`RenderError::Syntax`] (other tags, filters and operators, float literals,
//! non-ASCII names). Not ported, as no mail needs them: attribute lookups such as `str.upper`, and `block.super`.

use std::{borrow::Cow, collections::HashMap, iter, iter::Peekable, vec::IntoIter};

use platform::py::{self, to_str, truthy};
use serde_json::{Map, Value};

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;

/// Deepest tag nesting, and most words in one `if`, before a template is refused: a bound on recursion.
const LIMIT: usize = 100;
/// What a missing variable is in output (Django's `string_if_invalid`); in an `if` it is None.
static EMPTY: Value = Value::String(String::new());

/// Why a template did not render. Never quotes a context value (contexts carry addresses and codes).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RenderError {
    /// No template has this name, or it extends itself through others (Django's `TemplateDoesNotExist` both times).
    #[error("no template named {0:?}, or one that extends itself")]
    Missing(String),
    /// Not Django template syntax, or beyond this subset: the template and the tag.
    #[error("template syntax error: {0}")]
    Syntax(String),
    /// A filter argument names a variable the context lacks (Django raises `VariableDoesNotExist`).
    #[error("no value for filter argument {0}")]
    Lookup(String),
}

/// Renders template `name`, finding it and any template it extends through `lookup`.
pub fn render(
    lookup: &dyn Fn(&str) -> Option<&'static str>,
    name: &str,
    context: &Map<String, Value>,
) -> Result<String, RenderError> {
    let (mut chain, mut next) = (Vec::<(String, Template)>::new(), Some(name.to_owned()));
    while let Some(name) = next.take() {
        let seen = chain.iter().any(|(seen, _)| *seen == name);
        let src = lookup(&name).filter(|_| !seen).ok_or_else(|| RenderError::Missing(name.clone()))?;
        let template = compile(src).map_err(|what| RenderError::Syntax(format!("{name}: {what}")))?;
        next.clone_from(&template.parent);
        chain.push((name, template));
    }
    let root = &chain[chain.len() - 1].1.nodes;
    let body = emit(root, context, &chain).map_err(|arg| RenderError::Lookup(format!("{arg} in {name}")))?;
    // Each template's text before its `extends`, child first, as Django renders it ahead of the `ExtendsNode`.
    Ok(chain.iter().flat_map(|(_, t)| t.pre.iter().copied()).chain([body.as_str()]).collect())
}

/// A parsed template: its parent, the text before its first tag, the rest, and every block by name.
struct Template {
    parent: Option<String>,
    pre: Vec<&'static str>,
    nodes: Vec<Node>,
    blocks: HashMap<&'static str, Vec<Node>>,
}

/// A node of a template; `If` holds each branch with its condition (`else` has one that always holds).
enum Node {
    Text(&'static str),
    Var(Expr),
    If(Vec<(Cond, Vec<Node>)>),
    Block(&'static str),
}

/// Django's `FilterExpression`: an operand and its filters.
struct Expr(Operand, Vec<Filter>);

/// Django's `Variable`: a literal with Django's safe mark (string literals have it), or a dotted name.
enum Operand {
    Lit(Value, bool),
    Path(&'static str),
}

/// A filter: a function of the value's `str()` and whether it keeps a safe mark (Django's `is_safe`), or `default`.
enum Filter {
    Map(fn(&str) -> String, bool),
    Default(Operand),
}

/// A smartif expression: an operand, `not`, or `or`, `and`, `==` or `!=` between two.
enum Cond {
    Leaf(Expr),
    Not(Box<Cond>),
    Bin(&'static str, Box<Cond>, Box<Cond>),
}

/// A value and whether Django marks it safe from escaping.
type Val<'a> = (Cow<'a, Value>, bool);

/// Renders `nodes`, each block from the most derived template that has it; fails naming a missing filter argument.
fn emit(nodes: &[Node], ctx: &Map<String, Value>, chain: &[(String, Template)]) -> Result<String, &'static str> {
    let sub =
        |out: String, b: Option<&Vec<Node>>| b.map_or(Ok(String::new()), |b| emit(b, ctx, chain)).map(|s| out + &s);
    nodes.iter().try_fold(String::new(), |out, node| match node {
        Node::Text(text) => Ok(out + text),
        Node::Var(expr) => Ok(out + &output(expr.resolve(ctx, &EMPTY)?)),
        Node::If(branches) => sub(out, branches.iter().find(|(cond, _)| cond.holds(ctx)).map(|(_, body)| body)),
        Node::Block(name) => sub(out, chain.iter().find_map(|(_, t)| t.blocks.get(name))),
    })
}

impl Cond {
    /// Python truthiness of smartif's `eval`: false where a filter argument found nothing.
    fn holds(&self, ctx: &Map<String, Value>) -> bool {
        self.eval(ctx).is_some_and(|v| truthy(&v))
    }

    /// Smartif's `eval`, `None` where a filter argument found nothing, which every operator catches as False.
    fn eval<'a>(&'a self, ctx: &'a Map<String, Value>) -> Option<Cow<'a, Value>> {
        let holds = match self {
            Cond::Leaf(expr) => return expr.resolve(ctx, &Value::Null).ok().map(|(v, _)| v),
            Cond::Not(x) => x.eval(ctx).is_some_and(|v| !truthy(&v)),
            Cond::Bin("or", x, y) => x.eval(ctx).is_some_and(|v| truthy(&v) || y.holds(ctx)),
            Cond::Bin("and", x, y) => x.eval(ctx).is_some_and(|v| truthy(&v) && y.holds(ctx)),
            Cond::Bin(op, x, y) => x.eval(ctx).zip(y.eval(ctx)).is_some_and(|(l, r)| py_eq(&l, &r) == (*op == "==")),
        };
        Some(Cow::Owned(Value::Bool(holds)))
    }
}

impl Expr {
    /// Django's `FilterExpression.resolve`: an unknown variable is `missing`, still filtered; a filter argument fails.
    fn resolve<'a>(&'a self, ctx: &'a Map<String, Value>, missing: &'a Value) -> Result<Val<'a>, &'static str> {
        let start = self.0.get(ctx).unwrap_or((Cow::Borrowed(missing), false));
        self.1.iter().try_fold(start, |(v, safe), filter| match filter {
            Filter::Map(f, keeps) => Ok((Cow::Owned(Value::String(f(&to_str(&v)))), safe && *keeps)),
            // `value or arg`: whichever it returns keeps its own safe mark.
            Filter::Default(arg) => arg.get(ctx).map(|arg| if truthy(&v) { (v, safe) } else { arg }),
        })
    }
}

impl Operand {
    /// The operand's value, or its dotted name if the lookup finds nothing.
    fn get<'a>(&'a self, ctx: &'a Map<String, Value>) -> Result<Val<'a>, &'static str> {
        match self {
            Operand::Lit(v, safe) => Ok((Cow::Borrowed(v), *safe)),
            Operand::Path(path) => lookup(ctx, path).map(|v| (v, false)).ok_or(*path),
        }
    }
}

/// Django's `Variable._resolve_lookup` on JSON: a context name or `True`/`False`/`None`, then keys or `int()` indexes.
fn lookup<'a>(ctx: &'a Map<String, Value>, path: &str) -> Option<Cow<'a, Value>> {
    let mut names = path.split('.');
    let start = match names.next().map(|first| (ctx.get(first), first))? {
        (Some(v), _) => Cow::Borrowed(v),
        (None, bool @ ("True" | "False")) => Cow::Owned(Value::Bool(bool == "True")),
        (None, "None") => Cow::Owned(Value::Null),
        _ => return None,
    };
    names.try_fold(start, |cur, name| {
        let index = || py::int(name).and_then(|i| usize::try_from(i).ok());
        match cur {
            Cow::Borrowed(Value::Object(map)) => map.get(name).map(Cow::Borrowed),
            Cow::Borrowed(Value::Array(items)) => items.get(index()?).map(Cow::Borrowed),
            _ => cur.as_str()?.chars().nth(index()?).map(|c| Cow::Owned(Value::String(c.into()))),
        }
    })
}

/// Python's `==` on JSON: `True == 1 == 1.0`, lists item by item, dicts in any key order, others by type and value.
fn py_eq(a: &Value, b: &Value) -> bool {
    // Integers and integral floats compare exactly (`Ok`), other floats as floats (`Err`).
    let float = |f: f64| if f.fract() == 0.0 && f.abs() < 1e38 { Ok(f as i128) } else { Err(f) };
    let num = |v: &Value| match v {
        Value::Bool(b) => Some(Ok(i128::from(*b))),
        Value::Number(n) => Some(n.as_i128().map_or_else(|| float(n.as_f64().unwrap_or_default()), Ok)),
        _ => None,
    };
    match (a, b, num(a), num(b)) {
        (Value::Array(x), Value::Array(y), ..) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q)),
        (Value::Object(x), Value::Object(y), ..) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| py_eq(v, w)))
        }
        (.., Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// Django's output of a value: `str()`, then, unless it is marked safe, `escape` (Python's `html.escape`).
fn output((value, safe): Val) -> String {
    let marks = [('&', "&amp;"), ('<', "&lt;"), ('>', "&gt;"), ('"', "&quot;"), ('\'', "&#x27;")];
    marks.iter().filter(|_| !safe).fold(to_str(&value), |s, (c, entity)| s.replace(*c, entity))
}

/// Django's `title`: Python's `str.title()`, then an ASCII capital after `[a-z]'` or an ASCII digit lowercased.
fn title(s: &str) -> String {
    let (mut t, mut cased) = (Vec::with_capacity(s.len()), false);
    for c in s.chars() {
        t.extend(if cased { c.to_lowercase().to_string() } else { c.to_uppercase().to_string() }.chars());
        cased = c.is_lowercase() || c.is_uppercase();
    }
    let before = |i: usize| (i.checked_sub(2).map(|j| t[j]), i.checked_sub(1).map(|j| t[j]));
    let fix = |i| matches!(before(i), (Some('a'..='z'), Some('\'')) | (_, Some('0'..='9')));
    t.iter().enumerate().map(|(i, &c)| if fix(i) { c.to_ascii_lowercase() } else { c }).collect()
}

/// A piece of a template and its kind: `b'{'` for the inside of `{{ }}`, `b'%'` of `{% %}`, `b' '` for text.
type Tok = (u8, &'static str);

/// Django's `Lexer.tokenize`: a tag ends at its first closer on the same line (`tag_re` has no DOTALL), stripped.
fn lex(src: &'static str) -> Vec<Tok> {
    let (mut toks, mut text, mut at) = (Vec::new(), 0, 0);
    while let Some(open) = src[at..].find('{').map(|n| at + n) {
        at = open + 1;
        // `{%`, `{{` or `{#` (a comment, which becomes empty text), and the rest of its line.
        let Some(k) = src.as_bytes().get(at).and_then(|b| b"%{#".iter().position(|c| c == b)) else { continue };
        let line = src[at + 1..].split('\n').next().unwrap_or_default();
        let Some(len) = line.find(["%}", "}}", "#}"][k]) else { continue };
        toks.extend([(b' ', &src[text..open]), (b"%{ "[k], if k == 2 { "" } else { py::strip(&line[..len]) })]);
        (at, text) = (at + len + 3, at + len + 3);
    }
    toks.push((b' ', &src[text..]));
    toks
}

/// Parses a template: the text before an `{% extends "name" %}` (a quoted name, as every mail has), then the rest.
fn compile(src: &'static str) -> Result<Template, String> {
    let mut parser = Parser { toks: lex(src).into_iter().peekable(), blocks: HashMap::new() };
    let pre = iter::from_fn(|| parser.toks.next_if(|t| t.0 == b' ').map(|t| t.1)).collect();
    let extends = |&(kind, tag): &Tok| kind == b'%' && tag.split(py::is_space).next() == Some("extends");
    let parent = match parser.toks.next_if(extends) {
        Some((_, tag)) => match (words(tag).len(), words(tag).get(1).copied().map(operand)) {
            (2, Some(Ok((Operand::Lit(Value::String(parent), true), "")))) => Some(parent),
            _ => return Err(format!("'{tag}' takes one quoted template name")),
        },
        _ => None,
    };
    let nodes = parser.parse(&[], 0)?.0;
    Ok(Template { parent, pre, nodes, blocks: parser.blocks })
}

/// Django's `Parser` over a template's tokens, with the blocks so far by name.
struct Parser {
    toks: Peekable<IntoIter<Tok>>,
    blocks: HashMap<&'static str, Vec<Node>>,
}

impl Parser {
    /// Django's `Parser.parse`: the nodes up to the first tag named in `until`, and that tag.
    fn parse(&mut self, until: &[&str], depth: usize) -> Result<(Vec<Node>, Option<&'static str>), String> {
        let mut nodes = Vec::new();
        while let Some((kind, text)) = self.toks.next() {
            nodes.push(match (kind, text.split(py::is_space).next().unwrap_or_default()) {
                (b' ', _) => Node::Text(text),
                (b'{', _) => Node::Var(expr(text)?),
                (_, name) if until.contains(&name) => return Ok((nodes, Some(text))),
                (_, "if") if depth < LIMIT => self.if_tag(&text[2..], depth + 1)?,
                (_, "block") if depth < LIMIT => self.block_tag(text, depth + 1)?,
                _ => return Err(format!("unknown, misplaced or too deeply nested tag '{text}'")),
            });
        }
        Ok((nodes, None))
    }

    /// Django's `do_if`: `if`, any `elif`s, an optional `else` (a condition that always holds), then `endif` exactly.
    fn if_tag(&mut self, test: &'static str, depth: usize) -> Result<Node, String> {
        let (mut branches, mut test) = (Vec::new(), Some(test));
        loop {
            let cond = test.map_or(Ok(Cond::Leaf(Expr(Operand::Lit(true.into(), false), Vec::new()))), condition)?;
            let until: &[&str] = if test.is_some() { &["elif", "else", "endif"] } else { &["endif"] };
            let (body, end) = self.parse(until, depth)?;
            branches.push((cond, body));
            test = match end.map(|tag| (tag, tag.strip_prefix("elif"))) {
                Some(("endif", _)) => return Ok(Node::If(branches)),
                Some(("else", _)) => None,
                Some((_, Some(test))) => Some(test),
                end => return Err(format!("'if' closed by '{}'", end.map_or("nothing", |(tag, _)| tag))),
            };
        }
    }

    /// Django's `do_block`: one name, once in the template, closed by `endblock` or `endblock <name>`.
    fn block_tag(&mut self, tag: &'static str, depth: usize) -> Result<Node, String> {
        let [_, name] = tag.split(py::is_space).filter(|w| !w.is_empty()).collect::<Vec<_>>()[..] else {
            return Err(format!("'{tag}' takes one name"));
        };
        match self.parse(&["endblock"], depth)? {
            (body, Some(end)) if end == "endblock" || end.strip_prefix("endblock ") == Some(name) => {
                self.blocks.insert(name, body).map_or(Ok(Node::Block(name)), |_| Err(format!("block '{name}' twice")))
            }
            (_, end) => Err(format!("block '{name}' closed by '{}'", end.unwrap_or("nothing"))),
        }
    }
}

/// Django's `FilterExpression` parse: an operand, then `|name` or `|name:arg` filters as `args_check` allows them.
fn expr(text: &'static str) -> Result<Expr, String> {
    let bad = |what: &str| format!("{what} in '{text}'");
    let (base, mut rest) = operand(text).map_err(bad)?;
    let mut filters = Vec::new();
    while !rest.is_empty() {
        let bar = rest.trim_start_matches(py::is_space).strip_prefix('|').ok_or_else(|| bad("text left over"))?;
        let r = bar.trim_start_matches(py::is_space);
        let (name, r) = r.split_at(r.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(r.len()));
        let arg = r.strip_prefix(':').map(operand).transpose().map_err(bad)?;
        let (arg, r) = arg.map_or((None, r), |(arg, r)| (Some(arg), r));
        filters.push(match (name, arg) {
            ("title", None) => Filter::Map(title, true),
            ("upper", None) => Filter::Map(str::to_uppercase, false),
            // `date` gives "" for anything but a date or datetime, and a JSON value is never one.
            ("date", None | Some(Operand::Lit(Value::String(_), true))) => Filter::Map(|_| String::new(), false),
            ("default", Some(arg)) => Filter::Default(arg),
            _ => return Err(bad(&format!("unknown filter, or wrong argument, '{name}'"))),
        });
        rest = r;
    }
    Ok(Expr(base, filters))
}

/// Django's `TemplateIfParser`: smartif's Pratt parser, binding `or` at 6, `and` 7, `not` 8, `==` and `!=` 10.
fn condition(test: &'static str) -> Result<Cond, String> {
    let words = Some(words(test)).filter(|words| words.len() <= LIMIT).ok_or("if expression too long")?;
    let mut words = words.into_iter().peekable();
    let cond = pratt(&mut words, 0)?;
    words.next().map_or(Ok(cond), |word| Err(format!("unused '{word}' at the end of if '{}'", py::strip(test))))
}

/// Smartif's `expression(rbp)`; an infix operator of binding power 0 is one this subset refuses.
fn pratt(words: &mut Peekable<IntoIter<&'static str>>, rbp: u8) -> Result<Cond, String> {
    let power = |word: &str| match word {
        "or" => Some(6),
        "and" => Some(7),
        "==" | "!=" => Some(10),
        "not" | "in" | "is" | "<" | "<=" | ">" | ">=" => Some(0),
        _ => None,
    };
    let mut left = match words.next() {
        Some("not") => Cond::Not(Box::new(pratt(words, 8)?)),
        Some(word) if power(word).is_none() => Cond::Leaf(expr(word)?),
        word => return Err(format!("'{}' where an operand belongs", word.unwrap_or("end of if"))),
    };
    while let Some(&op) = words.peek() {
        match power(op) {
            Some(0) => return Err(format!("unsupported '{op}' in if")),
            Some(bp) if bp > rbp => {
                words.next();
                left = Cond::Bin(op, Box::new(left), Box::new(pratt(words, bp)?));
            }
            _ => break,
        }
    }
    Ok(left)
}

/// Django's `smart_split`: words split at white space, a word running on through any quoted string in it.
fn words(s: &str) -> Vec<&str> {
    let (mut words, mut rest) = (Vec::new(), s.trim_start_matches(py::is_space));
    while !rest.is_empty() {
        let mut end = 0;
        while let Some(c) = rest[end..].chars().next().filter(|&c| !py::is_space(c)) {
            end += quoted_len(&rest[end..]).unwrap_or(c.len_utf8());
        }
        words.push(&rest[..end]);
        rest = rest[end..].trim_start_matches(py::is_space);
    }
    words
}

/// The length of the quoted string (`strdq`/`strsq`: a backslash escapes any character) that starts `s`, if any.
fn quoted_len(s: &str) -> Option<usize> {
    let (bytes, mut at) = (s.as_bytes(), 1);
    let quote = *bytes.first().filter(|&&b| b == b'"' || b == b'\'')?;
    while bytes.get(at).is_some_and(|&b| b != quote) {
        at += if bytes[at] == b'\\' { 2 } else { 1 };
    }
    (at < bytes.len()).then_some(at + 1)
}

/// Django's `Variable` at the start of `s`, and the rest of `s`: a quoted string (unescaped as
/// `unescape_string_literal` does, marked safe), an integer as Python's `int()` reads it, or a dotted ASCII name.
fn operand(s: &'static str) -> Result<(Operand, &'static str), &'static str> {
    if let Some(n) = quoted_len(s) {
        let text = s[1..n - 1].replace(&format!("\\{}", &s[..1]), &s[..1]).replace("\\\\", "\\");
        return Ok((Operand::Lit(Value::String(text), true), &s[n..]));
    }
    // Django's name pattern `[\w.]+`, else its number pattern `[-+.]?\d[\d.e]*`, here for a sign and an integer.
    let n = match s.strip_prefix(['+', '-']) {
        Some(digits) => 1 + digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len()),
        None => s.find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.').unwrap_or(s.len()),
    };
    let (var, rest) = s.split_at(n);
    match var.chars().next() {
        // Django reads such a name as a number: an integer here, a float refused.
        Some('0'..='9' | '+' | '-' | '.') => {
            let int = py::int(var).and_then(serde_json::Number::from_i128).ok_or("not an integer")?;
            Ok((Operand::Lit(Value::Number(int), false), rest))
        }
        Some(c) if c != '_' && !var.contains("._") => Ok((Operand::Path(var), rest)),
        _ => Err("no variable, or one that begins with an underscore"),
    }
}
