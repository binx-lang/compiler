//! What the text before the cursor means, for editors: the value a chain of
//! calls gives (`http.routes().get(...).`), the type that's expected where
//! something is being written, and the call the cursor is inside.
//!
//! The line being typed doesn't compile yet, so there's no checked code for
//! it: this reads the text itself, backwards from the cursor, and takes the
//! names and types from the last version that compiled. What it can't tell,
//! it doesn't guess: the editor then offers the names in reach, as before.

use crate::ast::{Func, TypeDecl, TypeExpr};
use crate::check::{self, Type};
use crate::generics::UNSHOWN;
use crate::ide::{case_text, funcs_written, types_written, Binding, Loaded};
use std::collections::HashSet;

/// The text up to the cursor, byte for byte, with what's inside finished
/// strings and comments blanked: a parenthesis in there means nothing.
/// `None` when the cursor itself is inside a text or a comment.
pub fn code_before(text: &str) -> Option<Vec<u8>> {
    #[derive(PartialEq)]
    enum In {
        /// Where it started, its quote, and whether there are three.
        Text(usize, u8, bool),
        /// `{...}` inside a text: how many `{` deep.
        Code(usize),
    }
    let b = text.as_bytes();
    let mut out = b.to_vec();
    let mut open: Vec<In> = Vec::new();
    // Where the texts known to go on over several lines start: looked for
    // once each, not again at every line of theirs.
    let mut long: HashSet<usize> = HashSet::new();
    let mut i = 0;
    while i < b.len() {
        match open.last_mut() {
            Some(In::Text(start, quote, three)) => {
                let (start, quote, three) = (*start, *quote, *three);
                let ends = if three {
                    b[i..].starts_with(b"\"\"\"")
                } else {
                    b[i] == quote
                };
                if ends {
                    let end = i + if three { 3 } else { 1 };
                    out[start..end].fill(b'_');
                    out[start] = b'"';
                    out[end - 1] = b'"';
                    open.pop();
                    i = end;
                    continue;
                }
                match b[i] {
                    b'\\' => i += 1,
                    b'{' if quote == b'"' => open.push(In::Code(0)),
                    b'\n' if !three && long.contains(&start) => {}
                    b'\n' if !three && crate::lexer::text_over_lines(b, start).is_some() => {
                        long.insert(start);
                    }
                    // The cursor is in a text that starts on the next line.
                    b'\n' if !three && b[start + 1..i].trim_ascii().is_empty() => return None,
                    // A text that was never finished: only its own line.
                    b'\n' if !three => {
                        out[start..i].fill(b' ');
                        open.clear();
                    }
                    _ => {}
                }
            }
            within => {
                let rest = &b[i..];
                if rest.starts_with(b"//") {
                    let end = rest.iter().position(|&c| c == b'\n');
                    let end = i + end?;
                    out[i..end].fill(b' ');
                    i = end;
                    continue;
                }
                if rest.starts_with(b"/*") {
                    let end = rest.windows(2).skip(2).position(|w| w == b"*/");
                    let end = i + end? + 4;
                    out[i..end].fill(b' ');
                    i = end;
                    continue;
                }
                match b[i] {
                    b'"' if rest.starts_with(b"\"\"\"") => {
                        open.push(In::Text(i, b'"', true));
                        i += 2;
                    }
                    c @ (b'"' | b'\'') => open.push(In::Text(i, c, false)),
                    b'{' => {
                        if let Some(In::Code(deep)) = within {
                            *deep += 1;
                        }
                    }
                    b'}' => {
                        if let Some(In::Code(deep)) = within {
                            if *deep == 0 {
                                open.pop();
                            } else {
                                *deep -= 1;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        i += 1;
    }
    (!matches!(open.last(), Some(In::Text(..)))).then_some(out)
}

/// One step of a chain, read from left to right.
#[derive(Debug, Clone, PartialEq)]
enum Step {
    Name(String),
    Call,
    Index,
    /// `?`
    Try,
    /// `"text"`
    Text,
    Number,
    /// `( ... )` around something: from, to.
    Group(usize, usize),
    /// `[ ... ]`, a list: the same.
    List(usize, usize),
}

fn is_name(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 128
}

/// Where what comes before `at` ends: without spaces and new lines.
fn trimmed(code: &[u8], at: usize) -> usize {
    let blank = |c: &&u8| c.is_ascii_whitespace();
    at - code[..at].iter().rev().take_while(blank).count()
}

/// The place of the bracket that the one just before `end` closes.
fn opener(code: &[u8], end: usize) -> Option<usize> {
    let mut deep = 0;
    for i in (0..end).rev() {
        match code[i] {
            b')' | b']' | b'}' => deep += 1,
            b'(' | b'[' | b'{' => {
                deep -= 1;
                if deep == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// The chain that ends at `end`: where it starts, and its steps.
fn chain(code: &[u8], end: usize) -> Option<(usize, Vec<Step>)> {
    let mut e = end;
    let mut steps = Vec::new();
    loop {
        let c = *code[..e].last()?;
        // What's called or looked into is right before its bracket.
        let on_something =
            |o: usize| o > 0 && (is_name(code[o - 1]) || matches!(code[o - 1], b')' | b']'));
        match c {
            b')' => {
                let o = opener(code, e)?;
                if !on_something(o) {
                    steps.push(Step::Group(o + 1, e - 1));
                    e = o;
                    break;
                }
                steps.push(Step::Call);
                e = o;
            }
            b']' => {
                let o = opener(code, e)?;
                if !on_something(o) {
                    steps.push(Step::List(o + 1, e - 1));
                    e = o;
                    break;
                }
                steps.push(Step::Index);
                e = o;
            }
            b'?' => {
                steps.push(Step::Try);
                e -= 1;
            }
            b'"' => {
                e = code[..e - 1].iter().rposition(|&c| c == b'"')?;
                steps.push(Step::Text);
                break;
            }
            c if is_name(c) => {
                let start = e - code[..e].iter().rev().take_while(|c| is_name(**c)).count();
                let word = String::from_utf8_lossy(&code[start..e]).into_owned();
                e = start;
                if c.is_ascii_digit() && word.starts_with(|c: char| c.is_ascii_digit()) {
                    steps.push(Step::Number);
                    break;
                }
                steps.push(Step::Name(word));
                let k = trimmed(code, e);
                if k > 1 && code[k - 1] == b'.' && code[k - 2] != b'.' {
                    e = trimmed(code, k - 1);
                } else {
                    break;
                }
            }
            _ => return None,
        }
    }
    steps.reverse();
    Some((e, steps))
}

/// What a name or a chain is.
#[derive(Clone)]
enum What<'p> {
    /// A module, by the name it has in the whole program.
    Module(String),
    /// A type's name: `Order` in `Order.find(1)`.
    Type(&'p TypeDecl),
    Value(Type),
    Call(Target<'p>),
}

/// What can be called.
#[derive(Clone)]
pub enum Target<'p> {
    Func(&'p Func),
    /// A value of a type is made.
    Make(&'p TypeDecl),
    /// A case of an enum is: its place.
    Case(&'p TypeDecl, usize),
    /// A method of the language's own types, or a function in a variable.
    Known(Vec<Type>, Type),
}

/// What's expected at the cursor: a value of this type, or one of an enum's
/// cases as `match` writes them.
pub struct Wanted {
    pub ty: Type,
    pub pattern: bool,
    /// Where what holds it starts: for a pattern, the `{` of its `match`.
    from: usize,
}

/// A case that fits at the cursor.
pub struct Case {
    /// What goes before its name in this file: nothing, or `inflect.`.
    pub before: String,
    pub name: String,
    /// Its text between quotes, when that's how it's offered.
    pub text: Option<String>,
    pub detail: String,
}

/// The call the cursor is inside.
pub struct Calling<'p> {
    pub target: Target<'p>,
    /// Which value is being written, from 0; or its name, in `city: `.
    pub at: usize,
    pub named: Option<String>,
    /// Nothing is written of this one yet, and which names were used.
    pub starts: bool,
    pub used: Vec<String>,
}

pub struct Reach<'a, 'p> {
    pub l: &'a Loaded<'p>,
    pub code: Vec<u8>,
    /// The module of the file the cursor is in, and the names in scope.
    pub module: String,
    pub scope: Vec<Binding>,
    pub func: Option<&'p Func>,
}

impl<'p> Reach<'_, 'p> {
    // ------------------------------------------------------------ types

    /// The type that `t`, written in `module`, is. A `T!` is its `T`: that's
    /// what the code after a call works with.
    fn ty(&self, module: &str, t: &TypeExpr) -> Option<Type> {
        let of = |x: &TypeExpr| self.ty(module, x).map(Box::new);
        Some(match t {
            TypeExpr::Named(n, _) => return self.type_called(module, n),
            TypeExpr::List(x, _) => Type::List(of(x)?),
            TypeExpr::Map(k, v, _) => Type::Map(of(k)?, of(v)?),
            TypeExpr::Chan(x, _) => Type::Chan(of(x)?),
            TypeExpr::Opt(x, _) => Type::Opt(of(x)?),
            TypeExpr::Res(Some(x), _) => return self.ty(module, x),
            TypeExpr::Fn(ps, r, _) => {
                // (A `T` isn't known here: the others are.)
                let known = |t: &TypeExpr| self.ty(module, t).unwrap_or(Type::Never);
                let r = r.as_ref().map_or(Type::Unit, |r| known(r));
                Type::Func(ps.iter().map(known).collect(), Box::new(r))
            }
            TypeExpr::Known(t, _) => self.plain(t.clone()),
            TypeExpr::Res(None, _) | TypeExpr::Received(..) | TypeExpr::App(..) => return None,
        })
    }

    fn type_called(&self, module: &str, name: &str) -> Option<Type> {
        Some(match name {
            "Int" => Type::Int,
            "Float" => Type::Float,
            "Decimal" => Type::Decimal,
            "Bool" => Type::Bool,
            "String" => Type::Str,
            "Bytes" => Type::Bytes,
            "Byte" => Type::Byte,
            "Json" => Type::Json,
            "Process" => Type::Proc,
            _ => {
                let (home, short) = match name.rsplit_once('.') {
                    Some((m, n)) => (self.real(module, m), n),
                    None => (module.to_string(), name),
                };
                return self.type_in(&home, short);
            }
        })
    }

    fn type_in(&self, home: &str, short: &str) -> Option<Type> {
        let c = self.l.checked;
        let full = check::qualify(home, short);
        // (An enum has a struct of its name too, which no value is.)
        if let Some(eid) = c.enums.iter().position(|e| e.name == full) {
            return Some(Type::Enum(eid));
        }
        let its = |s: &check::StructInfo| s.case_of.is_none() && s.name == full;
        c.structs.iter().position(its).map(Type::Struct)
    }

    /// The type of a `let price: Decimal =`, as text.
    fn type_text(&self, text: &str) -> Option<Type> {
        let text = text.trim();
        if let Some(x) = text.strip_suffix('?') {
            return Some(Type::Opt(Box::new(self.type_text(x)?)));
        }
        if let Some(x) = text.strip_suffix('!') {
            return self.type_text(x);
        }
        if let Some(x) = text.strip_prefix("List[").and_then(|x| x.strip_suffix(']')) {
            return Some(Type::List(Box::new(self.type_text(x)?)));
        }
        let found = match text.rsplit_once('.') {
            Some((m, n)) => self.of_module(&self.real(&self.module, m), n),
            None => self.name(text),
        };
        match found {
            Some(What::Type(t)) => self.type_in(&t.module, &t.name),
            _ => self.type_called(&self.module, text),
        }
    }

    /// `T` for the result `T!` (an enum of the compiler's), or the type.
    fn plain(&self, t: Type) -> Type {
        match &t {
            Type::Enum(eid) => match self.l.checked.result_inner.get(eid) {
                Some(inner) => inner.clone(),
                None => t,
            },
            _ => t,
        }
    }

    // ------------------------------------------------------------ names

    /// The module that `m` is in `module`.
    fn real(&self, module: &str, m: &str) -> String {
        let names = self.l.prog.aliases.get(module);
        names.and_then(|a| a.get(m)).map_or(m, |g| g).to_string()
    }

    /// The modules the file imports: the name it uses, and the real one.
    fn imports(&self) -> impl Iterator<Item = (&str, String)> {
        let all = self.l.prog.imports.get(&self.module).into_iter().flatten();
        let shown = all.filter(|m| !m.contains(UNSHOWN) && !m.contains('$'));
        shown.map(|m| (m.as_str(), self.real(&self.module, m)))
    }

    /// What `name` is by itself, in this file.
    fn name(&self, name: &str) -> Option<What<'p>> {
        if let Some(b) = self.scope.iter().rev().find(|b| b.name == name) {
            return self.variable(b).map(What::Value);
        }
        if let Some((_, real)) = self.imports().find(|(m, _)| *m == name) {
            return Some(What::Module(real));
        }
        // `import kit.{Quotes}`: the type by itself, and `kit.Double`.
        let listed = self.l.prog.named.get(&self.module).into_iter().flatten();
        for (n, from, _) in listed {
            let home = self.real(&self.module, from);
            if n == name {
                return self.of_module(&home, name);
            }
            if from == name {
                return Some(What::Module(home));
            }
        }
        self.of_module(&self.module, name)
    }

    fn variable(&self, b: &Binding) -> Option<Type> {
        if let Some(t) = &b.ty {
            return Some(self.plain(t.clone()));
        }
        // A parameter: its type as it's written; a method's `self` has none.
        let f = self.func?;
        let p = f.params.iter().find(|p| p.name == b.name)?;
        match &f.method {
            Some(m) if p.name == "self" => self.type_called(&f.module, &m.owner),
            _ => self.ty(&f.module, &p.ty),
        }
    }

    /// `name` in the module `home`, or offered by it from another file.
    fn of_module(&self, home: &str, name: &str) -> Option<What<'p>> {
        let constant = format!("{name}$0let");
        for f in funcs_written(self.l) {
            if f.module != home || f.method.is_some() {
                continue;
            }
            if f.name == name {
                return Some(What::Call(Target::Func(f)));
            }
            if f.name == constant {
                return self.ty(home, f.ret.as_ref()?).map(What::Value);
            }
        }
        for t in types_written(self.l).filter(|t| t.module == home) {
            if t.name == name {
                return Some(What::Type(t));
            }
            if let Some(c) = case_named(t, name) {
                return Some(self.case(t, c));
            }
        }
        for x in self.l.prog.exports.iter().filter(|x| x.module == home) {
            let found = self.of_module(&x.home, &x.name);
            match found {
                Some(What::Type(t)) if x.name != name => {
                    if let Some(c) = case_named(t, name) {
                        return Some(self.case(t, c));
                    }
                }
                Some(found) if x.name == name => return Some(found),
                _ => {}
            }
        }
        None
    }

    /// The case at `c` of `t`: a value, or a call when it holds something.
    fn case(&self, t: &'p TypeDecl, c: usize) -> What<'p> {
        What::Call(Target::Case(t, c))
    }

    // ------------------------------------------------------------ chains

    /// The type of the value that the text up to `end` gives.
    pub fn value(&self, end: usize) -> Option<Type> {
        let (_, steps) = chain(&self.code, trimmed(&self.code, end))?;
        self.value_of(&steps)
    }

    fn value_of(&self, steps: &[Step]) -> Option<Type> {
        match self.follow(steps)? {
            What::Value(t) => Some(t),
            // A case without fields is written without parentheses.
            What::Call(Target::Case(t, _)) => self.type_in(&t.module, &t.name),
            _ => None,
        }
    }

    fn follow(&self, steps: &[Step]) -> Option<What<'p>> {
        let mut steps = steps.iter();
        let mut now = match steps.next()? {
            Step::Name(n) => self.name(n)?,
            Step::Text => What::Value(Type::Str),
            Step::Number => What::Value(Type::Int),
            Step::Group(from, to) => {
                let end = trimmed(&self.code, *to);
                let (start, _) = chain(&self.code, end)?;
                if trimmed(&self.code, start) > *from {
                    return None; // a calculation
                }
                What::Value(self.value(end)?)
            }
            // As its first item is.
            Step::List(from, to) => {
                let mut deep = 0;
                let first = self.code[*from..*to].iter().position(|c| {
                    match c {
                        b'(' | b'[' | b'{' => deep += 1,
                        b')' | b']' | b'}' => deep -= 1,
                        _ => {}
                    }
                    *c == b',' && deep == 0
                });
                let end = trimmed(&self.code, first.map_or(*to, |n| from + n));
                let (start, _) = chain(&self.code, end)?;
                if trimmed(&self.code, start) > *from {
                    return None; // a calculation
                }
                What::Value(Type::List(Box::new(self.value(end)?)))
            }
            Step::Call | Step::Index | Step::Try => return None,
        };
        for step in steps {
            now = match (now, step) {
                (now, Step::Try) => now,
                (What::Module(m), Step::Name(n)) => self.of_module(&m, n)?,
                (What::Type(t), Step::Name(n)) => What::Call(self.on_type(t, n)?),
                (What::Value(t), Step::Name(n)) => self.member(&t, n)?,
                (What::Value(Type::List(x)), Step::Index) => What::Value(*x),
                (What::Value(Type::Map(_, v)), Step::Index) => What::Value(Type::Opt(v)),
                (What::Value(Type::Func(_, r)), Step::Call) => What::Value(self.plain(*r)),
                (What::Type(t), Step::Call) => What::Value(self.type_in(&t.module, &t.name)?),
                (What::Call(f), Step::Call) => What::Value(self.gives(&f)?),
                _ => return None,
            };
        }
        Some(now)
    }

    fn gives(&self, f: &Target) -> Option<Type> {
        match f {
            Target::Func(f) => match &f.method {
                Some(m) if m.var && !m.answers => None,
                _ => self.ty(&f.module, f.ret.as_ref()?),
            },
            Target::Make(t) | Target::Case(t, _) => self.type_in(&t.module, &t.name),
            Target::Known(_, r) => Some(r.clone()).filter(|r| *r != Type::Unit),
        }
    }

    /// `Order.find`: a function of the type itself.
    fn on_type(&self, t: &TypeDecl, name: &str) -> Option<Target<'p>> {
        let its = |f: &&'p Func| {
            f.method.as_ref().is_some_and(|m| {
                f.module == t.module && m.on_type && m.owner == t.name && m.name == name
            })
        };
        self.l.prog.funcs.iter().find(its).map(Target::Func)
    }

    /// `order.city`, `order.total`: a field, or a method.
    fn member(&self, t: &Type, name: &str) -> Option<What<'p>> {
        let c = self.l.checked;
        if let Type::Struct(sid) = t {
            let field = c.structs[*sid].fields.iter().find(|(n, _)| n == name);
            if let Some((_, ft)) = field {
                return Some(What::Value(self.plain(ft.clone())));
            }
        }
        if let Some((params, ret)) = built_in(t, name) {
            return Some(What::Call(Target::Known(params, ret)));
        }
        let owner = match t {
            Type::Struct(sid) => Some((&c.structs[*sid].module, &c.structs[*sid].name)),
            Type::Enum(eid) => Some((&c.enums[*eid].module, &c.enums[*eid].name)),
            _ => None,
        };
        let added = c.extended.get(&(t.clone(), name.to_string()));
        let its = |f: &&'p Func| {
            let Some(m) = f.method.as_ref().filter(|m| !m.on_type && m.name == name) else {
                return false;
            };
            if m.extends {
                return added.is_some_and(|k| k.contains(&check::qualify(&f.module, &f.name)));
            }
            owner.is_some_and(|(home, full)| {
                f.module == *home && *full == check::qualify(home, &m.owner)
            })
        };
        let mut all = crate::ide::methods_written(self.l);
        let found = all.find(its);
        found.map(|f| What::Call(Target::Func(f)))
    }

    // ------------------------------------------------------------ closures

    /// Puts in scope what the closures around the cursor take, and the names
    /// that they and the blocks around it have by now. The closure is being
    /// written, so no version of the file that compiled may have it.
    pub fn enter_closures(&mut self) {
        // Each bracket around the cursor, and where the piece it's in starts.
        let mut around = Vec::new();
        let mut at = self.code.len();
        loop {
            let (open, _, from) = self.around(at);
            around.push((from, at, open));
            match open {
                Some(o) => at = o,
                None => break,
            }
        }
        for (from, to, open) in around.into_iter().rev() {
            if open.is_some_and(|o| self.code[o] == b'{') {
                self.names_of_block(open.expect("a brace") + 1, from);
            }
            self.enter(from, to);
        }
    }

    /// `fn(o) => o.` or `fn(o) {` in the piece from `from` to `to`.
    fn enter(&mut self, from: usize, to: usize) {
        let piece = &self.code[from..to];
        let starts =
            |i: &usize| piece[*i..].starts_with(b"fn(") && (*i == 0 || !is_name(piece[*i - 1]));
        let Some(start) = (0..piece.len()).rev().find(starts) else {
            return;
        };
        let (mut deep, mut commas) = (0, Vec::new());
        let open = from + start + 2;
        let close = (open..to).find(|&i| {
            match self.code[i] {
                b'(' | b'[' => deep += 1,
                b')' | b']' => deep -= 1,
                b',' if deep == 1 => commas.push(i),
                _ => {}
            }
            deep == 0
        });
        // (The parameters themselves are still being written.)
        let Some(close) = close else {
            return;
        };
        let expected = match self.wanted(from + start).map(|w| w.ty) {
            Some(Type::Func(ps, _)) => ps,
            _ => Vec::new(),
        };
        let mut start = open + 1;
        commas.push(close);
        for (i, end) in commas.into_iter().enumerate() {
            let text = String::from_utf8_lossy(&self.code[start..end]).into_owned();
            start = end + 1;
            let (name, ty) = match text.split_once(':') {
                Some((name, ty)) => (name, self.type_text(ty)),
                None => (&*text, expected.get(i).cloned()),
            };
            self.found(name.trim(), ty);
        }
    }

    /// `let total = o.total()` in the lines from `from` to `to`: names that
    /// no version that compiled has.
    fn names_of_block(&mut self, from: usize, to: usize) {
        let (mut start, mut deep) = (from, 0);
        for i in from..to {
            match self.code[i] {
                b'(' | b'[' | b'{' => deep += 1,
                b')' | b']' | b'}' => deep -= 1,
                // Only this block's own lines, not those of blocks inside it;
                // and `.get(...)` on the next line is still the same one.
                b'\n' if deep == 0 && !self.goes_on(i, to) => {
                    self.name_of_line(start, i);
                    start = i + 1;
                }
                _ => {}
            }
        }
    }

    /// Does the line after `end` begin with a dot?
    fn goes_on(&self, end: usize, to: usize) -> bool {
        let mut next = self.code[end..to].iter();
        next.find(|c| !c.is_ascii_whitespace()) == Some(&b'.')
    }

    fn name_of_line(&mut self, start: usize, end: usize) {
        let text = String::from_utf8_lossy(&self.code[start..end]).into_owned();
        let text = text.trim();
        let said = text.strip_prefix("let ").or(text.strip_prefix("var "));
        let Some((name, _)) = said.and_then(|t| t.split_once('=')) else {
            return;
        };
        let (name, ty) = match name.split_once(':') {
            Some((name, ty)) => (name, self.type_text(ty)),
            None => (name, self.value(end)),
        };
        let name = name.trim();
        // What compiled knows best.
        if !self.scope.iter().any(|b| b.name == name && b.ty.is_some()) {
            self.found(name, ty);
        }
    }

    /// Puts a name in scope, when its type is known.
    fn found(&mut self, name: &str, ty: Option<Type>) {
        let known = |t: &Type| !matches!(t, Type::Never | Type::Unit);
        let is_name = !name.is_empty() && name.bytes().all(is_name) && name != "_";
        let Some(ty) = ty.filter(known).filter(|_| is_name) else {
            return;
        };
        self.scope.push(Binding {
            name: name.to_string(),
            span: crate::diag::Span::new(0, 0),
            detail: format!("{name}: {}", crate::ide::type_name(self.l.checked, &ty)),
            ty: Some(ty),
        });
    }

    // ------------------------------------------------------------ the cursor

    /// Where the chain being typed at the end of the text starts:
    /// `inflect.Pt` whole, or the word.
    pub fn typing_from(&self) -> usize {
        let end = self.code.len();
        let word = end - self.code.iter().rev().take_while(|c| is_name(**c)).count();
        let dot = trimmed(&self.code, word);
        if dot > 0 && self.code[dot - 1] == b'.' {
            if let Some((start, _)) = chain(&self.code, trimmed(&self.code, dot - 1)) {
                return start;
            }
        }
        word
    }

    /// Is the word at the end after the dot of something other than a name:
    /// `http.routes().ge`?
    pub fn after_call(&self) -> bool {
        let end = self.code.len();
        let word = end - self.code.iter().rev().take_while(|c| is_name(**c)).count();
        let Some(before) = self.code[..word].strip_suffix(b".") else {
            return false;
        };
        let last = before[..trimmed(before, before.len())].last();
        last.is_some_and(|c| !is_name(*c) && *c != b'.')
    }

    /// The bracket that `at` is inside (`None`: none), how many commas are
    /// between them, and where the piece that `at` is in starts.
    fn around(&self, at: usize) -> (Option<usize>, usize, usize) {
        let (mut commas, mut piece, mut line) = (0, None, None);
        let mut i = at;
        while i > 0 {
            match self.code[i - 1] {
                b')' | b']' | b'}' => match opener(&self.code, i) {
                    Some(o) => {
                        i = o;
                        continue;
                    }
                    None => break,
                },
                c @ (b'(' | b'[' | b'{') => {
                    // Between braces a new line ends what's before it.
                    let from = if c == b'{' { piece.max(line) } else { piece };
                    return (Some(i - 1), commas, from.unwrap_or(i));
                }
                b',' => {
                    commas += 1;
                    piece = piece.or(Some(i));
                }
                b'\n' => line = line.or(Some(i)),
                _ => {}
            }
            i -= 1;
        }
        (None, commas, line.unwrap_or(0))
    }

    /// What's called by the `(` at `open`.
    fn target(&self, open: usize) -> Option<Target<'p>> {
        let before = *self.code[..open].last()?;
        if !is_name(before) && before != b')' && before != b']' {
            return None;
        }
        let (_, steps) = chain(&self.code, open)?;
        match self.follow(&steps)? {
            What::Call(f) => Some(f),
            What::Type(t) if t.cases.is_none() => Some(Target::Make(t)),
            What::Value(Type::Func(ps, r)) => Some(Target::Known(ps, *r)),
            _ => None,
        }
    }

    /// The call that `at` is directly inside, reading out of lists.
    pub fn calling(&self, at: usize) -> Option<Calling<'p>> {
        let mut at = at;
        loop {
            let (open, commas, from) = self.around(at);
            let open = open?;
            match self.code[open] {
                b'(' => {
                    let Some(target) = self.target(open) else {
                        at = open;
                        continue;
                    };
                    let piece = &self.code[from..at];
                    let mut used = Vec::new();
                    let mut end = at;
                    // The names before this one: `city: "Laval", `.
                    while end > open {
                        let (_, _, from) = self.around(end);
                        used.extend(label(&self.code[from..end]));
                        end = from - 1;
                    }
                    return Some(Calling {
                        target,
                        at: commas,
                        named: label(piece),
                        starts: piece.iter().all(u8::is_ascii_whitespace),
                        used,
                    });
                }
                b'[' => at = open,
                _ => return None,
            }
        }
    }

    /// The type of the value a call waits for where the cursor is.
    fn waits_for(&self, c: &Calling) -> Option<Type> {
        let params: Vec<(Option<&str>, Option<Type>)> = match &c.target {
            Target::Func(f) => {
                let skip = f.has_self() as usize;
                let params = f.params.iter().skip(skip);
                let ty = |t| self.ty(&f.module, t);
                params.map(|p| (Some(&*p.name), ty(&p.ty))).collect()
            }
            Target::Known(ps, _) => ps.iter().map(|p| (None, Some(p.clone()))).collect(),
            Target::Make(t) | Target::Case(t, _) => {
                let fields = self.fields(&c.target).iter();
                let ty = |x| self.ty(&t.module, x);
                fields.map(|f| (Some(&*f.name), ty(&f.ty))).collect()
            }
        };
        let found = match &c.named {
            // After `city: "Laval"`, the others have their names too.
            None if !c.used.is_empty() => None,
            Some(name) => params.into_iter().find(|(n, _)| *n == Some(name)),
            None => params.into_iter().nth(c.at),
        };
        found?.1
    }

    /// The fields a type or a case is made with.
    pub fn fields(&self, t: &Target<'p>) -> &'p [crate::ast::FieldDecl] {
        match t {
            Target::Make(t) => &t.fields,
            Target::Case(t, c) => &t.cases.as_ref().expect("an enum")[*c].fields,
            _ => &[],
        }
    }

    /// A private field, whose value only the type's own file gives.
    pub fn closed(&self, t: &Target<'p>, f: &crate::ast::FieldDecl) -> bool {
        matches!(t, Target::Make(t) if f.private && t.module != self.module)
    }

    /// What's expected at `at`, where something starts to be written.
    pub fn wanted(&self, at: usize) -> Option<Wanted> {
        let (open, _, from) = self.around(at);
        let end = trimmed(&self.code, at);
        let piece = String::from_utf8_lossy(&self.code[from..end.max(from)]).into_owned();
        let piece = piece.trim_start();
        let value = |ty| {
            Some(Wanted {
                ty,
                pattern: false,
                from: at,
            })
        };

        // `order.status == `, `status ?? `: what's on the other side.
        for op in ["==", "!=", "??"] {
            if piece.ends_with(op) {
                let t = self.value(end - 2)?;
                return value(match t {
                    Type::Opt(x) => *x,
                    t => t,
                });
            }
        }
        // `cold ? Winter : `: what's expected of the whole.
        let choice = piece.split_once(" ? ").map(|(before, _)| before);
        let choice = choice.or(piece.strip_suffix(" ?"));

        match open.map(|o| self.code[o]) {
            Some(b'(') => {
                let named = label(piece.as_bytes()).is_some() && piece.ends_with(':');
                if !piece.is_empty() && !named && choice.is_none() {
                    return None;
                }
                let open = open?;
                if self.target(open).is_none() {
                    // Parentheses around a value.
                    return self.wanted(open);
                }
                value(self.waits_for(&self.calling(at)?)?)
            }
            Some(b'[') if piece.is_empty() || choice.is_some() => {
                let open = open?;
                if open > 0 && (is_name(self.code[open - 1]) || self.code[open - 1] == b')') {
                    return None; // `ages[`
                }
                match self.wanted(open)?.ty {
                    Type::List(x) => value(*x),
                    Type::Opt(x) => match *x {
                        Type::List(x) => value(*x),
                        _ => None,
                    },
                    _ => None,
                }
            }
            Some(b'[') => None,
            _ => {
                let start = choice.unwrap_or(piece);
                if start.starts_with("return") && (choice.is_some() || start == "return") {
                    let f = self.func?;
                    return value(self.ty(&f.module, f.ret.as_ref()?)?);
                }
                // `let status: Status = `, a field's default, `order.status = `.
                let set = start.strip_suffix('=').or_else(|| {
                    let (before, _) = start.rsplit_once(" = ")?;
                    choice.map(|_| before)
                });
                if let Some(before) = set {
                    if let Some((_, t)) = before.split_once(": ") {
                        return value(self.type_text(t)?);
                    }
                    let to = from + (self.code[from..end].len() - piece.len()) + before.len();
                    return value(self.value(to)?);
                }
                // The start of an arm of `match status {`.
                let open = open?;
                if !piece.is_empty() {
                    return None;
                }
                let head = trimmed(&self.code, open);
                let (start, steps) = chain(&self.code, head)?;
                let word = trimmed(&self.code, start);
                if !self.code[..word].ends_with(b"match") || word == start {
                    return None;
                }
                Some(Wanted {
                    ty: self.value_of(&steps)?,
                    pattern: true,
                    from: open,
                })
            }
        }
    }

    // ------------------------------------------------------------ what's offered

    /// The enum that's expected, if the program wrote it (a result's and an
    /// interface's are the compiler's own).
    fn enum_wanted(&self, w: &Wanted) -> Option<(usize, &'p TypeDecl)> {
        let ty = match &w.ty {
            Type::Opt(x) if !w.pattern => &**x,
            t => t,
        };
        let Type::Enum(eid) = ty else {
            return None;
        };
        let name = &self.l.checked.enums[*eid].name;
        types_written(self.l)
            .find(|t| t.interface.is_none() && check::qualify(&t.module, &t.name) == *name)
            .map(|t| (*eid, t))
    }

    /// The texts of the enum that's expected, each with the case it is; in a
    /// `match`, those no arm above has. `before`: the text up to the cursor.
    pub fn texts(&self, w: &Wanted, before: &str) -> Vec<(String, String)> {
        let Some((eid, t)) = self.enum_wanted(w) else {
            return Vec::new();
        };
        let texts = &self.l.checked.enums[eid].texts;
        let above = if w.pattern { &before[w.from..] } else { "" };
        texts
            .iter()
            .zip(t.cases.iter().flatten())
            .filter(|(text, _)| !above.contains(&crate::rows::literal(text)))
            .map(|(text, c)| (text.clone(), format!("{}.{}", t.name, case_text(c))))
            .collect()
    }

    /// The cases of the enum that's expected, as this file writes them.
    pub fn cases(&self, w: &Wanted) -> Vec<Case> {
        let Some((eid, t)) = self.enum_wanted(w) else {
            return Vec::new();
        };
        let before = match w.pattern {
            true => Some(String::new()),
            false => self.written(t),
        };
        let texts = &self.l.checked.enums[eid].texts;
        let done = String::from_utf8_lossy(&self.code[w.from..]).into_owned();
        let mut words = done.split(|c: char| !(c.is_alphanumeric() || c == '_'));
        let words: std::collections::HashSet<&str> = words.by_ref().collect();
        let typing = self.typing_from();
        let typing = String::from_utf8_lossy(&self.code[typing..]).into_owned();
        t.cases
            .iter()
            .flatten()
            .enumerate()
            .filter(|(_, c)| !w.pattern || c.name == typing || !words.contains(&*c.name))
            .filter_map(|(i, c)| {
                // The text people know, `"pt-BR"`, instead of `inflect.PtBR`;
                // a case with no text of its own (`Small`) by its name.
                let text = texts.get(i).filter(|text| match &before {
                    Some(b) => !b.is_empty() && **text != c.name,
                    None => true,
                });
                if before.is_none() && text.is_none() {
                    return None;
                }
                Some(Case {
                    before: before.clone().unwrap_or_default(),
                    name: c.name.clone(),
                    text: text.map(|text| crate::rows::literal(text)),
                    detail: format!("{}.{}", t.name, case_text(c)),
                })
            })
            .collect()
    }

    /// What this file writes before the cases of `t`: nothing, or `shop.`.
    fn written(&self, t: &TypeDecl) -> Option<String> {
        let its = |home: &str| match self.of_module(home, &t.name) {
            Some(What::Type(x)) => x.module == t.module,
            _ => false,
        };
        // Its own, or one it exports.
        if its(&self.module) {
            return Some(String::new());
        }
        if t.private {
            return None;
        }
        let listed = self.l.prog.named.get(&self.module).into_iter().flatten();
        let listed = listed.map(|(_, m, _)| (m.as_str(), self.real(&self.module, m)));
        let from = self.imports().chain(listed).find(|(_, real)| its(real));
        from.map(|(m, _)| format!("{m}."))
    }
}

/// Where the case called `name` is in `t`.
fn case_named(t: &TypeDecl, name: &str) -> Option<usize> {
    let cases = t.cases.as_ref().filter(|_| t.interface.is_none())?;
    cases.iter().position(|c| c.name == name)
}

/// `city` in `city: "Laval"`: the name before a value.
fn label(piece: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(piece).into_owned();
    let text = text.trim_start();
    let end = text.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    (end > 0 && text[end..].starts_with(':')).then(|| text[..end].to_string())
}

/// The parameters and the answer of a method of the language's own types.
fn built_in(t: &Type, name: &str) -> Option<(Vec<Type>, Type)> {
    if let Some(m) = check::builtin_table(t).iter().find(|m| m.name == name) {
        return Some((m.params.iter().map(|p| p.ty()).collect(), m.ret.ty()));
    }
    let opt = |x: &Type| Type::Opt(Box::new(x.clone()));
    let (int, unit) = (Type::Int, Type::Unit);
    let takes = |xs: &[&Type], gives: Type| {
        Type::Func(xs.iter().map(|x| (*x).clone()).collect(), Box::new(gives))
    };
    Some(match (t, name) {
        (Type::Str | Type::Bytes | Type::List(_) | Type::Map(..), "len") => (vec![], int),
        (Type::List(x), "push") => (vec![(**x).clone()], unit),
        (Type::List(x), "contains") => (vec![(**x).clone()], Type::Bool),
        (Type::List(x), "find") => (vec![(**x).clone()], opt(&int)),
        (Type::List(_), "append") => (vec![t.clone()], unit),
        (Type::List(x), "insert") => (vec![int, (**x).clone()], unit),
        (Type::List(x), "first" | "last" | "pop") => (vec![], opt(x)),
        (Type::List(_), "slice") => (vec![int.clone(), int], t.clone()),
        (Type::List(_), "join") => (vec![Type::Str], Type::Str),
        // What their closures take. (What `map` gives depends on it.)
        (Type::List(x), "filter") => (vec![takes(&[x], Type::Bool)], t.clone()),
        (Type::List(x), "map") => (vec![takes(&[x], Type::Never)], unit),
        (Type::List(x), "sort_by") => (vec![takes(&[x], Type::Never)], unit),
        (Type::List(x), "sort_with") => (vec![takes(&[x, x], Type::Bool)], unit),
        (Type::Map(k, _), "has" | "remove") => (vec![(**k).clone()], Type::Bool),
        (Type::Map(k, _), "keys") => (vec![], Type::List(k.clone())),
        (Type::Map(_, v), "values") => (vec![], Type::List(v.clone())),
        (Type::Chan(x), "send") => (vec![(**x).clone()], unit),
        (Type::Chan(x), "send_within") => (vec![(**x).clone(), int], Type::Bool),
        (Type::Chan(x), "receive") => (vec![], opt(x)),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(text: &str) -> Option<String> {
        code_before(text).map(|c| String::from_utf8(c).unwrap())
    }

    #[test]
    fn texts_and_comments_are_blanked() {
        for (text, want) in [
            ("a(\")\", ", Some("a(\"_\", ")),
            ("a(')', \"\"\"(\"\"\", ", Some("a(\"_\", \"_____\", ")),
            // Not blanked: the text the cursor's code is in.
            ("\"é ( {ages.", Some("\"é ( {ages.")),
            (
                "\"{f(\"(\")} \\\" {x}\" + b",
                Some("\"_______________\" + b"),
            ),
            ("x // (\n+ y /* ( */ ", Some("x     \n+ y         ")),
            // The cursor is in a text, or a comment.
            ("print(\"ab", None),
            ("print(\"\"\"ab\n", None),
            ("a // b", None),
            ("a /* b", None),
            // Over several lines, finished and not.
            ("a(\"b\n  (c\", ", Some("a(\"______\", ")),
            ("a('b\n  (c', ", Some("a(\"______\", ")),
            ("db.query(\"\n  select ", None),
            // A text nobody finished ends with its line.
            ("a(\"b\nc.", Some("a(  \nc.")),
            ("\"{ {1: 2} }\".", Some("\"__________\".")),
        ] {
            assert_eq!(code(text).as_deref(), want, "{text}");
        }
    }

    /// The end of a long text was looked for again at each of its lines.
    #[test]
    fn a_text_of_many_lines_is_read_once() {
        let text = format!(
            "let page = \"{}\"\npage.",
            "one line of it\n".repeat(100_000)
        );
        let start = std::time::Instant::now();
        assert!(code_before(&text).unwrap().ends_with(b"\npage."));
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    }

    #[test]
    fn chains_are_read_backwards() {
        let name = |n: &str| Step::Name(n.into());
        for (text, start, want) in [
            ("x + a.b", 4, vec![name("a"), name("b")]),
            (
                "http\n  .routes()\n  .get(\"_\", f(1))",
                0,
                vec![
                    name("http"),
                    name("routes"),
                    Step::Call,
                    name("get"),
                    Step::Call,
                ],
            ),
            (
                "= m[k]?.x",
                2,
                vec![name("m"), Step::Index, Step::Try, name("x")],
            ),
            ("\"__\".len", 0, vec![Step::Text, name("len")]),
            ("0..12", 3, vec![Step::Number]),
            ("(a + b).c", 0, vec![Step::Group(1, 6), name("c")]),
            ("[1, 2]", 0, vec![Step::List(1, 5)]),
            ("= [a, b].len", 2, vec![Step::List(3, 7), name("len")]),
        ] {
            assert_eq!(
                chain(text.as_bytes(), text.len()),
                Some((start, want)),
                "{text}"
            );
        }
        for text in ["", "a +", "]", "1, 2]", ")", "a)"] {
            assert_eq!(chain(text.as_bytes(), text.len()), None, "{text}");
        }
    }

    #[test]
    fn names_before_values() {
        assert_eq!(label(b" city: \"x\"").as_deref(), Some("city"));
        assert_eq!(label(b"a ? b : c"), None);
        assert_eq!(label(b": x"), None);
        assert_eq!(label(b"city"), None);
    }
}
