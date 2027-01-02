//! An interpreter for checked BinX programs: the playground runs programs
//! with it in the browser (WebAssembly), where native code can't run.
//!
//! The checked AST is compiled to a small stack bytecode, run by a VM with
//! explicit frames, so a process can stop at any instruction and resume
//! later. That gives the same model as the native runtime: lightweight
//! processes, channels, time slicing (a process that runs for a whole slice
//! yields), crash isolation and deadlock detection. It must behave exactly
//! like the native compiler; `binx interp` runs the examples through it.
//!
//! Values: Int, Bool, String, lists and your own types are immutable values
//! shared by reference count and copied when written (`Rc::make_mut`), as
//! the native runtime does. `some(x)` is `x` itself and `none` is `V::None`
//! (an optional never holds an optional). The standard library's C parts
//! (`extern fn`) don't exist here: `time` is provided by the VM, `http`'s
//! parsing helpers are ported in src/interp_http.rs (so `http.respond_to`
//! works), and `net`, which needs sockets, stops the program with a clear
//! message.

use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

use crate::ast::*;
use crate::check::{
    self, Callee, Checked, Type, BYTES_METHODS, DEC_METHODS, FLOAT_METHODS, INT_METHODS,
    STR_METHODS,
};
use crate::decimal::{Dec, DivError};
use crate::diag::SourceMap;

/// A size that the program was asked for, before the memory is: as
/// `bx_size_fits` in runtime/runtime.c. Without it the whole interpreter
/// ended, where a built program loses the one process.
fn fits(bytes: i64, what: &str) -> Result<(), String> {
    if bytes < 1 << 26 {
        return Ok(());
    }
    #[cfg(target_family = "wasm")]
    let has = Some(1u64 << 30); // the page's own memory is small
    #[cfg(not(target_family = "wasm"))]
    let has = crate::memory::machine();
    match has {
        Some(has) if bytes as u64 > has => Err(format!(
            "{what} would take {} MB, more than all the memory of this computer ({} MB)",
            bytes >> 20,
            has >> 20
        )),
        _ => Ok(()),
    }
}

#[derive(Clone, Debug)]
pub enum V {
    Unit,
    None,
    Int(i64),
    Float(f64),
    Dec(Dec),
    Bool(bool),
    Str(Rc<str>),
    Bytes(Rc<[u8]>),
    List(Rc<Items>),
    Map(Rc<MapV>),
    Struct(Rc<Items>),
    Chan(usize),
    Func(u32),
}

/// A list's items, or the fields of a struct.
#[derive(Clone, Debug)]
pub struct Items(Vec<V>);

pub fn shared(v: Vec<V>) -> Rc<Items> {
    Rc::new(Items(v))
}

impl std::ops::Deref for Items {
    type Target = Vec<V>;
    fn deref(&self) -> &Vec<V> {
        &self.0
    }
}

impl std::ops::DerefMut for Items {
    fn deref_mut(&mut self) -> &mut Vec<V> {
        &mut self.0
    }
}

/// Frees what a list, a struct or a map held. Values can be linked without
/// end (`next: Node?`), and Rust frees one inside the other: past `NEST`
/// levels, what's left waits in a list until the first call is back.
fn free(held: Vec<V>) {
    const NEST: u32 = 200;
    thread_local! {
        static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        static LATER: std::cell::RefCell<Vec<Vec<V>>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let nested = |v: &V| matches!(v, V::List(_) | V::Struct(_) | V::Map(_));
    if !held.iter().any(nested) {
        return;
    }
    let depth = DEPTH.get();
    if depth == NEST {
        LATER.with_borrow_mut(|l| l.push(held));
        return;
    }
    DEPTH.set(depth + 1);
    drop(held);
    if depth == 0 {
        while let Some(more) = LATER.with_borrow_mut(|l| l.pop()) {
            drop(more);
        }
    }
    DEPTH.set(depth);
}

impl Drop for Items {
    fn drop(&mut self) {
        free(std::mem::take(&mut self.0));
    }
}

impl Drop for MapV {
    fn drop(&mut self) {
        free(self.pairs.drain(..).map(|(_, v)| v).collect());
    }
}

/// A Map key: an Int or a String.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MKey {
    I(i64),
    S(Rc<str>),
}

impl MKey {
    pub fn of(v: &V) -> MKey {
        match v {
            V::Int(n) => MKey::I(*n),
            V::Str(s) => MKey::S(s.clone()),
            _ => unreachable!("checked: Map keys are Int or String"),
        }
    }
    pub fn value(&self) -> V {
        match self {
            MKey::I(n) => V::Int(*n),
            MKey::S(s) => V::Str(s.clone()),
        }
    }
}

/// A Map: pairs in insertion order, and where each key is (as runtime/map.c).
#[derive(Clone, Debug, Default)]
pub struct MapV {
    pairs: Vec<(MKey, V)>,
    at: HashMap<MKey, usize>,
}

impl MapV {
    fn get(&self, k: &MKey) -> Option<&V> {
        self.at.get(k).map(|&i| &self.pairs[i].1)
    }
    /// The value cell of `k`, added (as Unit) when missing.
    fn slot(&mut self, k: MKey) -> &mut V {
        let i = match self.at.get(&k) {
            Some(&i) => i,
            None => {
                self.pairs.push((k.clone(), V::Unit));
                self.at.insert(k, self.pairs.len() - 1);
                self.pairs.len() - 1
            }
        };
        &mut self.pairs[i].1
    }
    fn remove(&mut self, k: &MKey) -> bool {
        let Some(i) = self.at.remove(k) else {
            return false;
        };
        self.pairs.remove(i);
        for (j, (key, _)) in self.pairs.iter().enumerate().skip(i) {
            self.at.insert(key.clone(), j);
        }
        true
    }
}

#[derive(Clone, Copy)]
enum PStep {
    Field(u32),
    /// The index is on the stack; `u32` is the source position for errors.
    Index(u32),
}

#[derive(Clone)]
enum Op {
    /// `List.filled(count, value)`: pops the value, then the count.
    Filled,
    /// The Int on top goes into a List[Byte]: it must be 0 to 255.
    IsByte(u32),
    /// `String.from_bytes(list)`.
    FromBytes,
    BytesFromList,
    /// `xs.join(sep)`.
    Join,
    Push(V),
    Load(u32),
    Store(u32),
    Pop,
    Bin(BinOp, u32),
    Neg(u32),
    /// With overflow checks off (`@unchecked(overflow)`), as compiled code
    /// does: Int `/` of the smallest Int by -1 wraps, shifts take their
    /// count modulo 64, and `-` wraps. Division by zero still stops.
    BinWrap(BinOp, u32),
    NegWrap,
    Not,
    BitNot,
    Jmp(u32),
    /// Pops a Bool; jumps if false.
    Jz(u32),
    /// `and`: if the top is false, jump keeping it; else pop it.
    JzKeep(u32),
    /// `or`: if the top is true, jump keeping it; else pop it.
    JnzKeep(u32),
    /// `??`: if the top is a value, jump keeping it; else pop it.
    JSome(u32),
    /// `?:`: if the top is non-empty text, List or Map, jump keeping it;
    /// else pop it.
    JNotEmpty(u32),
    /// `?` and `??` on a result: if the top is an `ok`, replace it with its
    /// value (Unit for `!`) and jump; an `err` stays on top.
    JOk(u32),
    IsNone,
    Call(u32, u32),
    CallInd(u32),
    Ret,
    Print(u32),
    /// `dump`/`dd`: index into `Program::dumps`; its values are on the stack.
    Dump(u32),
    /// The value on the stack as `dump` writes it (`assert_eq`'s message).
    DumpText(u32),
    /// `panic(message)`: the message is on the stack; the operand is where.
    Panic(u32),
    /// `fn main() -> !` failed: `error: message` and exit with the code.
    MainFailed,
    /// Takes the `self` that a `var fn` with an answer changed.
    Changed,
    Interp(u32),
    Len,
    /// A String method, and where its first argument starts (for `byte`'s error).
    StrM(u8, u32),
    /// A `BYTES_METHODS` method; the position is the first argument's.
    BytesM(u8, u32),
    IntM(u8),
    FloatM(u8),
    /// A Decimal method, and where it is (for an overflow).
    DecM(u8, u32),
    MkList(u32),
    /// Pops n keys and values (key, value, key, value, ...).
    MkMap(u32),
    MapHas,
    MapKeys,
    MapValues,
    RemovePath(u32, Rc<[PStep]>),
    /// A list tool that reads, and one that changes the list at a place
    /// (`check::LIST_TOOLS`).
    ListRead(u8),
    ListEdit(u8, u32, Rc<[PStep]>),
    MkStruct(Rc<[u32]>),
    Field(u32),
    Index(u32),
    StorePath(u32, Rc<[PStep]>),
    /// Lets go of a variable, or a field of one, whose value was just loaded
    /// for a call that replaces it (check.rs's `handed_over`), or for the
    /// last time (moves.rs).
    Give(u32),
    GivePath(u32, Rc<[PStep]>),
    /// An entry of a Map or a list, which is empty until it's put back
    /// (takes.rs). Its indexes are on the stack.
    TakePath(u32, Rc<[PStep]>),
    PushPath(u32, Rc<[PStep]>),
    IncLocal(u32),
    ChanNew,
    ChanNewMax,
    /// `channel_named(name)`: the item type's id.
    ChanNamed(i64),
    Send,
    Recv,
    /// `ch.send_within(x, ms)`: the channel, the message and the limit are on
    /// the stack.
    SendWithin,
    /// `ch.receive_within(ms)`: the channel and the limit are on the stack.
    RecvWithin,
    /// `select`: so many channels on the stack, and a time limit after them or
    /// not. Then what was received.
    Select(u8, bool),
    SelectGot,
    /// `.value()` on what it answered: the message, or none.
    ReceivedValue,
    Close,
    /// A function, its number of arguments, and whether the Process is kept.
    Spawn(u32, u32, bool),
    SpawnInd(u32),
    /// To JSON text; true: with `#[Sensitive]` fields as they are.
    JsonEnc(Rc<Type>, bool),
    /// The type to read, and which fields (type, position) the values
    /// pushed after the text are the defaults of.
    JsonDec(Rc<(Type, Vec<(usize, usize)>, bool)>),
}

enum Native {
    Sleep,
    NowMs,
    NowNs,
    /// time.now(): the wall clock in ns.
    WallNs,
    /// time.zone(): no time zone files here.
    NoZoneFiles,
    /// `time.parse` step by step: the runtime's short way isn't here.
    TimeRead,
    /// A Time as text: `iso()`, `format(layout)`.
    TimeIso,
    TimeFormat,
    /// An `extern fn` of std/http.bx, done in Rust (src/interp_http.rs).
    Http(String),
    /// An `extern fn` of std/math.bx.
    Math(String),
    /// An `extern fn` of std/shared.bx (src/interp_table.rs).
    Table(String),
    /// An `extern fn` of std/process.bx.
    Proc(String),
    /// An `extern fn` of this module: not available here.
    Unavailable(String),
}

struct FnCode {
    name: String,
    /// It returns a result: run by `spawn`, a failure it returns that
    /// nothing handled crashes its process (as runtime/sched.c does).
    fails: bool,
    /// A `var fn` with an answer: it leaves its changed `self` too.
    answers: bool,
    nlocals: u32,
    code: Vec<Op>,
    native: Option<Native>,
}

// ---------------------------------------------------------------- compiler

struct Loop {
    breaks: Vec<usize>,
    continues: Vec<usize>,
    /// `Comp::held` where the loop is.
    held: usize,
}

struct Comp<'a> {
    chk: &'a Checked,
    sm: &'a SourceMap,
    dumps: &'a mut Vec<DumpSite>,
    syms: &'a HashMap<String, u32>,
    code: Vec<Op>,
    scopes: Vec<HashMap<String, u32>>,
    nlocals: u32,
    loops: Vec<Loop>,
    /// Values on the stack that a value being computed waits with: `break`
    /// and `continue` in `total += match p { ... }` drop them. (Leaving a
    /// larger calculation is an error: calc.rs.)
    held: usize,
    /// For the call with this id: what to let go of just before it.
    giving: Option<(usize, Op)>,
    /// The variables that are moved out where they're read (moves.rs).
    given: HashSet<usize>,
    /// The entries that are taken out, as they're put back (takes.rs).
    taken: HashSet<usize>,
    /// In a `-> !` function: the `ok` case for finishing without a result.
    unit_ok: Option<usize>,
    /// `@unchecked(overflow)`: Int `+ - *` wrap around, as compiled code
    /// does (bounds checks stay: the interpreter never reads outside).
    wrap: bool,
}

impl<'a> Comp<'a> {
    fn emit(&mut self, op: Op) -> usize {
        self.code.push(op);
        self.code.len() - 1
    }
    fn here(&self) -> u32 {
        self.code.len() as u32
    }
    fn patch(&mut self, at: usize) {
        let t = self.here();
        match &mut self.code[at] {
            Op::Jmp(x)
            | Op::Jz(x)
            | Op::JzKeep(x)
            | Op::JnzKeep(x)
            | Op::JSome(x)
            | Op::JNotEmpty(x)
            | Op::JOk(x) => *x = t,
            _ => unreachable!(),
        }
    }
    fn new_local(&mut self, name: &str) -> u32 {
        let s = self.nlocals;
        self.nlocals += 1;
        self.scopes.last_mut().unwrap().insert(name.to_string(), s);
        s
    }
    fn hidden(&mut self) -> u32 {
        self.nlocals += 1;
        self.nlocals - 1
    }
    fn slot(&self, name: &str) -> u32 {
        for s in self.scopes.iter().rev() {
            if let Some(&x) = s.get(name) {
                return x;
            }
        }
        panic!("interp: unknown variable `{name}` (the checker accepted it)")
    }
    fn ty(&self, e: &Expr) -> &Type {
        &self.chk.types[e.id]
    }
    fn func(&self, sym: &str) -> u32 {
        self.syms[sym]
    }

    /// A block; pushes its value (the last expression's, else Unit).
    fn block(&mut self, b: &Block) {
        self.scopes.push(HashMap::new());
        let mut pushed = false;
        for (i, s) in b.iter().enumerate() {
            let last = i + 1 == b.len();
            match &s.kind {
                StmtKind::Expr(e) if last => {
                    self.expr(e);
                    pushed = true;
                }
                _ => self.stmt(s),
            }
        }
        if !pushed {
            self.emit(Op::Push(V::Unit));
        }
        self.scopes.pop();
    }

    /// Before leaving the loop's body from inside a value.
    fn drop_held(&mut self) {
        for _ in self.loops.last().unwrap().held..self.held {
            self.emit(Op::Pop);
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match &s.kind {
            StmtKind::Let { name, value, .. } => {
                // What a `var fn` with an answer changes is let go of for the
                // call; the next line puts it back.
                let on = match &value.kind {
                    _ if !name.starts_with(crate::check::ANSWER) => None,
                    ExprKind::Method { recv, .. } => Some(&**recv),
                    ExprKind::Call { args, .. } => args.first().map(|a| &a.value),
                    _ => None,
                };
                if let Some(on) = on {
                    let p = as_place(on).expect("checked: a place");
                    let root = self.slot(p.root);
                    let op = match p.steps.is_empty() {
                        true => Op::Give(root),
                        false => Op::GivePath(root, self.place_steps(&p)),
                    };
                    self.giving =
                        crate::check::handed_over(self.chk, on, value).map(|_| (value.id, op));
                }
                self.expr(value);
                let slot = self.new_local(name);
                self.emit(Op::Store(slot));
            }
            StmtKind::Assign { target, value } => {
                let p = as_place(target).expect("checked: assignment target is a place");
                let root = self.slot(p.root);
                if p.steps.is_empty() {
                    self.giving = crate::check::handed_over(self.chk, target, value)
                        .map(|_| (value.id, Op::Give(root)));
                    self.expr(value);
                    self.emit(Op::Store(root));
                } else {
                    let steps = self.place_steps(&p);
                    let indexes = p.steps.iter().filter(|s| matches!(s, Step::Index { .. }));
                    let n = indexes.count();
                    self.held += n;
                    self.giving = crate::check::handed_over(self.chk, target, value)
                        .map(|_| (value.id, Op::GivePath(root, steps.clone())));
                    self.expr(value);
                    self.held -= n;
                    self.emit(Op::StorePath(root, steps));
                }
            }
            StmtKind::While { cond, body } => {
                let top = self.here();
                self.expr(cond);
                let jz = self.emit(Op::Jz(0));
                self.loops.push(Loop {
                    breaks: vec![],
                    continues: vec![],
                    held: self.held,
                });
                self.block(body);
                self.emit(Op::Pop);
                let l = self.loops.pop().unwrap();
                for c in l.continues {
                    self.code[c] = Op::Jmp(top);
                }
                self.emit(Op::Jmp(top));
                self.patch(jz);
                for b in l.breaks {
                    self.patch(b);
                }
            }
            StmtKind::For {
                var,
                iter: ForIter::List(e),
                body,
                ..
            } if matches!(self.ty(e), Type::Chan(_)) => {
                // `for x in channel`: receive until it is closed and empty.
                let ch = self.hidden();
                let tmp = self.hidden();
                self.expr(e);
                self.emit(Op::Store(ch));
                let top = self.here();
                self.emit(Op::Load(ch));
                self.emit(Op::Recv);
                self.emit(Op::Store(tmp));
                self.emit(Op::Load(tmp));
                self.emit(Op::IsNone);
                self.emit(Op::Not);
                let jz = self.emit(Op::Jz(0));
                self.scopes.push(HashMap::new());
                let v = self.new_local(var);
                self.emit(Op::Load(tmp));
                self.emit(Op::Store(v));
                self.loops.push(Loop {
                    breaks: vec![],
                    continues: vec![],
                    held: self.held,
                });
                self.block(body);
                self.emit(Op::Pop);
                self.scopes.pop();
                let l = self.loops.pop().unwrap();
                for c in l.continues {
                    self.code[c] = Op::Jmp(top);
                }
                self.emit(Op::Jmp(top));
                self.patch(jz);
                for b in l.breaks {
                    self.patch(b);
                }
            }
            StmtKind::For {
                var, iter, body, ..
            } => {
                let counter = self.hidden();
                let (list, end) = match iter {
                    ForIter::Range(a, b) => {
                        self.expr(a);
                        self.emit(Op::Store(counter));
                        let end = self.hidden();
                        self.expr(b);
                        self.emit(Op::Store(end));
                        (None, end)
                    }
                    ForIter::List(e) => {
                        let list = self.hidden();
                        self.expr(e);
                        self.emit(Op::Store(list));
                        self.emit(Op::Push(V::Int(0)));
                        self.emit(Op::Store(counter));
                        (Some(list), 0)
                    }
                };
                let top = self.here();
                self.emit(Op::Load(counter));
                match list {
                    Some(l) => {
                        self.emit(Op::Load(l));
                        self.emit(Op::Len);
                    }
                    None => {
                        self.emit(Op::Load(end));
                    }
                }
                self.emit(Op::Bin(BinOp::Lt, 0));
                let jz = self.emit(Op::Jz(0));
                self.scopes.push(HashMap::new());
                let v = self.new_local(var);
                match list {
                    Some(l) => {
                        self.emit(Op::Load(l));
                        self.emit(Op::Load(counter));
                        self.emit(Op::Index(0));
                    }
                    None => {
                        self.emit(Op::Load(counter));
                    }
                }
                self.emit(Op::Store(v));
                self.loops.push(Loop {
                    breaks: vec![],
                    continues: vec![],
                    held: self.held,
                });
                self.block(body);
                self.emit(Op::Pop);
                self.scopes.pop();
                let l = self.loops.pop().unwrap();
                let cont = self.here();
                for c in l.continues {
                    self.code[c] = Op::Jmp(cont);
                }
                self.emit(Op::IncLocal(counter));
                self.emit(Op::Jmp(top));
                self.patch(jz);
                for b in l.breaks {
                    self.patch(b);
                }
            }
            StmtKind::Break => {
                self.drop_held();
                let j = self.emit(Op::Jmp(0));
                self.loops.last_mut().unwrap().breaks.push(j);
            }
            StmtKind::Continue => {
                self.drop_held();
                let j = self.emit(Op::Jmp(0));
                self.loops.last_mut().unwrap().continues.push(j);
            }
            StmtKind::Spawn(call) => self.spawn_call(call, false),
            StmtKind::Return(e) => {
                match e {
                    Some(e) => self.expr(e),
                    None => {
                        self.emit(Op::Push(V::Unit));
                        if let Some(ok) = self.unit_ok {
                            self.wrap_in(ok);
                        }
                    }
                }
                self.emit(Op::Ret);
            }
            StmtKind::Expr(e) => {
                self.expr(e);
                self.emit(Op::Pop);
            }
        }
    }

    /// Pushes the index of every `[index]` step, and returns the steps.
    /// Before the call `e`: lets go of what its result replaces.
    fn give(&mut self, e: &Expr) {
        if self.giving.as_ref().is_some_and(|(id, _)| *id == e.id) {
            let (_, op) = self.giving.take().unwrap();
            self.emit(op);
        }
    }

    fn place_steps(&mut self, p: &Place) -> Rc<[PStep]> {
        let mut steps = Vec::new();
        for s in &p.steps {
            match s {
                Step::Field { base_id, name } => {
                    let Type::Struct(sid) = &self.chk.types[*base_id] else {
                        panic!("interp: field of a non-struct")
                    };
                    let fi = self.chk.structs[*sid]
                        .fields
                        .iter()
                        .position(|(n, _)| n == name)
                        .unwrap();
                    steps.push(PStep::Field(fi as u32));
                }
                Step::Index { index, .. } => {
                    self.expr(index);
                    steps.push(PStep::Index(index.span.start as u32));
                }
            }
        }
        steps.into()
    }

    /// `spawn f(args)`; `handle`: used as a value, giving its Process.
    fn spawn_call(&mut self, call: &Expr, handle: bool) {
        match (&call.kind, self.chk.callees[call.id].as_ref()) {
            (ExprKind::Call { args, .. }, Some(Callee::Func { sym, .. })) => {
                let f = self.func(sym);
                self.args(args);
                self.emit(Op::Spawn(f, args.len() as u32, handle));
            }
            (ExprKind::Method { recv, args, .. }, Some(Callee::Func { sym, ufcs, .. })) => {
                let f = self.func(sym);
                if *ufcs {
                    self.expr(recv);
                }
                self.args(args);
                self.emit(Op::Spawn(f, (args.len() + *ufcs as usize) as u32, handle));
            }
            (ExprKind::Call { name, args, .. }, Some(Callee::Indirect)) => {
                self.args(args);
                let s = self.slot(name);
                self.emit(Op::Load(s));
                self.emit(Op::SpawnInd(args.len() as u32));
            }
            _ => panic!("interp: spawn of something other than a function call"),
        }
    }

    fn args(&mut self, args: &[Arg]) {
        for a in args {
            self.expr(&a.value);
            if let Some(t) = &self.chk.json[a.value.id] {
                let reveal = self.chk.json_reveal.contains(&a.value.id);
                self.emit(Op::JsonEnc(Rc::new(t.clone()), reveal));
            }
        }
    }

    fn expr(&mut self, e: &Expr) {
        self.expr_inner(e);
        if self.chk.to_byte[e.id] {
            self.emit(Op::IsByte(e.span.start as u32));
        }
        if let Some(sid) = self.chk.okwrap[e.id] {
            self.wrap_in(sid);
        }
    }

    /// The value on top becomes the only field of a new struct `sid` (an
    /// `ok` case, an `Error`, or an `err` case); none for `ok` of `!`.
    fn wrap_in(&mut self, sid: usize) {
        let st = &self.chk.structs[sid];
        match (st.case_of, st.fields.is_empty()) {
            (Some((_, tag)), true) => {
                self.emit(Op::Pop);
                self.emit(Op::Push(V::Int(tag as i64)));
                self.emit(Op::MkStruct([0u32][..].into()));
            }
            (Some((_, tag)), false) => {
                self.emit(Op::Push(V::Int(tag as i64)));
                self.emit(Op::MkStruct([1u32, 0][..].into()));
            }
            (None, _) => {
                self.emit(Op::MkStruct([0u32][..].into()));
            }
        }
    }

    fn expr_inner(&mut self, e: &Expr) {
        match &e.kind {
            // The captured values (a struct whose first field is the code).
            ExprKind::AsFunc(inner, _) => self.expr(inner),
            // A closure's code: the function itself.
            ExprKind::CodeAddr(_) => {
                let sym = self.chk.fnrefs[e.id].clone().expect("checked: a function");
                let f = self.func(&sym);
                self.emit(Op::Push(V::Func(f)));
            }
            ExprKind::Closure { .. } => unreachable!("closures::lower makes closures functions"),
            ExprKind::Int(n) => {
                self.emit(Op::Push(V::Int(*n)));
            }
            ExprKind::Float(bits) => {
                self.emit(Op::Push(V::Float(f64::from_bits(*bits))));
            }
            ExprKind::BigInt => unreachable!("checked: became a Decimal"),
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    self.expr(k);
                    self.expr(v);
                }
                self.emit(Op::MkMap(entries.len() as u32));
            }
            ExprKind::Decimal(d) => {
                self.emit(Op::Push(V::Dec(*d)));
            }
            ExprKind::Bool(b) => {
                self.emit(Op::Push(V::Bool(*b)));
            }
            ExprKind::Str(s) => {
                self.emit(Op::Push(V::Str(s.as_str().into())));
            }
            ExprKind::None => {
                self.emit(Op::Push(V::None));
            }
            ExprKind::Var(name) => match &self.chk.fnrefs[e.id] {
                Some(sym) => {
                    let f = self.func(sym);
                    self.emit(Op::Push(V::Func(f)));
                }
                None => {
                    let s = self.slot(name);
                    self.emit(Op::Load(s));
                    if self.given.contains(&e.id) {
                        self.emit(Op::Give(s));
                    }
                }
            },
            ExprKind::Interp(parts) => {
                for p in parts {
                    match p {
                        InterpPart::Lit(s) => {
                            self.emit(Op::Push(V::Str(s.as_str().into())));
                        }
                        InterpPart::Expr(x) => {
                            self.expr(x);
                            let t = self.chk.types[x.id].clone();
                            if t.shown_whole() {
                                self.dumps.push(DumpSite {
                                    head: String::new(),
                                    items: vec![(String::new(), t)],
                                    stop: false,
                                });
                                self.emit(Op::DumpText(self.dumps.len() as u32 - 1));
                            }
                        }
                    }
                }
                self.emit(Op::Interp(parts.len() as u32));
            }
            ExprKind::List(items) => {
                for x in items {
                    self.expr(x);
                }
                self.emit(Op::MkList(items.len() as u32));
            }
            ExprKind::Unary(op, x) => {
                self.expr(x);
                match op {
                    UnOp::Neg if self.wrap && self.chk.types[x.id] == Type::Int => {
                        self.emit(Op::NegWrap)
                    }
                    UnOp::Neg => self.emit(Op::Neg(e.span.start as u32)),
                    UnOp::Not => self.emit(Op::Not),
                    UnOp::BitNot => self.emit(Op::BitNot),
                    // A case value holds its position in the enum first.
                    UnOp::Case => self.emit(Op::Field(0)),
                };
            }
            ExprKind::Binary(op, l, r) => {
                self.expr(l);
                match op {
                    BinOp::And | BinOp::Or => {
                        let j = self.emit(if *op == BinOp::And {
                            Op::JzKeep(0)
                        } else {
                            Op::JnzKeep(0)
                        });
                        self.expr(r);
                        self.patch(j);
                    }
                    _ => {
                        self.held += 1;
                        self.expr(r);
                        self.held -= 1;
                        let int = self.chk.types[l.id] == Type::Int;
                        let op = match op {
                            BinOp::Add if self.wrap && int => BinOp::WrapAdd,
                            BinOp::Sub if self.wrap && int => BinOp::WrapSub,
                            BinOp::Mul if self.wrap && int => BinOp::WrapMul,
                            BinOp::Div | BinOp::Shl | BinOp::Shr if self.wrap && int => {
                                self.emit(Op::BinWrap(*op, e.span.start as u32));
                                return;
                            }
                            other => *other,
                        };
                        self.emit(Op::Bin(op, e.span.start as u32));
                    }
                }
            }
            ExprKind::Coalesce(l, r) if !matches!(self.chk.types[l.id], Type::Opt(_)) => {
                // On a result: the `ok` value, or the default.
                self.expr(l);
                let j = self.emit(Op::JOk(0));
                self.emit(Op::Pop);
                self.expr(r);
                self.patch(j);
            }
            ExprKind::Elvis(l, r) => {
                self.expr(l);
                let j = self.emit(Op::JNotEmpty(0));
                self.expr(r);
                self.patch(j);
            }
            ExprKind::Coalesce(l, r) => {
                self.expr(l);
                let j = self.emit(Op::JSome(0));
                self.expr(r);
                self.patch(j);
            }
            ExprKind::Spawn(call) => self.spawn_call(call, true),
            ExprKind::Try(x) => {
                // The `ok` value, or return the `err` as it is.
                self.expr(x);
                let j = self.emit(Op::JOk(0));
                self.emit(Op::Ret);
                self.patch(j);
            }
            ExprKind::Call { name, args, .. } => {
                match self.chk.callees[e.id].clone().expect("checked call") {
                    Callee::Print => {
                        for a in args {
                            self.expr(&a.value);
                        }
                        self.emit(Op::Print(args.len() as u32));
                    }
                    Callee::Panic => {
                        self.expr(&args[0].value);
                        self.emit(Op::Panic(e.span.start as u32));
                    }
                    Callee::Changed => {
                        self.emit(Op::Changed);
                    }
                    Callee::MainFailed => {
                        self.expr(&args[0].value);
                        self.expr(&args[1].value);
                        self.emit(Op::MainFailed);
                    }
                    Callee::Reraise => {
                        self.expr(&args[0].value);
                        self.wrap_in(self.chk.err_sid);
                    }
                    Callee::MakeError { kind, fields, kept } => {
                        // Error { message, kind, fields }, inside the `err` case.
                        self.expr(&args[0].value);
                        let (_, tag) = self.chk.structs[kind].case_of.unwrap();
                        self.emit(Op::Push(V::Int(tag as i64)));
                        self.emit(Op::MkStruct([0u32][..].into()));
                        if fields {
                            self.expr(&args[1].value);
                        } else {
                            self.emit(Op::MkMap(0));
                        }
                        self.emit(Op::MkStruct([0u32, 1, 2][..].into()));
                        if !kept {
                            self.wrap_in(self.chk.err_sid);
                        }
                    }
                    Callee::Dump { stop } => {
                        for a in args {
                            self.expr(&a.value);
                        }
                        let what = if stop { "dd" } else { "dump" };
                        let site = DumpSite {
                            head: format!("{what} at {}", self.sm.location(e.span.start)),
                            items: args
                                .iter()
                                .map(|a| {
                                    let t = self.chk.types[a.value.id].clone();
                                    (self.sm.text(a.value.span).to_string(), t)
                                })
                                .collect(),
                            stop,
                        };
                        self.dumps.push(site);
                        self.emit(Op::Dump(self.dumps.len() as u32 - 1));
                    }
                    Callee::ChanNew(_) if args.is_empty() => {
                        self.emit(Op::ChanNew);
                    }
                    Callee::ChanNew(_) => {
                        self.expr(&args[0].value);
                        self.emit(Op::ChanNewMax);
                    }
                    Callee::ChanNamed(item) => {
                        self.expr(&args[0].value);
                        self.emit(Op::ChanNamed(crate::check::type_id(&item)));
                    }
                    Callee::Indirect => {
                        self.args(args);
                        let s = self.slot(name);
                        self.emit(Op::Load(s));
                        self.emit(Op::CallInd(args.len() as u32));
                    }
                    Callee::Ctor(sid) => self.construct(sid, args),
                    Callee::Func { sym, .. } => {
                        let f = self.func(&sym);
                        self.args(args);
                        self.give(e);
                        self.emit(Op::Call(f, args.len() as u32));
                    }
                    c => panic!("interp: unexpected callee {c:?} for a call"),
                }
            }
            ExprKind::Method { recv, args, .. } => {
                match self.chk.callees[e.id].clone().expect("checked method") {
                    Callee::Func { sym, ufcs, .. } => {
                        let f = self.func(&sym);
                        if ufcs {
                            self.expr(recv);
                        }
                        self.args(args);
                        self.give(e);
                        self.emit(Op::Call(f, (args.len() + ufcs as usize) as u32));
                    }
                    Callee::Ctor(sid) => self.construct(sid, args),
                    Callee::Len => {
                        self.expr(recv);
                        self.emit(Op::Len);
                    }
                    Callee::Push => {
                        let p = as_place(recv).expect("checked: push on a place");
                        let root = self.slot(p.root);
                        let steps = self.place_steps(&p);
                        self.expr(&args[0].value);
                        self.emit(Op::PushPath(root, steps));
                    }
                    Callee::MapRemove => {
                        let p = as_place(recv).expect("checked: remove on a place");
                        let root = self.slot(p.root);
                        let steps = self.place_steps(&p);
                        self.expr(&args[0].value);
                        self.emit(Op::RemovePath(root, steps));
                    }
                    Callee::ListTool(i) => {
                        let place = crate::check::LIST_TOOLS[i].edits.then(|| {
                            let p = as_place(recv).expect("checked: a place");
                            (self.slot(p.root), self.place_steps(&p))
                        });
                        if place.is_none() {
                            self.expr(recv);
                        }
                        for a in args {
                            self.expr(&a.value);
                        }
                        self.emit(match place {
                            Some((root, steps)) => Op::ListEdit(i as u8, root, steps),
                            None => Op::ListRead(i as u8),
                        });
                    }
                    Callee::MapHas => {
                        self.expr(recv);
                        self.expr(&args[0].value);
                        self.emit(Op::MapHas);
                    }
                    Callee::MapKeys | Callee::MapValues => {
                        self.expr(recv);
                        self.emit(if matches!(self.chk.callees[e.id], Some(Callee::MapKeys)) {
                            Op::MapKeys
                        } else {
                            Op::MapValues
                        });
                    }
                    Callee::StrMethod(i)
                    | Callee::BytesMethod(i)
                    | Callee::IntMethod(i)
                    | Callee::FloatMethod(i)
                    | Callee::DecMethod(i) => {
                        self.expr(recv);
                        for a in args {
                            self.expr(&a.value);
                        }
                        self.emit(match self.chk.callees[e.id] {
                            Some(Callee::IntMethod(_)) => Op::IntM(i as u8),
                            Some(Callee::FloatMethod(_)) => Op::FloatM(i as u8),
                            Some(Callee::DecMethod(_)) => Op::DecM(i as u8, e.span.start as u32),
                            Some(Callee::BytesMethod(_)) => Op::BytesM(
                                i as u8,
                                args.first().map_or(e.span.start, |a| a.value.span.start) as u32,
                            ),
                            _ => Op::StrM(
                                i as u8,
                                args.first().map_or(e.span.start, |a| a.value.span.start) as u32,
                            ),
                        });
                    }
                    Callee::ChanSend => {
                        self.expr(recv);
                        self.expr(&args[0].value);
                        self.emit(Op::Send);
                    }
                    Callee::ChanSendWithin => {
                        self.expr(recv);
                        self.expr(&args[0].value);
                        self.expr(&args[1].value);
                        self.emit(Op::SendWithin);
                    }
                    Callee::ChanRecv => {
                        self.expr(recv);
                        self.emit(Op::Recv);
                    }
                    Callee::ChanRecvWithin => {
                        self.expr(recv);
                        self.expr(&args[0].value);
                        self.emit(Op::RecvWithin);
                    }
                    Callee::Select(limited) => {
                        self.expr(recv);
                        for a in args {
                            self.expr(&a.value);
                        }
                        let count = 1 + args.len() - usize::from(limited);
                        self.emit(Op::Select(count as u8, limited));
                    }
                    Callee::SelectGot => {
                        self.emit(Op::SelectGot);
                    }
                    Callee::ReceivedValue => {
                        self.expr(recv);
                        self.emit(Op::ReceivedValue);
                    }
                    Callee::ChanClose => {
                        self.expr(recv);
                        self.emit(Op::Close);
                    }
                    Callee::ListJoin => {
                        self.expr(recv);
                        self.expr(&args[0].value);
                        self.emit(Op::Join);
                    }
                    Callee::StrFromBytes => {
                        self.expr(&args[0].value);
                        self.emit(Op::FromBytes);
                    }
                    Callee::BytesFromList => {
                        self.expr(&args[0].value);
                        self.emit(Op::BytesFromList);
                    }
                    Callee::ListFilled => {
                        self.expr(&args[0].value);
                        self.expr(&args[1].value);
                        self.emit(Op::Filled);
                    }
                    Callee::JsonDecode(defaults) => {
                        self.expr(&args[0].value);
                        for d in &defaults {
                            let f = self.func(&d.sym);
                            self.emit(Op::Call(f, 0));
                        }
                        let Type::Opt(inner) = self.ty(e).clone() else {
                            panic!("interp: json.decode type")
                        };
                        let places = defaults.iter().map(|d| (d.sid, d.field)).collect();
                        let strict = crate::check::is_strict(e);
                        self.emit(Op::JsonDec(Rc::new((*inner, places, strict))));
                    }
                    c => panic!("interp: unexpected callee {c:?} for a method"),
                }
            }
            ExprKind::Index { .. } | ExprKind::Field { .. } if self.taken.contains(&e.id) => {
                let p = as_place(e).expect("an entry is a place");
                let root = self.slot(p.root);
                let steps = self.place_steps(&p);
                self.emit(Op::TakePath(root, steps));
            }
            ExprKind::Field { base, name, .. } => match &self.chk.fnrefs[e.id] {
                Some(sym) => {
                    let f = self.func(sym);
                    self.emit(Op::Push(V::Func(f)));
                }
                None => {
                    let Type::Struct(sid) = self.ty(base).clone() else {
                        panic!("interp: field of a non-struct")
                    };
                    let fi = self.chk.structs[sid]
                        .fields
                        .iter()
                        .position(|(n, _)| n == name)
                        .unwrap();
                    self.expr(base);
                    self.emit(Op::Field(fi as u32));
                }
            },
            ExprKind::Index { base, index } => {
                self.expr(base);
                self.expr(index);
                self.emit(Op::Index(index.span.start as u32));
            }
            ExprKind::If { cond, then, els } => {
                self.expr(cond);
                let jz = self.emit(Op::Jz(0));
                self.block(then);
                let j = self.emit(Op::Jmp(0));
                self.patch(jz);
                match els {
                    Some(b) => self.block(b),
                    None => {
                        self.emit(Op::Push(V::Unit));
                    }
                }
                self.patch(j);
            }
            ExprKind::Catch { .. } => unreachable!("rewritten into a match after checking"),
            ExprKind::Match { scrut, arms } => {
                self.expr(scrut);
                let s = self.hidden();
                self.emit(Op::Store(s));
                let mut ends = Vec::new();
                for arm in arms {
                    self.scopes.push(HashMap::new());
                    let next = match &arm.pat {
                        Pattern::Wildcard => None,
                        Pattern::None => {
                            self.emit(Op::Load(s));
                            self.emit(Op::IsNone);
                            Some(self.emit(Op::Jz(0)))
                        }
                        Pattern::Some(name) => {
                            self.emit(Op::Load(s));
                            self.emit(Op::IsNone);
                            self.emit(Op::Not);
                            let j = self.emit(Op::Jz(0));
                            if name != "_" {
                                let v = self.new_local(name);
                                self.emit(Op::Load(s));
                                self.emit(Op::Store(v));
                                // The name has it now, alone: a change
                                // needn't copy.
                                self.emit(Op::Give(s));
                            }
                            Some(j)
                        }
                        Pattern::Int(n) => Some(self.test_eq(s, V::Int(*n))),
                        Pattern::Bool(b) => Some(self.test_eq(s, V::Bool(*b))),
                        Pattern::Str(t) => Some(self.test_eq(s, V::Str(t.as_str().into()))),
                        Pattern::Case(name, binds) => {
                            // A case value holds its position in the enum first.
                            let Type::Enum(eid) = self.ty(scrut).clone() else {
                                unreachable!()
                            };
                            let tag = self.chk.enums[eid]
                                .cases
                                .iter()
                                .position(|&c| self.chk.structs[c].name == *name)
                                .expect("checked case");
                            self.emit(Op::Load(s));
                            self.emit(Op::Field(0));
                            self.emit(Op::Push(V::Int(tag as i64)));
                            self.emit(Op::Bin(BinOp::Eq, 0));
                            let j = self.emit(Op::Jz(0));
                            for (i, b) in binds.iter().enumerate() {
                                if b != "_" {
                                    let v = self.new_local(b);
                                    self.emit(Op::Load(s));
                                    self.emit(Op::Field(i as u32 + 1));
                                    self.emit(Op::Store(v));
                                }
                            }
                            self.emit(Op::Give(s));
                            Some(j)
                        }
                    };
                    self.block(&arm.body);
                    self.scopes.pop();
                    ends.push(self.emit(Op::Jmp(0)));
                    if let Some(n) = next {
                        self.patch(n);
                    }
                }
                self.emit(Op::Push(V::Unit));
                for j in ends {
                    self.patch(j);
                }
            }
        }
    }

    fn test_eq(&mut self, s: u32, v: V) -> usize {
        self.emit(Op::Load(s));
        self.emit(Op::Push(v));
        self.emit(Op::Bin(BinOp::Eq, 0));
        self.emit(Op::Jz(0))
    }

    fn construct(&mut self, sid: usize, args: &[Arg]) {
        let fields = &self.chk.structs[sid].fields;
        // The case of an enum holds its position in the enum first.
        let case = self.chk.structs[sid].case_of;
        let skip = case.is_some() as u32;
        let mut perm: Vec<u32> = args
            .iter()
            .enumerate()
            .map(|(i, a)| {
                skip + match &a.name {
                    None => i as u32,
                    Some((n, _)) => fields.iter().position(|(f, _)| f == n).unwrap() as u32,
                }
            })
            .collect();
        if let Some((_, tag)) = case {
            self.emit(Op::Push(V::Int(tag as i64)));
            perm.insert(0, 0);
        }
        for a in args {
            self.expr(&a.value);
        }
        self.emit(Op::MkStruct(perm.into()));
    }
}

// ---------------------------------------------------------------- program

/// A `dump(...)` or `dd(...)` call: what it prints besides the values.
struct DumpSite {
    /// "dump at app.bx:12" or "dd at app.bx:12".
    head: String,
    /// Each argument as written, and its type.
    items: Vec<(String, Type)>,
    stop: bool,
}

pub struct Program {
    funcs: Vec<FnCode>,
    dumps: Vec<DumpSite>,
    structs: Structs,
    /// Per type, its `#[Sensitive]` fields (empty when none).
    hidden: Vec<Vec<bool>>,
    /// Each enum's cases, as indexes into `structs`.
    enums: Vec<Vec<usize>>,
    /// Which of them are interfaces: `dump` shows what's in one.
    interfaces: std::collections::HashSet<usize>,
    main: u32,
    /// For `(at file.bx:line)` in error messages.
    sm: SourceMap,
}

/// Compiles a checked program. `None` if it has no `fn main()`.
pub fn compile(prog: &crate::ast::Program, chk: &Checked, sm: SourceMap) -> Option<Program> {
    let mut prog = prog.clone();
    crate::consts::inline(&mut prog, chk);
    let mut syms = HashMap::new();
    for (i, f) in prog.funcs.iter().enumerate() {
        syms.insert(check::symbol(&f.module, &f.name, f.is_extern), i as u32);
    }
    let main = *syms.get(&check::symbol("", "main", false))?;
    let mut funcs = Vec::new();
    let mut dumps = Vec::new();
    for f in &prog.funcs {
        let native = if f.is_extern && f.module == "time" && f.name == "bx_time_wall_ns" {
            Some(Native::WallNs)
        } else if f.is_extern && f.module == "time" && f.name == "bx_time_zone_files" {
            Some(Native::NoZoneFiles)
        } else if f.is_extern && f.module == "time" && f.name.starts_with("bx_time_read") {
            Some(Native::TimeRead)
        } else if f.is_extern && f.module == "time" && f.name == "bx_time_iso" {
            Some(Native::TimeIso)
        } else if f.is_extern && f.module == "time" && f.name == "bx_time_format" {
            Some(Native::TimeFormat)
        } else if f.is_extern && matches!(f.module.as_str(), "http" | "url" | "json") {
            Some(Native::Http(f.name.clone()))
        } else if f.is_extern && f.module == "math" {
            Some(Native::Math(f.name.clone()))
        } else if f.is_extern && f.module == "shared" {
            Some(Native::Table(
                f.name.split('[').next().unwrap_or("").to_string(),
            ))
        } else if f.is_extern && f.module == "process" {
            Some(Native::Proc(f.name.clone()))
        } else if f.is_extern {
            Some(Native::Unavailable(f.module.clone()))
        } else if f.module == "time" && f.name == "sleep" {
            Some(Native::Sleep)
        } else if f.module == "time" && f.name == "now_ms" {
            Some(Native::NowMs)
        } else if f.module == "time" && f.name == "now_ns" {
            Some(Native::NowNs)
        } else {
            None
        };
        let mut c = Comp {
            chk,
            sm: &sm,
            dumps: &mut dumps,
            syms: &syms,
            code: Vec::new(),
            scopes: vec![HashMap::new()],
            nlocals: 0,
            loops: Vec::new(),
            held: 0,
            giving: None,
            given: {
                let (given, passed) = crate::moves::given_away(chk, f);
                &given | &passed
            },
            taken: crate::takes::taken(chk, f),
            unit_ok: chk.unit_ok_of(&f.ret),
            wrap: f.unchecked("overflow"),
        };
        for p in &f.params {
            c.new_local(&p.name);
        }
        if native.is_none() {
            c.block(&f.body);
            if let Some(ok) = c.unit_ok {
                let gives_result = match f.body.last().map(|s| &s.kind) {
                    Some(StmtKind::Expr(e)) => {
                        matches!(chk.types[e.id], Type::Enum(_) | Type::Never)
                    }
                    Some(StmtKind::Return(_)) => true,
                    _ => false,
                };
                if !gives_result {
                    c.wrap_in(ok);
                }
            }
            c.emit(Op::Ret);
        }
        let fails = matches!(&f.ret, Some(TypeExpr::Res(..)));
        funcs.push(FnCode {
            fails,
            answers: f.method.as_ref().is_some_and(|m| m.answers),
            name: f.name.clone(),
            nlocals: c.nlocals.max(f.params.len() as u32),
            code: c.code,
            native,
        });
    }
    let structs = chk
        .structs
        .iter()
        // As the program calls each: `mail.Message`, not its inner folders.
        .map(|s| {
            (
                crate::diag::without_folders(s.name.clone(), ""),
                s.fields.clone(),
            )
        })
        .collect();
    let structs = Structs {
        all: structs,
        texts: chk.enums.iter().map(|e| e.texts.clone()).collect(),
    };
    let enums = chk.enums.iter().map(|e| e.cases.clone()).collect();
    let hidden = chk.hidden.clone();
    Some(Program {
        funcs,
        dumps,
        structs,
        hidden,
        enums,
        interfaces: chk.interfaces.clone(),
        main,
        sm,
    })
}

// ---------------------------------------------------------------- VM

/// Instructions a process runs before it must let others run.
const SLICE: u32 = 2_000;
/// Deeper than this, recursion stops with "stack overflow".
const MAX_FRAMES: usize = 1_000_000;

struct Frame {
    f: u32,
    pc: u32,
    base: u32,
}

struct Proc {
    stack: Vec<V>,
    /// The `self` that a `var fn` with an answer changed.
    changed: V,
    frames: Vec<Frame>,
    main: bool,
    /// `let p = spawn f()`: its Process handle, closed when it ends.
    done: Option<usize>,
    /// The deadline of the `receive_within` it's in.
    deadline: Option<i64>,
    /// The channels its `select` waits for, and what the chosen one had.
    select: Vec<usize>,
    got: V,
    /// Its place among the senders waiting for room in a channel, from when
    /// it began to wait until it has sent.
    send_place: Option<u64>,
    /// process.set_priority: 0 normal, 1 high, 2 low (as the runtime).
    prio: u8,
    /// process.put: name, value, name, value... (Strings), copied to every
    /// process it starts.
    locals: Vec<V>,
}

/// A landmark: when it last moved, and whether it was told as stuck.
#[derive(Default)]
struct Mark {
    last: i64,
    late: bool,
    ended: bool,
}

struct Chan {
    q: VecDeque<V>,
    closed: bool,
    waiters: VecDeque<usize>,
    /// `channel(n)`: at most n messages (0: no limit), and the senders
    /// waiting for room.
    max: usize,
    /// Each with its place, the lowest first (Proc::send_place).
    senders: VecDeque<(u64, usize)>,
    next_place: u64,
    /// A Process handle: why its process crashed.
    reason: Option<Rc<str>>,
    /// A Process handle: its function and first arguments (process.restart).
    restart: Option<(u32, Vec<V>)>,
    /// A Process handle: its process was stopped (process.stop).
    stopped: bool,
}

#[derive(Debug, PartialEq)]
pub enum Status {
    /// The instruction budget ran out: call `run` again.
    Running,
    /// Every process is asleep: call `run` again after this many ms.
    Idle(i64),
    /// The program ended with this exit code (0, or 101 after a panic).
    Done(i32),
}

pub struct Vm {
    p: Program,
    procs: Vec<Option<Proc>>,
    ready: VecDeque<usize>,
    /// Normal processes run since a low-priority one last did (as the runtime).
    lo_wait: u32,
    chans: Vec<Chan>,
    /// Shared tables, by the channel each hangs on.
    tables: HashMap<usize, crate::interp_table::Table>,
    /// shared.number, by its channel.
    numbers: HashMap<usize, i64>,
    /// (wake time, process), unordered.
    sleepers: Vec<(i64, usize)>,
    /// `receive_within` waits: (deadline, process, channel), unordered.
    timers: Vec<(i64, usize, usize)>,
    /// `channel_named`: name -> (channel, item type id).
    named: HashMap<String, (usize, i64)>,
    /// `process.register`: name -> Process handle.
    proc_names: HashMap<String, usize>,
    /// process.stop on main, from another process: the program ends.
    main_stopped: Option<Rc<str>>,
    /// process.stats: processes started, and of those crashed and stopped;
    /// when the program started (ms, `now`'s clock).
    started: i64,
    crashed: i64,
    stopped: i64,
    started_at: i64,
    /// Every landmark so far (process.landmark).
    marks: Vec<Mark>,
    pub out: String,
    pub err: String,
    done: Option<i32>,
    now: Box<dyn Fn() -> i64>,
    /// math.random's generator (splitmix64), started from the wall clock.
    rng: u64,
    /// The wall clock in ns since 1970 (time.now()).
    wall: Box<dyn Fn() -> i64>,
}

enum Stop {
    /// Keep running this process.
    Go,
    /// It waits (channel or sleep): don't requeue it.
    Park,
    /// It finished.
    Exit,
    Panic(String),
    /// process.stop on itself: it ends quietly, with this reason.
    Stopped(Rc<str>),
    /// `dd`: the whole program ends with this exit code.
    Halt(i32),
}

fn fmt_v(v: &V, out: &mut String) {
    match v {
        V::Int(n) => out.push_str(&n.to_string()),
        V::Float(x) => out.push_str(&fmt_float(*x)),
        V::Dec(d) => out.push_str(&d.to_string()),
        V::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        V::Str(s) => out.push_str(s),
        _ => out.push_str("?"),
    }
}

impl Vm {
    /// The next process to run, by priority as the runtime does: high
    /// first; low when nothing else waits, or after every 8 normal turns.
    fn pick(&mut self) -> Option<usize> {
        let prio = |vm: &Vm, pid: usize| vm.procs[pid].as_ref().map_or(0, |p| p.prio);
        let first = |vm: &Vm, want: u8| vm.ready.iter().position(|&p| prio(vm, p) == want);
        if let Some(i) = first(self, 1) {
            return self.ready.remove(i);
        }
        let low = first(self, 2);
        let normal = first(self, 0);
        if let Some(i) = low {
            if normal.is_none() || self.lo_wait >= 8 {
                self.lo_wait = 0;
                return self.ready.remove(i);
            }
        }
        let i = normal?;
        if low.is_some() {
            self.lo_wait += 1;
        }
        self.ready.remove(i)
    }

    /// `now` gives a steady clock in ms (the browser's clock in the playground),
    /// `wall` the date and time in ns since 1970.
    pub fn new(p: Program, now: Box<dyn Fn() -> i64>, wall: Box<dyn Fn() -> i64>) -> Vm {
        let main = Proc {
            changed: V::Unit,
            stack: Vec::new(),
            frames: Vec::new(),
            main: true,
            done: None,
            deadline: None,
            select: Vec::new(),
            got: V::None,
            send_place: None,
            prio: 0,
            locals: Vec::new(),
        };
        let mut vm = Vm {
            p,
            procs: vec![Some(main)],
            ready: VecDeque::from([0]),
            lo_wait: 0,
            chans: Vec::new(),
            tables: HashMap::new(),
            numbers: HashMap::new(),
            sleepers: Vec::new(),
            timers: Vec::new(),
            named: HashMap::new(),
            proc_names: HashMap::new(),
            main_stopped: None,
            started: 0,
            crashed: 0,
            stopped: 0,
            started_at: 0,
            marks: Vec::new(),
            out: String::new(),
            err: String::new(),
            done: None,
            now,
            wall,
            rng: 0,
        };
        vm.started_at = (vm.now)();
        vm.rng = ((vm.wall)() as u64) ^ 0x6a09_e667_f3bc_c909;
        let m = vm.p.main;
        vm.enter(0, m, Vec::new());
        vm
    }

    fn enter(&mut self, pid: usize, f: u32, args: Vec<V>) {
        let fc = &self.p.funcs[f as usize];
        let n = fc.nlocals as usize;
        let p = self.procs[pid].as_mut().unwrap();
        let base = p.stack.len() as u32;
        p.stack.extend(args);
        p.stack.resize(base as usize + n, V::Unit);
        p.frames.push(Frame { f, pc: 0, base });
    }

    fn new_chan(&mut self) -> usize {
        self.chans.push(Chan {
            q: VecDeque::new(),
            closed: false,
            waiters: VecDeque::new(),
            max: 0,
            senders: VecDeque::new(),
            next_place: 0,
            reason: None,
            restart: None,
            stopped: false,
        });
        self.chans.len() - 1
    }

    /// A message was taken from `ch`: a sender waiting for room can go on.
    /// (A waiting sender is always alive: stopping one takes it out.)
    fn room(ch: &mut Chan, ready: &mut VecDeque<usize>) {
        if let Some((_, w)) = ch.senders.pop_front() {
            ready.push_back(w);
        }
    }

    fn close_chan(&mut self, c: usize) {
        let ch = &mut self.chans[c];
        ch.closed = true;
        let mut all = std::mem::take(&mut ch.waiters);
        all.extend(std::mem::take(&mut ch.senders).into_iter().map(|(_, w)| w));
        for w in all {
            if self.procs[w].is_some() {
                self.ready.push_back(w);
                self.leave_select(w);
            }
        }
    }

    /// Woken by one channel of its `select` (or by the time): out of the others'
    /// waiters, so that it's woken once.
    fn leave_select(&mut self, pid: usize) {
        let Some(p) = &self.procs[pid] else { return };
        for &c in &p.select {
            self.chans[c].waiters.retain(|&w| w != pid);
        }
        if !p.select.is_empty() {
            self.timers.retain(|t| t.1 != pid);
        }
    }

    /// Process `pid` ended (`crash`: why it crashed or was stopped): close
    /// its handle.
    fn ended(&mut self, pid: usize, crash: Option<&str>, stopped: bool) {
        if self.procs[pid].as_ref().is_some_and(|p| !p.main) {
            if stopped {
                self.stopped += 1;
            } else if crash.is_some() {
                self.crashed += 1;
            }
        }
        let done = self.procs[pid].as_ref().and_then(|p| p.done);
        self.procs[pid] = None;
        self.timers.retain(|t| t.1 != pid);
        if let Some(c) = done {
            self.proc_names.retain(|_, h| *h != c);
        }
        if let Some(c) = done {
            self.chans[c].reason = crash.map(Rc::from);
            self.chans[c].stopped = stopped;
            self.close_chan(c);
        }
    }

    /// process.stop on another process: it ends at once (nothing else runs
    /// meanwhile), out of every queue it waits in.
    fn stop_other(&mut self, pid: usize, reason: Rc<str>) {
        if self.procs[pid].as_ref().is_some_and(|p| p.main) {
            self.main_stopped = Some(reason); // the program ends: see run
            return;
        }
        for ch in &mut self.chans {
            ch.waiters.retain(|&w| w != pid);
            ch.senders.retain(|&(_, w)| w != pid);
        }
        self.sleepers.retain(|s| s.1 != pid);
        self.timers.retain(|t| t.1 != pid);
        self.ready.retain(|&r| r != pid);
        // It may have been woken for a message, or for room to send one,
        // and not have run yet: that's for the next in line.
        for c in 0..self.chans.len() {
            if !self.chans[c].q.is_empty() {
                if let Some(w) = self.chans[c].waiters.pop_front() {
                    self.ready.push_back(w);
                    self.leave_select(w);
                }
            }
            let ch = &mut self.chans[c];
            if ch.q.len() < ch.max {
                Self::room(ch, &mut self.ready);
            }
        }
        self.ended(pid, Some(&reason), true);
    }

    /// Starts `f(args)` in a new process; `handle`: gives its Process.
    fn spawn(&mut self, parent: usize, f: u32, args: Vec<V>, handle: bool) -> Option<usize> {
        // It gets a copy of its parent's process values (process.put).
        let locals = self.procs[parent]
            .as_ref()
            .map_or(Vec::new(), |p| p.locals.clone());
        self.started += 1;
        let pid = match self.procs.iter().position(|p| p.is_none()) {
            Some(i) => i,
            None => {
                self.procs.push(None);
                self.procs.len() - 1
            }
        };
        let done = handle.then(|| self.new_chan());
        if let Some(c) = done {
            self.chans[c].restart = Some((f, args.clone()));
        }
        self.procs[pid] = Some(Proc {
            changed: V::Unit,
            stack: Vec::new(),
            frames: Vec::new(),
            main: false,
            done,
            deadline: None,
            select: Vec::new(),
            got: V::None,
            send_place: None,
            prio: 0,
            locals,
        });
        self.call(pid, f, args).ok();
        if self.procs[pid].is_some() {
            self.ready.push_back(pid);
        }
        done
    }

    /// Calls `f` in process `pid` (native functions run right away).
    fn call(&mut self, pid: usize, f: u32, args: Vec<V>) -> Result<Stop, String> {
        let fc = &self.p.funcs[f as usize];
        match &fc.native {
            None => {
                if self.procs[pid].as_ref().unwrap().frames.len() >= MAX_FRAMES {
                    return Err("stack overflow (is there a function that calls itself forever?)".into());
                }
                self.enter(pid, f, args);
                Ok(Stop::Go)
            }
            Some(Native::NoZoneFiles) => {
                self.procs[pid].as_mut().unwrap().stack.push(V::Bool(false));
                Ok(Stop::Go)
            }
            Some(Native::TimeRead) => {
                let v = V::Int(-i64::MAX);
                self.procs[pid].as_mut().unwrap().stack.push(v);
                Ok(Stop::Go)
            }
            Some(Native::TimeIso) => {
                let [V::Int(ns), V::Int(off)] = args[..] else {
                    unreachable!()
                };
                let text = V::Str(time_iso(ns, off).into());
                self.procs[pid].as_mut().unwrap().stack.push(text);
                Ok(Stop::Go)
            }
            Some(Native::TimeFormat) => {
                let [V::Str(layout), V::Int(ns), V::Int(off), V::Str(abbr)] = &args[..] else {
                    unreachable!()
                };
                let text = V::Str(time_format(layout, *ns, *off, abbr).into());
                self.procs[pid].as_mut().unwrap().stack.push(text);
                Ok(Stop::Go)
            }
            Some(Native::WallNs) => {
                let t = (self.wall)();
                self.procs[pid].as_mut().unwrap().stack.push(V::Int(t));
                Ok(Stop::Go)
            }
            Some(Native::NowNs) => {
                let t = (self.now)().saturating_mul(1_000_000);
                self.procs[pid].as_mut().unwrap().stack.push(V::Int(t));
                Ok(Stop::Go)
            }
            Some(Native::NowMs) => {
                let t = (self.now)();
                self.procs[pid].as_mut().unwrap().stack.push(V::Int(t));
                Ok(Stop::Go)
            }
            Some(Native::Sleep) => {
                let ms = match args.first() {
                    Some(V::Int(n)) => *n,
                    _ => 0,
                };
                self.procs[pid].as_mut().unwrap().stack.push(V::Unit);
                if ms <= 0 {
                    return Ok(Stop::Go);
                }
                let at = (self.now)().saturating_add(ms);
                self.sleepers.push((at, pid));
                Ok(Stop::Park)
            }
            Some(Native::Http(name)) => match crate::interp_http::call(name, &args) {
                Some(v) => {
                    self.procs[pid].as_mut().unwrap().stack.push(v);
                    Ok(Stop::Go)
                }
                None => Err(format!("the http helper `{name}` isn't available in the browser")),
            },
            Some(Native::Proc(name))
                if matches!(name.as_str(), "bx_proc_limit_memory" | "bx_proc_share_memory" | "bx_proc_memory") =>
            {
                // The interpreter keeps every process's values in one heap.
                Err(format!(
                    "process.{} needs a compiled program: run it with `binx run`, which measures each process's memory",
                    name.trim_start_matches("bx_proc_")
                ))
            }
            Some(Native::Proc(name)) if name == "bx_proc_set_priority" => {
                let p = match args.first() {
                    Some(V::Int(1)) => 1,
                    Some(V::Int(2)) => 2,
                    _ => 0,
                };
                self.procs[pid].as_mut().unwrap().prio = p;
                self.procs[pid].as_mut().unwrap().stack.push(V::Unit);
                Ok(Stop::Go)
            }
            // One process runs at a time here: within any limit.
            Some(Native::Proc(name)) if matches!(name.as_str(), "bx_proc_share_cores" | "bx_proc_leave_cores") => {
                self.procs[pid].as_mut().unwrap().stack.push(V::Unit);
                Ok(Stop::Go)
            }
            Some(Native::Proc(name)) if name == "bx_proc_stats" => {
                let processes = self.procs.iter().filter(|p| p.is_some()).count() as i64;
                let waiting = (self.sleepers.len() + self.timers.len()) as i64;
                let up = (self.now)() - self.started_at;
                let v = [
                    processes,
                    self.started,
                    self.crashed,
                    self.stopped,
                    self.ready.len() as i64,
                    waiting,
                    1,
                    0,
                    up,
                ];
                let l = V::List(shared(v.iter().map(|&n| V::Int(n)).collect()));
                self.procs[pid].as_mut().unwrap().stack.push(l);
                Ok(Stop::Go)
            }
            Some(Native::Proc(name)) if name == "bx_proc_locals" => {
                let l = self.procs[pid].as_ref().unwrap().locals.clone();
                self.procs[pid].as_mut().unwrap().stack.push(V::List(shared(l)));
                Ok(Stop::Go)
            }
            Some(Native::Proc(name)) if name == "bx_proc_set_locals" => {
                let l = match args.first() {
                    Some(V::List(l)) => l.to_vec(),
                    _ => Vec::new(),
                };
                let p = self.procs[pid].as_mut().unwrap();
                p.locals = l;
                p.stack.push(V::Unit);
                Ok(Stop::Go)
            }
            Some(Native::Proc(name)) if name == "bx_proc_priority" => {
                let p = self.procs[pid].as_ref().unwrap().prio;
                self.procs[pid].as_mut().unwrap().stack.push(V::Int(p as i64));
                Ok(Stop::Go)
            }
            Some(Native::Proc(name)) if name == "bx_proc_self" => {
                let c = match self.procs[pid].as_ref().unwrap().done {
                    Some(c) => c,
                    None => {
                        let c = self.new_chan();
                        self.procs[pid].as_mut().unwrap().done = Some(c);
                        c
                    }
                };
                self.procs[pid].as_mut().unwrap().stack.push(V::Chan(c));
                Ok(Stop::Go)
            }
            Some(Native::Proc(name)) if name == "bx_proc_named" || name == "bx_proc_unregister" => {
                let Some(V::Str(n)) = args.first() else {
                    unreachable!("checked: a String")
                };
                let v = if name == "bx_proc_named" {
                    self.proc_names.get(&**n).map_or(V::None, |&c| V::Chan(c))
                } else {
                    self.proc_names.remove(&**n);
                    V::Unit
                };
                self.procs[pid].as_mut().unwrap().stack.push(v);
                Ok(Stop::Go)
            }
            Some(Native::Proc(name)) if name == "bx_proc_stop" => {
                let Some(V::Chan(c)) = args.first() else {
                    unreachable!("checked: a Process")
                };
                let reason: Rc<str> = match args.get(1) {
                    Some(V::Str(r)) => r.clone(),
                    _ => Rc::from("asked to stop"),
                };
                self.procs[pid].as_mut().unwrap().stack.push(V::Unit);
                let target = self
                    .procs
                    .iter()
                    .position(|p| p.as_ref().is_some_and(|p| p.done == Some(*c)));
                match target {
                    Some(t) if t == pid => Ok(Stop::Stopped(reason)),
                    Some(t) => {
                        self.stop_other(t, reason);
                        Ok(Stop::Go)
                    }
                    None => Ok(Stop::Go),
                }
            }
            // Landmarks (runtime/sched.c has the compiled ones). An id is
            // never used again here, so an ended one is only marked.
            Some(Native::Proc(name)) if name.starts_with("bx_proc_mark_") => {
                let now = (self.now)();
                let id = match args.first() {
                    Some(V::Int(id)) => *id as usize,
                    _ => self.marks.len(),
                };
                let of_one = !matches!(name.as_str(), "bx_proc_mark_new" | "bx_proc_mark_say");
                if of_one && id >= self.marks.len() {
                    return Err(format!(
                        "process: there is no landmark with the number {}: process.landmark gives one",
                        id as i64
                    ));
                }
                let v = match name.trim_start_matches("bx_proc_mark_") {
                    "new" => {
                        self.marks.push(Mark::default());
                        self.marks[id].last = now;
                        V::Int(id as i64)
                    }
                    "reach" | "end" if self.marks[id].ended => V::Bool(false),
                    what @ ("reach" | "end") => {
                        self.marks[id].last = now;
                        self.marks[id].ended = what == "end";
                        V::Bool(std::mem::take(&mut self.marks[id].late))
                    }
                    "last" => V::Int(self.marks[id].last),
                    "late" => {
                        // One process runs at a time, but another can have
                        // had its turn since the watcher looked.
                        let ms = match args.get(1) {
                            Some(V::Int(ms)) => *ms,
                            _ => 0,
                        };
                        let m = &mut self.marks[id];
                        let late = !m.ended && now - m.last >= ms;
                        m.late |= late;
                        V::Int(if m.ended { 2 } else { late as i64 })
                    }
                    "free" => {
                        self.marks[id].ended = true;
                        V::Unit
                    }
                    _ => {
                        if let Some(V::Str(text)) = args.first() {
                            self.err.push_str(&format!("{text}\n"));
                        }
                        V::Unit
                    }
                };
                self.procs[pid].as_mut().unwrap().stack.push(v);
                Ok(Stop::Go)
            }
            Some(Native::Proc(name)) => {
                let Some(V::Chan(c)) = args.first() else {
                    unreachable!("checked: a Process")
                };
                let v = match name.as_str() {
                    "bx_proc_chan" => V::Chan(*c),
                    "bx_proc_stopped" => V::Bool(self.chans[*c].closed && self.chans[*c].stopped),
                    "bx_proc_ended" => V::Bool(self.chans[*c].closed),
                    // Memory limits need a compiled program.
                    "bx_proc_over_memory" => V::Bool(false),
                    "bx_proc_register" => {
                        let Some(V::Str(n)) = args.get(1) else {
                            unreachable!("checked: a String")
                        };
                        let ok = !self.chans[*c].closed
                            && match self.proc_names.get(&**n) {
                                Some(&other) => other == *c,
                                None => {
                                    self.proc_names.insert(n.to_string(), *c);
                                    true
                                }
                            };
                        V::Bool(ok)
                    }
                    "bx_proc_restart" => match self.chans[*c].restart.clone() {
                        Some((f, a)) => V::Chan(self.spawn(pid, f, a, true).unwrap()),
                        None => {
                            return Err("this Process can't be restarted: it comes from process.current(), not from `spawn`".into())
                        }
                    },
                    "bx_proc_reason" => match &self.chans[*c].reason {
                        Some(r) if self.chans[*c].closed => V::Str(r.clone()),
                        _ => V::None,
                    },
                    _ => return Err(format!("`{name}` isn't available in the browser")),
                };
                self.procs[pid].as_mut().unwrap().stack.push(v);
                Ok(Stop::Go)
            }
            Some(Native::Math(name)) if name == "bx_math_has_multiply_add" => {
                self.procs[pid].as_mut().unwrap().stack.push(V::Bool(true));
                Ok(Stop::Go)
            }
            Some(Native::Math(name)) if name == "bx_math_random" => {
                self.rng = self.rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = self.rng;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                let r = (z ^ (z >> 31)) as i64;
                self.procs[pid].as_mut().unwrap().stack.push(V::Int(r));
                Ok(Stop::Go)
            }
            Some(Native::Math(name)) if matches!(args.first(), Some(V::Int(_))) && !name.contains("float") => {
                let int = |i: usize| match args.get(i) {
                    Some(V::Int(n)) => *n,
                    _ => unreachable!("checked: an Int"),
                };
                let a = int(0);
                let r = match name.as_str() {
                    "bx_math_mul_high" => (a as i128 * int(1) as i128 >> 64) as i64,
                    "bx_math_umul_high" => {
                        (a as u64 as u128 * int(1) as u64 as u128 >> 64) as i64
                    }
                    "bx_math_clz" => a.leading_zeros() as i64,
                    "bx_math_ctz" => a.trailing_zeros() as i64,
                    "bx_math_ones" => a.count_ones() as i64,
                    "bx_math_rotl" => a.rotate_left((int(1) & 63) as u32),
                    "bx_math_rotl32" => (a as u32).rotate_left((int(1) & 31) as u32) as i64,
                    _ => unreachable!("math {name}"),
                };
                self.procs[pid].as_mut().unwrap().stack.push(V::Int(r));
                Ok(Stop::Go)
            }
            Some(Native::Math(name)) if name.starts_with("bx_math_float") => {
                let r = match (name.as_str(), args.first()) {
                    ("bx_math_float_bits", Some(V::Float(x))) => V::Int(x.to_bits() as i64),
                    ("bx_math_float_from_bits", Some(V::Int(n))) => {
                        // A signalling NaN becomes the ordinary one (float.c).
                        let x = f64::from_bits(*n as u64);
                        V::Float(if x.is_nan() {
                            f64::from_bits(*n as u64 | 1 << 51)
                        } else {
                            x
                        })
                    }
                    ("bx_math_float32_bits", Some(V::Float(x))) => V::Int((*x as f32).to_bits() as i64),
                    ("bx_math_float32_from_bits", Some(V::Int(n))) => V::Float(f32::from_bits(*n as u32) as f64),
                    _ => unreachable!("math {name}"),
                };
                self.procs[pid].as_mut().unwrap().stack.push(r);
                Ok(Stop::Go)
            }
            Some(Native::Table(name)) if name.starts_with("bx_number") => {
                let int = |i: usize| match args.get(i) {
                    Some(V::Int(n)) => *n,
                    _ => unreachable!("checked: an Int"),
                };
                let v = if name == "bx_number_new" {
                    let c = self.new_chan();
                    self.numbers.insert(c, int(0));
                    V::Chan(c)
                } else {
                    let Some(V::Chan(c)) = args.first() else {
                        unreachable!("checked: a number's channel")
                    };
                    let n = self.numbers.get_mut(c).expect("made by shared.number");
                    let was = *n;
                    match name.as_str() {
                        "bx_number_get" => V::Int(was),
                        "bx_number_set" => {
                            *n = int(1);
                            V::Int(was)
                        }
                        "bx_number_add" => {
                            *n = was.checked_add(int(1)).ok_or("integer overflow")?;
                            V::Int(*n)
                        }
                        _ => {
                            if was == int(1) {
                                *n = int(2);
                            }
                            V::Bool(was == int(1))
                        }
                    }
                };
                self.procs[pid].as_mut().unwrap().stack.push(v);
                Ok(Stop::Go)
            }
            Some(Native::Table(name)) => {
                let v = if name == "bx_table_new" {
                    let c = self.new_chan();
                    self.tables.insert(c, Default::default());
                    V::Chan(c)
                } else {
                    let Some(V::Chan(c)) = args.first() else {
                        unreachable!("checked: a table's channel")
                    };
                    let now = (self.now)();
                    self.tables.get_mut(c).expect("made by shared.table").call(name, &args, now)
                };
                self.procs[pid].as_mut().unwrap().stack.push(v);
                Ok(Stop::Go)
            }
            Some(Native::Math(name)) => {
                let a = |i: usize| match args.get(i) {
                    Some(V::Float(x)) => *x,
                    _ => 0.0,
                };
                let r = match name.as_str() {
                    "bx_math_sin" => a(0).sin(),
                    "bx_math_cos" => a(0).cos(),
                    "bx_math_tan" => a(0).tan(),
                    "bx_math_asin" => a(0).asin(),
                    "bx_math_acos" => a(0).acos(),
                    "bx_math_atan" => a(0).atan(),
                    "bx_math_atan2" => a(0).atan2(a(1)),
                    "bx_math_exp" => a(0).exp(),
                    "bx_math_ln" => a(0).ln(),
                    "bx_math_log10" => a(0).log10(),
                    "bx_math_log2" => a(0).log2(),
                    "bx_math_pow" => a(0).powf(a(1)),
                    _ => return Err(format!("the math function `{name}` isn't available in the browser")),
                };
                self.procs[pid].as_mut().unwrap().stack.push(V::Float(r));
                Ok(Stop::Go)
            }
            Some(Native::Unavailable(m)) => Err(format!(
                "the `{m}` module can't run in the playground or `binx repl`: it needs the operating system (`binx run` or `binx build` the program to use it)"
            )),
        }
    }

    /// Runs up to about `budget` instructions.
    pub fn run(&mut self, budget: u64) -> Status {
        if let Some(c) = self.done {
            return Status::Done(c);
        }
        let mut used = 0u64;
        loop {
            // Wake sleepers whose time has come.
            if !self.sleepers.is_empty() {
                let t = (self.now)();
                for (_, pid) in take_due(&mut self.sleepers, t, |s| s.0) {
                    if self.procs[pid].is_some() {
                        self.ready.push_back(pid);
                    }
                }
            }
            // receive_within waits whose time is up: out of the channel's
            // waiters, and run again (they find no message and give none).
            if !self.timers.is_empty() {
                let t = (self.now)();
                for (_, pid, c) in take_due(&mut self.timers, t, |w| w.0) {
                    let ch = &mut self.chans[c];
                    if let Some(k) = ch.waiters.iter().position(|&w| w == pid) {
                        ch.waiters.remove(k);
                        self.ready.push_back(pid);
                        self.leave_select(pid);
                    }
                    let ch = &mut self.chans[c];
                    // send_within: the same, among those waiting for room.
                    if let Some(k) = ch.senders.iter().position(|&(_, w)| w == pid) {
                        ch.senders.remove(k);
                        self.ready.push_back(pid);
                    }
                }
            }
            let Some(pid) = self.pick() else {
                let next = self
                    .sleepers
                    .iter()
                    .map(|s| s.0)
                    .chain(self.timers.iter().map(|t| t.0))
                    .min();
                if let Some(at) = next {
                    return Status::Idle((at - (self.now)()).max(1));
                }
                self.err.push_str("panic: deadlock: every process is waiting on a channel, and nothing can wake them\n");
                self.done = Some(101);
                return Status::Done(101);
            };
            if self.procs[pid].is_none() {
                continue;
            }
            let (stop, n) = self.slice(pid);
            used += n as u64;
            if let Some(reason) = self.main_stopped.take() {
                self.err.push_str(&format!("stopped: {reason}\n"));
                self.done = Some(101);
                return Status::Done(101);
            }
            match stop {
                Stop::Go => self.ready.push_back(pid),
                Stop::Park => {}
                Stop::Exit => {
                    let main = self.procs[pid].as_ref().unwrap().main;
                    self.ended(pid, None, false);
                    if main {
                        self.done = Some(0);
                        return Status::Done(0);
                    }
                }
                Stop::Halt(code) => {
                    self.done = Some(code);
                    return Status::Done(code);
                }
                Stop::Stopped(reason) => {
                    if self.procs[pid].as_ref().is_some_and(|p| p.main) {
                        self.err.push_str(&format!("stopped: {reason}\n"));
                        self.done = Some(101);
                        return Status::Done(101);
                    }
                    self.ended(pid, Some(&reason), true);
                }
                Stop::Panic(msg) => {
                    let main = self.procs[pid].as_ref().is_some_and(|p| p.main);
                    self.err.push_str(&format!("panic: {}\n", msg.trim_end()));
                    self.ended(pid, Some(reason_of(&msg)), false);
                    if main {
                        self.done = Some(101);
                        return Status::Done(101);
                    }
                    self.err
                        .push_str("       this process stopped; the rest of the program goes on\n");
                }
            }
            if used >= budget {
                return Status::Running;
            }
        }
    }

    fn out_of_bounds(&self, pos: u32, i: i64, len: usize) -> String {
        let msg = crate::diag::bounds_message(i, len as i64);
        let at = self.at(pos, &msg);
        format!("{msg}{at}")
    }

    fn at(&self, pos: u32, msg: &str) -> String {
        self.p.sm.runtime_where(pos as usize, msg)
    }

    fn in_fn(&self, pid: usize) -> String {
        let p = self.procs[pid].as_ref().unwrap();
        let names = p.frames.iter().rev();
        names
            .map(|fr| crate::records::shown_name(&self.p.funcs[fr.f as usize].name))
            .find(|name| !name.is_empty())
            .map_or(String::new(), |name| format!(" (in `{name}`)"))
    }

    /// Runs process `pid` for one time slice.
    fn slice(&mut self, pid: usize) -> (Stop, u32) {
        let mut n = 0;
        while n < SLICE {
            n += 1;
            match self.step(pid) {
                Ok(Stop::Go) => {}
                Ok(s) => return (s, n),
                Err(msg) => return (Stop::Panic(msg), n),
            }
        }
        (Stop::Go, n)
    }

    fn step(&mut self, pid: usize) -> Result<Stop, String> {
        let p = self.procs[pid].as_mut().unwrap();
        let fr = p.frames.last_mut().unwrap();
        let (f, pc, base) = (fr.f, fr.pc, fr.base as usize);
        fr.pc += 1;
        // Ops are cloned out so the VM can be borrowed while running one; cheap (Rc).
        let op = self.p.funcs[f as usize].code[pc as usize].clone();
        let p = self.procs[pid].as_mut().unwrap();
        let st = &mut p.stack;
        match op {
            Op::Push(v) => st.push(v),
            Op::Load(s) => st.push(st[base + s as usize].clone()),
            Op::Store(s) => {
                let v = st.pop().unwrap();
                st[base + s as usize] = v;
            }
            Op::Pop => {
                st.pop();
            }
            Op::IncLocal(s) => {
                if let V::Int(x) = &mut st[base + s as usize] {
                    *x += 1;
                }
            }
            Op::Changed => st.push(std::mem::replace(&mut p.changed, V::Unit)),
            Op::MainFailed => {
                let code = match st.pop().unwrap() {
                    V::Int(c) => c as i32,
                    _ => unreachable!("checked: an Int"),
                };
                let msg = match st.pop().unwrap() {
                    V::Str(m) => m.to_string(),
                    _ => unreachable!("checked: a String"),
                };
                self.err.push_str(&format!("error: {msg}\n"));
                return Ok(Stop::Halt(code));
            }
            Op::Panic(pos) => {
                let msg = match st.pop().unwrap() {
                    V::Str(m) => m.to_string(),
                    _ => unreachable!("checked: panic takes a String"),
                };
                return Err(format!("{msg}{}", self.at(pos, "")));
            }
            Op::Bin(op, pos) => {
                let r = st.pop().unwrap();
                let l = st.pop().unwrap();
                let v = match binop(op, l, r) {
                    Ok(v) => v,
                    Err(m) => return Err(format!("{m}{}", self.at(pos, &m))),
                };
                self.procs[pid].as_mut().unwrap().stack.push(v);
            }
            Op::NegWrap => {
                let V::Int(x) = st.pop().unwrap() else {
                    unreachable!()
                };
                st.push(V::Int(x.wrapping_neg()));
            }
            Op::BinWrap(op, pos) => {
                let (V::Int(b), V::Int(a)) = (st.pop().unwrap(), st.pop().unwrap()) else {
                    unreachable!()
                };
                let v = match op {
                    BinOp::Div if b == 0 => {
                        return Err(format!(
                            "division by zero{}",
                            self.at(pos, "division by zero")
                        ))
                    }
                    BinOp::Div => a.wrapping_div(b),
                    BinOp::Shl => a.wrapping_shl((b & 63) as u32),
                    _ => a.wrapping_shr((b & 63) as u32),
                };
                st.push(V::Int(v));
            }
            Op::Neg(pos) => match st.pop().unwrap() {
                V::Float(f) => st.push(V::Float(-f)),
                V::Dec(d) => st.push(V::Dec(d.neg())),
                V::Int(x) => match x.checked_neg() {
                    Some(v) => st.push(V::Int(v)),
                    None => {
                        return Err(format!(
                            "integer overflow{}",
                            self.at(pos, "integer overflow")
                        ))
                    }
                },
                _ => unreachable!(),
            },
            Op::Not => {
                let V::Bool(b) = st.pop().unwrap() else {
                    unreachable!()
                };
                st.push(V::Bool(!b));
            }
            Op::BitNot => {
                let V::Int(n) = st.pop().unwrap() else {
                    unreachable!()
                };
                st.push(V::Int(!n));
            }
            Op::Jmp(t) => p.frames.last_mut().unwrap().pc = t,
            Op::Jz(t) => {
                if let V::Bool(false) = st.pop().unwrap() {
                    p.frames.last_mut().unwrap().pc = t;
                }
            }
            Op::JzKeep(t) => {
                if let Some(V::Bool(false)) = st.last() {
                    p.frames.last_mut().unwrap().pc = t;
                } else {
                    st.pop();
                }
            }
            Op::JnzKeep(t) => {
                if let Some(V::Bool(true)) = st.last() {
                    p.frames.last_mut().unwrap().pc = t;
                } else {
                    st.pop();
                }
            }
            Op::JSome(t) => {
                if matches!(st.last(), Some(V::None)) {
                    st.pop();
                } else {
                    p.frames.last_mut().unwrap().pc = t;
                }
            }
            Op::JNotEmpty(t) => {
                let empty = match st.last().unwrap() {
                    V::Str(s) => s.is_empty(),
                    V::Bytes(b) => b.is_empty(),
                    V::List(l) => l.is_empty(),
                    V::Map(m) => m.pairs.is_empty(),
                    _ => unreachable!("checked: text, a List or a Map"),
                };
                if empty {
                    st.pop();
                } else {
                    p.frames.last_mut().unwrap().pc = t;
                }
            }
            Op::JOk(t) => {
                let V::Struct(s) = st.last().unwrap() else {
                    unreachable!("checked: a result")
                };
                if matches!(s[0], V::Int(0)) {
                    let v = s.get(1).cloned().unwrap_or(V::Unit);
                    *st.last_mut().unwrap() = v;
                    p.frames.last_mut().unwrap().pc = t;
                }
            }
            Op::IsNone => {
                let v = st.pop().unwrap();
                st.push(V::Bool(matches!(v, V::None)));
            }
            Op::Call(g, argc) => {
                let args = st.split_off(st.len() - argc as usize);
                return self.call(pid, g, args);
            }
            Op::CallInd(argc) => {
                let f = st.pop().unwrap();
                let mut args = st.split_off(st.len() - argc as usize);
                let g = func_of(&f, &mut args);
                return self.call(pid, g, args);
            }
            Op::Ret => {
                let v = st.pop().unwrap_or(V::Unit);
                let fr = p.frames.pop().unwrap();
                if self.p.funcs[fr.f as usize].answers {
                    p.changed = std::mem::replace(&mut st[fr.base as usize], V::Unit);
                }
                st.truncate(fr.base as usize);
                if p.frames.is_empty() {
                    if !p.main && self.p.funcs[fr.f as usize].fails {
                        if let V::Struct(r) = &v {
                            if let (V::Int(1), Some(V::Struct(e))) = (&r[0], r.get(1)) {
                                if let Some(V::Str(m)) = e.first() {
                                    return Err(format!("a failure nothing handled: {m}"));
                                }
                            }
                        }
                    }
                    return Ok(Stop::Exit);
                }
                st.push(v);
            }
            Op::Print(k) => {
                let vals = st.split_off(st.len() - k as usize);
                let mut line = String::new();
                for v in &vals {
                    fmt_v(v, &mut line);
                }
                st.push(V::Unit);
                line.push('\n');
                self.out.push_str(&line);
            }
            Op::Dump(i) => {
                let site = &self.p.dumps[i as usize];
                let vals = st.split_off(st.len() - site.items.len());
                let mut text = format!("{}\n", site.head);
                let depth = dump_depth();
                for ((src, t), v) in site.items.iter().zip(&vals) {
                    text.push_str("  ");
                    text.push_str(src);
                    text.push_str(" = ");
                    dump_fmt(
                        v,
                        t,
                        &Tables {
                            structs: &self.p.structs,
                            hidden: &self.p.hidden,
                            enums: &self.p.enums,
                            interfaces: &self.p.interfaces,
                            depth,
                        },
                        2,
                        false,
                        &mut text,
                    );
                    text.push('\n');
                }
                self.err.push_str(&text);
                if site.stop {
                    return Ok(Stop::Halt(1));
                }
                st.push(V::Unit);
            }
            Op::DumpText(i) => {
                let v = st.pop().unwrap();
                let mut text = String::new();
                dump_fmt(
                    &v,
                    &self.p.dumps[i as usize].items[0].1,
                    &Tables {
                        structs: &self.p.structs,
                        hidden: &self.p.hidden,
                        enums: &self.p.enums,
                        interfaces: &self.p.interfaces,
                        depth: dump_depth(),
                    },
                    0,
                    false,
                    &mut text,
                );
                st.push(V::Str(text.into()));
            }
            Op::Interp(k) => {
                let vals = st.split_off(st.len() - k as usize);
                let mut s = String::new();
                for v in &vals {
                    fmt_v(v, &mut s);
                }
                st.push(V::Str(s.into()));
            }
            Op::Join => {
                let V::Str(sep) = st.pop().unwrap() else {
                    unreachable!()
                };
                let V::List(l) = st.pop().unwrap() else {
                    unreachable!()
                };
                let mut out = String::new();
                for (i, v) in l.iter().enumerate() {
                    if i > 0 {
                        out.push_str(&sep);
                    }
                    if let V::Str(s) = v {
                        out.push_str(s);
                    }
                }
                st.push(V::Str(out.as_str().into()));
            }
            Op::BytesFromList => {
                let V::List(l) = st.pop().unwrap() else {
                    unreachable!()
                };
                let bytes: Option<Vec<u8>> = l
                    .iter()
                    .map(|v| match v {
                        V::Int(b) => u8::try_from(*b).ok(),
                        _ => None,
                    })
                    .collect();
                st.push(match bytes {
                    Some(b) => V::Bytes(b.into()),
                    None => V::None,
                });
            }
            Op::FromBytes => {
                let V::List(l) = st.pop().unwrap() else {
                    unreachable!()
                };
                let bytes: Option<Vec<u8>> = l
                    .iter()
                    .map(|v| match v {
                        V::Int(b) => u8::try_from(*b).ok(),
                        _ => None,
                    })
                    .collect();
                st.push(match bytes.and_then(|b| String::from_utf8(b).ok()) {
                    Some(t) => V::Str(t.as_str().into()),
                    None => V::None,
                });
            }
            Op::IsByte(pos) => {
                if let Some(V::Int(n)) = st.last() {
                    if !(0..=255).contains(n) {
                        let m = format!("{n} doesn't fit in a byte (0 to 255)");
                        return Err(format!("{m}{}", self.at(pos, &m)));
                    }
                }
            }
            Op::Filled => {
                let v = st.pop().unwrap();
                let V::Int(n) = st.pop().unwrap() else {
                    unreachable!()
                };
                if n < 0 {
                    return Err(format!(
                        "List.filled needs 0 or more items, but the count is {n}"
                    ));
                }
                if n > i64::MAX / 16 {
                    return Err(format!(
                        "List.filled can't make a list of {n} items: no computer has that much memory"
                    ));
                }
                fits(n.saturating_mul(size_of::<V>() as i64), "this list")?;
                st.push(V::List(shared(vec![v; n as usize])));
            }
            Op::Len => {
                let n = match st.pop().unwrap() {
                    V::Str(s) => s.len(),
                    V::Bytes(b) => b.len(),
                    V::List(l) => l.len(),
                    V::Map(m) => m.pairs.len(),
                    _ => unreachable!(),
                };
                st.push(V::Int(n as i64));
            }
            Op::StrM(i, pos) => {
                let np = STR_METHODS[i as usize].params.len();
                let args = st.split_off(st.len() - np);
                let V::Str(s) = st.pop().unwrap() else {
                    unreachable!()
                };
                let name = STR_METHODS[i as usize].name;
                match str_method(name, &s, &args) {
                    Ok(v) => self.procs[pid].as_mut().unwrap().stack.push(v),
                    // As the native code: a bad `s.byte(i)` points at `i`.
                    Err(m) if name == "byte" => {
                        let w = self.at(pos, &m);
                        return Err(format!("{m}{w}"));
                    }
                    Err(m) => return Err(format!("{m}{}", self.in_fn(pid))),
                }
            }
            Op::BytesM(i, pos) => {
                let np = BYTES_METHODS[i as usize].params.len();
                let args = st.split_off(st.len() - np);
                let V::Bytes(b) = st.pop().unwrap() else {
                    unreachable!()
                };
                let name = BYTES_METHODS[i as usize].name;
                match bytes_method(name, &b, &args) {
                    Ok(v) => self.procs[pid].as_mut().unwrap().stack.push(v),
                    Err(m)
                        if name == "byte"
                            || name == "records"
                            || fixed_read(name).is_some()
                            || name.starts_with("$oob") =>
                    {
                        let w = self.at(pos, &m);
                        return Err(format!("{m}{w}"));
                    }
                    Err(m) => return Err(format!("{m}{}", self.in_fn(pid))),
                }
            }
            Op::IntM(i) => {
                let V::Int(n) = st.pop().unwrap() else {
                    unreachable!()
                };
                st.push(match INT_METHODS[i as usize].name {
                    "to_decimal" => V::Dec(Dec::from_int(n)),
                    _ => V::Float(n as f64),
                });
            }
            Op::DecM(i, pos) => {
                let m = &DEC_METHODS[i as usize];
                let args = st.split_off(st.len() - m.params.len());
                let V::Dec(d) = st.pop().unwrap() else {
                    unreachable!()
                };
                match dec_method(m.name, d, &args) {
                    Some(v) => self.procs[pid].as_mut().unwrap().stack.push(v),
                    None => {
                        let m = "Decimal overflow: the result needs more than 38 digits";
                        return Err(format!("{m}{}", self.at(pos, m)));
                    }
                }
            }
            Op::FloatM(i) => {
                let m = &FLOAT_METHODS[i as usize];
                let args = st.split_off(st.len() - m.params.len());
                let V::Float(x) = st.pop().unwrap() else {
                    unreachable!()
                };
                st.push(float_method(m.name, x, &args));
            }
            Op::MkList(k) => {
                let items = st.split_off(st.len() - k as usize);
                st.push(V::List(shared(items)));
            }
            Op::MkStruct(perm) => {
                let vals = st.split_off(st.len() - perm.len());
                let mut fields = vec![V::Unit; perm.len()];
                for (v, &fi) in vals.into_iter().zip(perm.iter()) {
                    fields[fi as usize] = v;
                }
                st.push(V::Struct(shared(fields)));
            }
            Op::Field(i) => {
                let V::Struct(s) = st.pop().unwrap() else {
                    unreachable!()
                };
                st.push(s[i as usize].clone());
            }
            Op::Index(_) if matches!(st[st.len() - 2], V::Map(_)) => {
                let k = MKey::of(&st.pop().unwrap());
                let V::Map(m) = st.pop().unwrap() else {
                    unreachable!()
                };
                st.push(m.get(&k).cloned().unwrap_or(V::None));
            }
            Op::MkMap(n) => {
                let flat = st.split_off(st.len() - 2 * n as usize);
                let mut m = MapV::default();
                for kv in flat.chunks(2) {
                    *m.slot(MKey::of(&kv[0])) = kv[1].clone();
                }
                st.push(V::Map(Rc::new(m)));
            }
            Op::MapHas => {
                let k = MKey::of(&st.pop().unwrap());
                let V::Map(m) = st.pop().unwrap() else {
                    unreachable!()
                };
                st.push(V::Bool(m.at.contains_key(&k)));
            }
            Op::MapKeys | Op::MapValues => {
                let V::Map(m) = st.pop().unwrap() else {
                    unreachable!()
                };
                let keys = matches!(op, Op::MapKeys);
                let items = m
                    .pairs
                    .iter()
                    .map(|(k, v)| if keys { k.value() } else { v.clone() })
                    .collect();
                st.push(V::List(shared(items)));
            }
            Op::RemovePath(slot, steps) => {
                let k = MKey::of(&st.pop().unwrap());
                let nidx = steps
                    .iter()
                    .filter(|s| matches!(s, PStep::Index(_)))
                    .count();
                let idx = st.split_off(st.len() - nidx);
                let root = &mut st[base + slot as usize];
                let mut removed = false;
                let r = write_path(root, &steps, &idx, |t| {
                    if let V::Map(m) = t {
                        removed = Rc::make_mut(m).remove(&k);
                    }
                });
                if let Err((pos, i, n)) = r {
                    return Err(self.out_of_bounds(pos, i, n));
                }
                self.procs[pid]
                    .as_mut()
                    .unwrap()
                    .stack
                    .push(V::Bool(removed));
            }
            Op::ListRead(i) => {
                let tool = &crate::check::LIST_TOOLS[i as usize];
                let args = st.split_off(st.len() - tool.params.len());
                let V::List(l) = st.pop().unwrap() else {
                    unreachable!()
                };
                st.push(list_read(tool.name, &l, &args)?);
            }
            Op::ListEdit(i, slot, steps) => {
                let tool = &crate::check::LIST_TOOLS[i as usize];
                let args = st.split_off(st.len() - tool.params.len());
                let nidx = steps
                    .iter()
                    .filter(|s| matches!(s, PStep::Index(_)))
                    .count();
                let idx = st.split_off(st.len() - nidx);
                let root = &mut st[base + slot as usize];
                let mut gives = Ok(V::Unit);
                let r = write_path(root, &steps, &idx, |t| {
                    if let V::List(l) = t {
                        gives = list_edit(tool.name, &mut Rc::make_mut(l).0, args);
                    }
                });
                if let Err((pos, i, n)) = r {
                    return Err(self.out_of_bounds(pos, i, n));
                }
                self.procs[pid].as_mut().unwrap().stack.push(gives?);
            }
            Op::Index(pos) => {
                let V::Int(i) = st.pop().unwrap() else {
                    unreachable!()
                };
                let V::List(l) = st.pop().unwrap() else {
                    unreachable!()
                };
                if i < 0 || i as usize >= l.len() {
                    return Err(self.out_of_bounds(pos, i, l.len()));
                }
                st.push(l[i as usize].clone());
            }
            Op::Give(slot) => st[base + slot as usize] = V::Unit,
            Op::GivePath(slot, steps) => {
                let root = &mut st[base + slot as usize];
                let _ = write_path(root, &steps, &[], |t| *t = V::Unit);
            }
            Op::StorePath(slot, steps) => {
                let v = st.pop().unwrap();
                let nidx = steps
                    .iter()
                    .filter(|s| matches!(s, PStep::Index(_)))
                    .count();
                let idx = st.split_off(st.len() - nidx);
                let root = &mut st[base + slot as usize];
                if let Err((pos, i, n)) = write_path(root, &steps, &idx, |t| *t = v) {
                    return Err(self.out_of_bounds(pos, i, n));
                }
            }
            Op::TakePath(slot, steps) => {
                let nidx = steps
                    .iter()
                    .filter(|s| matches!(s, PStep::Index(_)))
                    .count();
                let idx = st.split_off(st.len() - nidx);
                let root = &mut st[base + slot as usize];
                let mut v = V::Unit;
                if let Err((pos, i, n)) =
                    write_path(root, &steps, &idx, |t| std::mem::swap(t, &mut v))
                {
                    return Err(self.out_of_bounds(pos, i, n));
                }
                // A cell the Map just added holds nothing yet.
                st.push(if matches!(v, V::Unit) { V::None } else { v });
            }
            Op::PushPath(slot, steps) => {
                let v = st.pop().unwrap();
                let nidx = steps
                    .iter()
                    .filter(|s| matches!(s, PStep::Index(_)))
                    .count();
                let idx = st.split_off(st.len() - nidx);
                let root = &mut st[base + slot as usize];
                let r = write_path(root, &steps, &idx, |t| {
                    if let V::List(l) = t {
                        Rc::make_mut(l).push(v);
                    }
                });
                if let Err((pos, i, n)) = r {
                    return Err(self.out_of_bounds(pos, i, n));
                }
                self.procs[pid].as_mut().unwrap().stack.push(V::Unit);
            }
            Op::ChanNew => {
                let id = self.new_chan();
                self.procs[pid].as_mut().unwrap().stack.push(V::Chan(id));
            }
            Op::ChanNewMax => {
                let V::Int(n) = st.pop().unwrap() else {
                    unreachable!()
                };
                if n < 1 {
                    return Err(format!(
                        "a channel's size must be at least 1, not {n} (`channel()` has no limit){}",
                        self.in_fn(pid)
                    ));
                }
                let id = self.new_chan();
                self.chans[id].max = n as usize;
                self.procs[pid].as_mut().unwrap().stack.push(V::Chan(id));
            }
            Op::ChanNamed(ty) => {
                let V::Str(name) = st.pop().unwrap() else {
                    unreachable!()
                };
                let id = match self.named.get(&*name) {
                    Some(&(id, t)) if t == ty => id,
                    Some(_) => {
                        return Err(format!(
                            "the channel named \"{name}\" carries another type of message{}",
                            self.in_fn(pid)
                        ))
                    }
                    None => {
                        let id = self.new_chan();
                        self.named.insert(name.to_string(), (id, ty));
                        id
                    }
                };
                self.procs[pid].as_mut().unwrap().stack.push(V::Chan(id));
            }
            Op::Send | Op::SendWithin => {
                let limit = match op {
                    Op::SendWithin => match st.last() {
                        Some(V::Int(ms)) => Some(*ms),
                        _ => unreachable!(),
                    },
                    _ => None,
                };
                let under = if limit.is_some() { 3 } else { 2 };
                let V::Chan(c) = st[st.len() - under] else {
                    unreachable!()
                };
                // When it gives up, and whether that's now.
                let at = limit.map(|ms| {
                    let now = (self.now)();
                    let at = *p.deadline.get_or_insert(now.saturating_add(ms.max(0)));
                    (at, now >= at)
                });
                let ch = &mut self.chans[c];
                if ch.closed {
                    return Err(format!("send on a closed channel{}", self.in_fn(pid)));
                }
                let full = ch.max > 0 && ch.q.len() >= ch.max;
                if full && !at.is_some_and(|(_, over)| over) {
                    // Full: wait for room, then run this instruction again.
                    // Woken, but the room was taken meanwhile: it keeps the
                    // place it had.
                    let place = *p.send_place.get_or_insert_with(|| {
                        ch.next_place += 1;
                        ch.next_place
                    });
                    let i = ch.senders.partition_point(|&(n, _)| n < place);
                    if ch.senders.get(i) != Some(&(place, pid)) {
                        ch.senders.insert(i, (place, pid));
                    }
                    if let Some((at, _)) = at {
                        if !self.timers.iter().any(|t| t.1 == pid) {
                            self.timers.push((at, pid, c));
                        }
                    }
                    p.frames.last_mut().unwrap().pc = pc;
                    return Ok(Stop::Park);
                }
                p.send_place = None;
                if limit.is_some() {
                    st.pop();
                    p.deadline = None;
                    self.timers.retain(|t| t.1 != pid);
                }
                let v = st.pop().unwrap();
                st.pop();
                if limit.is_some() {
                    st.push(V::Bool(!full));
                    if full {
                        ch.senders.retain(|&(_, w)| w != pid);
                        return Ok(Stop::Go);
                    }
                } else {
                    st.push(V::Unit);
                }
                ch.q.push_back(v);
                while let Some(w) = self.chans[c].waiters.pop_front() {
                    if self.procs[w].is_some() {
                        self.ready.push_back(w);
                        self.leave_select(w);
                        break;
                    }
                }
            }
            Op::Recv => {
                let V::Chan(c) = st.last().cloned().unwrap() else {
                    unreachable!()
                };
                let ch = &mut self.chans[c];
                if let Some(v) = ch.q.pop_front() {
                    st.pop();
                    st.push(v);
                    Self::room(ch, &mut self.ready);
                } else if ch.closed {
                    st.pop();
                    st.push(V::None);
                } else {
                    // Wait, then run this instruction again.
                    ch.waiters.push_back(pid);
                    p.frames.last_mut().unwrap().pc = pc;
                    return Ok(Stop::Park);
                }
            }
            Op::ReceivedValue => {
                let V::Struct(r) = st.pop().unwrap() else {
                    unreachable!()
                };
                st.push(r.get(1).cloned().unwrap_or(V::None));
            }
            Op::RecvWithin => {
                let V::Int(ms) = st[st.len() - 1] else {
                    unreachable!()
                };
                let V::Chan(c) = st[st.len() - 2] else {
                    unreachable!()
                };
                let now = (self.now)();
                let at = *p.deadline.get_or_insert(now.saturating_add(ms.max(0)));
                let ch = &mut self.chans[c];
                let got = if let Some(v) = ch.q.pop_front() {
                    Self::room(ch, &mut self.ready);
                    Some(received(0, Some(v)))
                } else if ch.closed || now >= at {
                    ch.waiters.retain(|&w| w != pid);
                    Some(received(if ch.closed { 2 } else { 1 }, None))
                } else {
                    None
                };
                match got {
                    Some(v) => {
                        st.pop();
                        st.pop();
                        st.push(v);
                        p.deadline = None;
                        self.timers.retain(|t| t.1 != pid);
                    }
                    None => {
                        // Wait, then run this instruction again.
                        if !ch.waiters.contains(&pid) {
                            ch.waiters.push_back(pid);
                        }
                        if !self.timers.iter().any(|t| t.1 == pid) {
                            self.timers.push((at, pid, c));
                        }
                        p.frames.last_mut().unwrap().pc = pc;
                        return Ok(Stop::Park);
                    }
                }
            }
            Op::Select(count, limited) => {
                let first = st.len() - count as usize - usize::from(limited);
                let chans: Vec<usize> = (st[first..].iter())
                    .filter_map(|v| match v {
                        V::Chan(c) => Some(*c),
                        _ => None,
                    })
                    .collect();
                let at = match (limited, st.last()) {
                    (true, Some(V::Int(ms))) => {
                        let now = (self.now)();
                        let at = p.deadline.get_or_insert(now.saturating_add((*ms).max(0)));
                        Some((*at, now >= *at))
                    }
                    _ => None,
                };
                let mut chosen = None;
                for (i, &c) in chans.iter().enumerate() {
                    let ch = &mut self.chans[c];
                    if let Some(v) = ch.q.pop_front() {
                        Self::room(ch, &mut self.ready);
                        chosen = Some((i, v));
                    } else if ch.closed {
                        chosen = Some((i, V::None));
                    }
                    if chosen.is_some() {
                        break;
                    }
                }
                if chosen.is_none() && at.is_some_and(|(_, late)| late) {
                    chosen = Some((chans.len(), V::None));
                }
                for &c in &chans {
                    self.chans[c].waiters.retain(|&w| w != pid);
                }
                self.timers.retain(|t| t.1 != pid);
                let Some((i, v)) = chosen else {
                    // Wait, then run this instruction again.
                    for &c in &chans {
                        self.chans[c].waiters.push_back(pid);
                    }
                    if let Some((at, _)) = at {
                        self.timers.push((at, pid, chans[0]));
                    }
                    p.select = chans;
                    p.frames.last_mut().unwrap().pc = pc;
                    return Ok(Stop::Park);
                };
                p.got = v;
                p.deadline = None;
                p.select.clear();
                st.truncate(first);
                st.push(V::Int(i as i64));
                // It may have been woken for a message of another channel:
                // that's for the next in line there.
                for c in chans {
                    if !self.chans[c].q.is_empty() {
                        if let Some(w) = self.chans[c].waiters.pop_front() {
                            self.ready.push_back(w);
                            self.leave_select(w);
                        }
                    }
                }
            }
            Op::SelectGot => st.push(std::mem::replace(&mut p.got, V::None)),
            Op::Close => {
                let V::Chan(c) = st.pop().unwrap() else {
                    unreachable!()
                };
                st.push(V::Unit);
                self.close_chan(c);
            }
            Op::Spawn(g, argc, handle) => {
                let args = st.split_off(st.len() - argc as usize);
                let h = self.spawn(pid, g, args, handle);
                if let Some(h) = h {
                    self.procs[pid].as_mut().unwrap().stack.push(V::Chan(h));
                }
            }
            Op::SpawnInd(argc) => {
                let f = st.pop().unwrap();
                let mut args = st.split_off(st.len() - argc as usize);
                let g = func_of(&f, &mut args);
                self.spawn(pid, g, args, false);
            }
            Op::JsonEnc(t, reveal) => {
                let v = st.pop().unwrap();
                let mut s = String::new();
                let hide = Hide {
                    hidden: &self.p.hidden,
                    reveal,
                };
                json_encode(&v, &t, &self.p.structs, &hide, &mut s);
                self.procs[pid]
                    .as_mut()
                    .unwrap()
                    .stack
                    .push(V::Str(s.into()));
            }
            Op::JsonDec(what) => {
                let (t, places, strict) = &*what;
                let values = st.split_off(st.len() - places.len());
                let defaults: Defaults = places.iter().copied().zip(values).collect();
                let V::Str(s) = st.pop().unwrap() else {
                    unreachable!()
                };
                let mut r = Rd {
                    b: s.as_bytes(),
                    i: 0,
                    depth: 0,
                    strict: *strict,
                };
                let v = match json_decode(&mut r, t, &self.p.structs, &defaults) {
                    Some(v) => {
                        r.ws();
                        if r.i == r.b.len() {
                            v
                        } else {
                            V::None
                        }
                    }
                    None => V::None,
                };
                self.procs[pid].as_mut().unwrap().stack.push(v);
            }
        }
        Ok(Stop::Go)
    }
}

/// Walks `steps` from `root` (copying shared values on the way) and applies `f`.
/// Err((position, index, length)) if an index is out of bounds.
fn write_path(
    root: &mut V,
    steps: &[PStep],
    idx: &[V],
    f: impl FnOnce(&mut V),
) -> Result<(), (u32, i64, usize)> {
    let mut cur = root;
    let mut k = 0;
    for s in steps {
        cur = match (s, cur) {
            (PStep::Field(i), V::Struct(fields)) => &mut Rc::make_mut(fields)[*i as usize],
            (PStep::Index(_), V::Map(m)) => {
                // `m[k] = v`: the key's cell, added when missing.
                let key = MKey::of(&idx[k]);
                k += 1;
                Rc::make_mut(m).slot(key)
            }
            (PStep::Index(pos), V::List(items)) => {
                let V::Int(i) = idx[k] else { unreachable!() };
                k += 1;
                if i < 0 || i as usize >= items.len() {
                    return Err((*pos, i, items.len()));
                }
                &mut Rc::make_mut(items)[i as usize]
            }
            _ => unreachable!(),
        };
    }
    f(cur);
    Ok(())
}

fn binop(op: BinOp, l: V, r: V) -> Result<V, &'static str> {
    use BinOp::*;
    const DEC_OVERFLOW: &str = "Decimal overflow: the result needs more than 38 digits";
    Ok(match (l, r) {
        (V::Dec(a), V::Dec(b)) => {
            let o = a.cmp(b);
            match op {
                Add => V::Dec(a.add(b).ok_or(DEC_OVERFLOW)?),
                Sub => V::Dec(a.sub(b).ok_or(DEC_OVERFLOW)?),
                Mul => V::Dec(a.mul(b).ok_or(DEC_OVERFLOW)?),
                Div => V::Dec(a.div(b).map_err(|e| match e {
                    DivError::DivZero => "division by zero",
                    DivError::Overflow => DEC_OVERFLOW,
                })?),
                Eq => V::Bool(o.is_eq()),
                Ne => V::Bool(o.is_ne()),
                Lt => V::Bool(o.is_lt()),
                Le => V::Bool(o.is_le()),
                Gt => V::Bool(o.is_gt()),
                Ge => V::Bool(o.is_ge()),
                _ => unreachable!(),
            }
        }
        (V::Float(a), V::Float(b)) => match op {
            Add => V::Float(a + b),
            Sub => V::Float(a - b),
            Mul => V::Float(a * b),
            Div => V::Float(a / b),
            Eq => V::Bool(a == b),
            Ne => V::Bool(a != b),
            Lt => V::Bool(a < b),
            Le => V::Bool(a <= b),
            Gt => V::Bool(a > b),
            Ge => V::Bool(a >= b),
            _ => unreachable!(),
        },
        (V::Int(a), V::Int(b)) => match op {
            Add => V::Int(a.checked_add(b).ok_or("integer overflow")?),
            WrapAdd => V::Int(a.wrapping_add(b)),
            WrapSub => V::Int(a.wrapping_sub(b)),
            WrapMul => V::Int(a.wrapping_mul(b)),
            Sub => V::Int(a.checked_sub(b).ok_or("integer overflow")?),
            Mul => V::Int(a.checked_mul(b).ok_or("integer overflow")?),
            Div => {
                if b == 0 {
                    return Err("division by zero");
                }
                V::Int(a.checked_div(b).ok_or("integer overflow")?)
            }
            Rem => {
                if b == 0 {
                    return Err("division by zero");
                }
                // As the native code: `Int.MIN % -1` is 0, not an overflow.
                V::Int(a.wrapping_rem(b))
            }
            Eq => V::Bool(a == b),
            Ne => V::Bool(a != b),
            Lt => V::Bool(a < b),
            Le => V::Bool(a <= b),
            Gt => V::Bool(a > b),
            Ge => V::Bool(a >= b),
            BitAnd => V::Int(a & b),
            BitOr => V::Int(a | b),
            BitXor => V::Int(a ^ b),
            // As the native code: 0 to 63, or the program stops.
            Shl | Shr if !(0..=63).contains(&b) => return Err("shift out of range"),
            Shl => V::Int(a << b),
            Shr => V::Int(a >> b),
            And | Or => unreachable!(),
        },
        (V::Str(a), V::Str(b)) => match op {
            Add => {
                let mut s = String::with_capacity(a.len() + b.len());
                s.push_str(&a);
                s.push_str(&b);
                V::Str(s.into())
            }
            Eq => V::Bool(a == b),
            Ne => V::Bool(a != b),
            Lt => V::Bool(a < b),
            Le => V::Bool(a <= b),
            Gt => V::Bool(a > b),
            Ge => V::Bool(a >= b),
            _ => unreachable!(),
        },
        (V::Bytes(a), V::Bytes(b)) => match op {
            Add => {
                let mut v = Vec::with_capacity(a.len() + b.len());
                v.extend_from_slice(&a);
                v.extend_from_slice(&b);
                V::Bytes(v.into())
            }
            Eq => V::Bool(a == b),
            Ne => V::Bool(a != b),
            Lt => V::Bool(a < b),
            Le => V::Bool(a <= b),
            Gt => V::Bool(a > b),
            Ge => V::Bool(a >= b),
            _ => unreachable!(),
        },
        (V::Bool(a), V::Bool(b)) => match op {
            Eq => V::Bool(a == b),
            Ne => V::Bool(a != b),
            _ => unreachable!(),
        },
        _ => unreachable!(),
    })
}

/// Takes out what is due at `now`: the earliest first, and those due together
/// in the order they came.
fn take_due<T>(waiting: &mut Vec<T>, now: i64, at: impl Fn(&T) -> i64) -> Vec<T> {
    if !waiting.iter().any(|w| at(w) <= now) {
        return Vec::new();
    }
    let (mut due, later): (Vec<T>, Vec<T>) = std::mem::take(waiting)
        .into_iter()
        .partition(|w| at(w) <= now);
    *waiting = later;
    due.sort_by_key(|w| at(w));
    due
}

/// A Float as BinX writes it (runtime/float.c, bx_fmt_float: the same rule).
fn fmt_float(x: f64) -> String {
    format!("{x:?}")
}

/// runtime/float.c's bx_float_syntax: [+-]digits[.digits][(e|E)[+-]digits].
fn float_syntax(p: &[u8]) -> bool {
    let n = p.len();
    let mut i = 0;
    if i < n && (p[i] == b'+' || p[i] == b'-') {
        i += 1;
    }
    let s = i;
    while i < n && p[i].is_ascii_digit() {
        i += 1;
    }
    let mut digits = i > s;
    if i < n && p[i] == b'.' {
        i += 1;
        let s = i;
        while i < n && p[i].is_ascii_digit() {
            i += 1;
        }
        digits |= i > s;
    }
    if !digits {
        return false;
    }
    if i < n && (p[i] == b'e' || p[i] == b'E') {
        i += 1;
        if i < n && (p[i] == b'+' || p[i] == b'-') {
            i += 1;
        }
        let s = i;
        while i < n && p[i].is_ascii_digit() {
            i += 1;
        }
        if i == s {
            return false;
        }
    }
    i == n
}

/// The finite Float `p` spells (already checked by float_syntax).
fn float_parse(p: &[u8]) -> Option<f64> {
    let x: f64 = std::str::from_utf8(p).ok()?.parse().ok()?;
    x.is_finite().then_some(x)
}

/// The Decimal methods, as runtime/decimal.c implements them. None: the
/// result doesn't fit (the program stops).
fn dec_method(name: &str, d: Dec, a: &[V]) -> Option<V> {
    let places = || match a.first() {
        Some(V::Int(p)) => *p,
        _ => 0,
    };
    Some(match name {
        "round" => V::Dec(d.round_to(places(), 0)?),
        "round_even" => V::Dec(d.round_to(places(), 1)?),
        "trunc" => V::Dec(d.round_to(places(), 2)?),
        "floor" => V::Dec(d.round_to(places(), 3)?),
        "ceil" => V::Dec(d.round_to(places(), 4)?),
        "abs" => V::Dec(d.abs()),
        "places" => V::Int(d.scale as i64),
        "to_float" => V::Float(d.to_f64()),
        "to_int" => d.to_int().map_or(V::None, V::Int),
        _ => unreachable!("Decimal method {name}"),
    })
}

/// The Float methods, as runtime/float.c implements them.
fn float_method(name: &str, x: f64, a: &[V]) -> V {
    let arg = |i: usize| match &a[i] {
        V::Float(y) => *y,
        _ => unreachable!(),
    };
    match name {
        "abs" => V::Float(x.abs()),
        "sqrt" => V::Float(x.sqrt()),
        "floor" => V::Float(x.floor()),
        "ceil" => V::Float(x.ceil()),
        "round" => V::Float(x.round()),
        "trunc" => V::Float(x.trunc()),
        "min" => V::Float(x.min(arg(0))),
        "max" => V::Float(x.max(arg(0))),
        "multiply_add" => V::Float(x.mul_add(arg(0), arg(1))),
        "is_nan" => V::Bool(x.is_nan()),
        // The shortest text of the Float, read exactly (as runtime/decimal.c).
        "to_decimal" if x.is_finite() => Dec::parse(&fmt_float(x)).map_or(V::None, V::Dec),
        "to_decimal" => V::None,
        "to_int" => {
            if x >= -9223372036854775808.0 && x < 9223372036854775808.0 {
                V::Int(x as i64)
            } else {
                V::None
            }
        }
        "fixed" => {
            let V::Int(d) = a[0] else { unreachable!() };
            if !x.is_finite() {
                return V::Str(fmt_float(x).into());
            }
            V::Str(format!("{:.*}", d.clamp(0, 30) as usize, x).into())
        }
        _ => unreachable!("Float method {name}"),
    }
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// The string methods, as the C runtime implements them (byte positions).
/// The message for a bad `s.byte(i)` (the same text as the runtime's).
fn byte_message(i: i64, len: usize) -> String {
    match len {
        0 => format!("byte index out of bounds: the index is {i}, but there are no bytes"),
        1 => format!("byte index out of bounds: the index is {i}, but there is 1 byte (index 0)"),
        n => format!(
            "byte index out of bounds: the index is {i}, but there are {n} bytes (indexes 0 to {})",
            n - 1
        ),
    }
}

/// The order of two numbers, texts or Bytes, as runtime/list.c has it: every
/// NaN after the other Floats.
fn order(a: &V, b: &V) -> std::cmp::Ordering {
    match (a, b) {
        (V::Int(x), V::Int(y)) => x.cmp(y),
        (V::Float(x), V::Float(y)) => match (x.is_nan(), y.is_nan()) {
            (false, false) => x.total_cmp(y),
            (p, q) => p.cmp(&q),
        },
        (V::Dec(x), V::Dec(y)) => x.cmp(*y),
        (V::Str(x), V::Str(y)) => x.as_bytes().cmp(y.as_bytes()),
        (V::Bytes(x), V::Bytes(y)) => x.cmp(y),
        _ => unreachable!("checked: these have an order"),
    }
}

/// The list tools that only read (runtime/list.c).
fn list_read(name: &str, l: &[V], a: &[V]) -> Result<V, String> {
    let at = |v: &V| {
        l.iter().position(|x| match (x, v) {
            (V::Bool(p), V::Bool(q)) => p == q,
            (V::Float(p), V::Float(q)) => p == q,
            _ => order(x, v).is_eq(),
        })
    };
    Ok(match name {
        "contains" => V::Bool(at(&a[0]).is_some()),
        "find" => at(&a[0]).map_or(V::None, |i| V::Int(i as i64)),
        "first" => l.first().cloned().unwrap_or(V::None),
        "last" => l.last().cloned().unwrap_or(V::None),
        "to_bytes" => V::Bytes(as_bytes(l).into()),
        _ => {
            let (V::Int(from), V::Int(to)) = (&a[0], &a[1]) else {
                unreachable!("checked: Ints")
            };
            if *from < 0 || to < from || *to > l.len() as i64 {
                return Err("list slice out of range".into());
            }
            V::List(shared(l[*from as usize..*to as usize].to_vec()))
        }
    })
}

/// The items of a List[Byte].
fn as_bytes(l: &[V]) -> Vec<u8> {
    let byte = |x: &V| match x {
        V::Int(n) => *n as u8,
        _ => unreachable!("checked: bytes"),
    };
    l.iter().map(byte).collect()
}

/// The ones that change the list.
fn list_edit(name: &str, l: &mut Vec<V>, mut a: Vec<V>) -> Result<V, String> {
    let n = match a.first() {
        Some(V::Int(n)) => *n,
        _ => 0,
    };
    match name {
        "sort" => l.sort_by(order),
        "$sort_by" => {
            let Some(V::List(keys)) = a.pop() else {
                unreachable!("written by lists.rs")
            };
            let mut at: Vec<usize> = (0..l.len()).collect();
            // (-0.0 and 0.0 are the same key.)
            let key = |i: usize| match &keys[i] {
                V::Float(f) => V::Float(f + 0.0),
                k => k.clone(),
            };
            at.sort_by(|&x, &y| order(&key(x), &key(y)));
            *l = at.into_iter().map(|i| l[i].clone()).collect();
        }
        "reverse" => l.reverse(),
        "append" | "$append_bytes" => match a.pop() {
            Some(V::Bytes(b)) => l.extend(b.iter().map(|x| V::Int(*x as i64))),
            Some(V::List(more)) => l.extend(more.iter().cloned()),
            _ => unreachable!("checked: a list or Bytes"),
        },
        "pop" => return Ok(l.pop().unwrap_or(V::None)),
        _ if name.starts_with("push_int") || name.starts_with("set_int") => {
            let Some(V::Int(number)) = a.pop() else {
                unreachable!("checked: a number")
            };
            let (what, kind) = name.split_once('_').expect("push_ or set_");
            let (width, big, _) = fixed_read(kind).expect("a width");
            let bits = 8 * width as u32;
            if what == "set" && (n < 0 || n > l.len() as i64 - width as i64) {
                return Err(write_message(n, width, l.len()));
            }
            // Signed or not: what fits in that many bytes.
            if width < 8 && !(-(1i64 << (bits - 1))..1i64 << bits).contains(&number) {
                return Err(format!("{number} doesn't fit in {width} bytes"));
            }
            let mut bytes: Vec<V> = (0..width)
                .map(|i| V::Int(number >> (8 * i) & 255))
                .collect();
            if big {
                bytes.reverse();
            }
            if what == "push" {
                l.extend(bytes);
            } else {
                l.splice(n as usize..n as usize + width, bytes);
            }
        }
        "insert" => {
            if n < 0 || n > l.len() as i64 {
                return Err("no such position to insert at".into());
            }
            l.insert(n as usize, a.pop().expect("an item"));
        }
        "remove_at" => {
            if n < 0 || n >= l.len() as i64 {
                return Err("no item at that position to remove".into());
            }
            return Ok(l.remove(n as usize));
        }
        _ => {
            if n < 0 {
                return Err("a list can't keep a negative number of items".into());
            }
            l.truncate(n as usize);
        }
    }
    Ok(V::Unit)
}

fn str_method(name: &str, s: &str, a: &[V]) -> Result<V, String> {
    let st = |i: usize| match &a[i] {
        V::Str(x) => x.clone(),
        _ => unreachable!(),
    };
    let int = |i: usize| match &a[i] {
        V::Int(x) => *x,
        _ => unreachable!(),
    };
    Ok(match name {
        "starts_with" => V::Bool(s.as_bytes().starts_with(st(0).as_bytes())),
        "ends_with" => V::Bool(s.as_bytes().ends_with(st(0).as_bytes())),
        "contains" => V::Bool(s.contains(&*st(0))),
        "find" => place(s.as_bytes(), st(0).as_bytes(), 0)?,
        "$find_from" => place(s.as_bytes(), st(0).as_bytes(), int(1))?,
        n if n.contains("find_any") => first_place(s.as_bytes(), n, a)?,
        "find_last" => last_place(s.as_bytes(), st(0).as_bytes()),
        "byte" => {
            let i = int(0);
            let b = s.as_bytes();
            if i < 0 || i as usize >= b.len() {
                return Err(byte_message(i, b.len()));
            }
            V::Int(b[i as usize] as i64)
        }
        "slice" => {
            let (start, end) = (int(0), int(1));
            let b = s.as_bytes();
            if start < 0 || end < start || end as usize > b.len() {
                return Err("string slice out of range".into());
            }
            let (st_, en) = (start as usize, end as usize);
            if !s.is_char_boundary(st_) || !s.is_char_boundary(en) {
                return Err("string slice would cut a character in half".into());
            }
            V::Str(s[st_..en].into())
        }
        "split" => {
            let sep = st(0);
            let parts: Vec<V> = if sep.is_empty() {
                vec![V::Str(s.into())]
            } else {
                s.split(&*sep).map(|p| V::Str(p.into())).collect()
            };
            V::List(shared(parts))
        }
        "trim" | "trim_start" | "trim_end" => {
            let b = s.as_bytes();
            let (mut i, mut j) = (0, b.len());
            while name != "trim_end" && i < j && is_space(b[i]) {
                i += 1;
            }
            while name != "trim_start" && j > i && is_space(b[j - 1]) {
                j -= 1;
            }
            V::Str(s[i..j].into())
        }
        "to_bytes" => V::Bytes(s.as_bytes().into()),
        "lower" => V::Str(s.to_ascii_lowercase().into()),
        "upper" => V::Str(s.to_ascii_uppercase().into()),
        "replace" => {
            let from = st(0);
            if from.is_empty() {
                V::Str(s.into())
            } else {
                V::Str(s.replace(&*from, &st(1)).into())
            }
        }
        "repeat" => {
            let n = int(0).max(0);
            if (s.len() as i64).checked_mul(n).is_none() {
                return Err("this text would be too long".into());
            }
            fits(s.len() as i64 * n, "this text")?;
            V::Str(s.repeat(n as usize).into())
        }
        "pad_left" | "pad_right" => {
            let missing = int(0).saturating_sub(s.chars().count() as i64).max(0);
            let fill = st(1);
            if missing > isize::MAX as i64 / fill.len().max(1) as i64 {
                return Err("this text would be too long".into());
            }
            fits(missing.saturating_mul(fill.len() as i64), "this text")?;
            let fill: String = fill.chars().cycle().take(missing as usize).collect();
            V::Str(
                if name == "pad_left" {
                    fill + s
                } else {
                    s.to_string() + &fill
                }
                .into(),
            )
        }
        "to_decimal" => Dec::parse(s.trim_matches(|c: char| c.is_ascii() && is_space(c as u8)))
            .map_or(V::None, V::Dec),
        "to_float" => {
            let b = s.as_bytes();
            let (mut i, mut n) = (0, b.len());
            while i < n && is_space(b[i]) {
                i += 1;
            }
            while n > i && is_space(b[n - 1]) {
                n -= 1;
            }
            let p = &b[i..n];
            match float_syntax(p).then(|| float_parse(p)).flatten() {
                Some(x) => V::Float(x),
                None => V::None,
            }
        }
        "to_int" => {
            let b = s.as_bytes();
            let (mut i, mut n) = (0, b.len());
            while i < n && is_space(b[i]) {
                i += 1;
            }
            while n > i && is_space(b[n - 1]) {
                n -= 1;
            }
            let mut neg = false;
            if i < n && (b[i] == b'-' || b[i] == b'+') {
                neg = b[i] == b'-';
                i += 1;
            }
            if i == n {
                return Ok(V::None);
            }
            let mut v: u64 = 0;
            for &c in &b[i..n] {
                if !c.is_ascii_digit() {
                    return Ok(V::None);
                }
                v = match v
                    .checked_mul(10)
                    .and_then(|x| x.checked_add((c - b'0') as u64))
                {
                    Some(x) if x <= i64::MAX as u64 + 1 => x,
                    _ => return Ok(V::None),
                };
            }
            if !neg && v > i64::MAX as u64 {
                return Ok(V::None);
            }
            V::Int(if neg {
                0i64.wrapping_sub(v as i64)
            } else {
                v as i64
            })
        }
        _ => unreachable!("unknown string method {name}"),
    })
}

// ---------------------------------------------------------------- JSON

fn json_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// The program's types: their names and fields, by index, and the text of
/// each case of the enums that have one (enums.rs).
struct Structs {
    all: Vec<(String, Vec<(String, Type)>)>,
    texts: Vec<Vec<String>>,
}

impl std::ops::Deref for Structs {
    type Target = [(String, Vec<(String, Type)>)];
    fn deref(&self) -> &Self::Target {
        &self.all
    }
}

/// What `dd`/`dump` needs to show your own types.
struct Tables<'a> {
    structs: &'a Structs,
    hidden: &'a [Vec<bool>],
    enums: &'a [Vec<usize>],
    interfaces: &'a std::collections::HashSet<usize>,
    /// How many values inside one another are shown (`dump_depth`).
    depth: usize,
}

/// `BINX_DUMP_DEPTH`, 1 to 1000: how many values inside one another `dump`
/// shows, 100 unless it's set. As runtime/dump.c.
fn dump_depth() -> usize {
    let Some(v) = std::env::var("BINX_DUMP_DEPTH")
        .ok()
        .filter(|v| !v.is_empty())
    else {
        return 100;
    };
    match v.parse() {
        Ok(n @ 1..=1000) => n,
        _ => {
            eprintln!("panic: BINX_DUMP_DEPTH must be a whole number from 1 to 1000, like BINX_DUMP_DEPTH=5");
            std::process::exit(101)
        }
    }
}

/// `dd`/`dump` text of a value: the same as runtime/dump.c. A struct, list
/// or map that fits in 80 columns from `indent` stays on one line
/// (`compact`: always), else gets one indented line per item.
fn dump_fmt(v: &V, t: &Type, tb: &Tables, indent: usize, compact: bool, out: &mut String) {
    match (t, v) {
        (Type::Chan(_), _) => out.push_str("<channel>"),
        (Type::Proc, _) => out.push_str("<process>"),
        (Type::Func(..), _) => out.push_str("<function>"),
        (_, V::None) | (Type::Never, _) => out.push_str("none"),
        (Type::Opt(inner), v) => dump_fmt(v, inner, tb, indent, compact, out),
        (Type::Int, V::Int(n)) => out.push_str(&n.to_string()),
        (Type::Bool, V::Bool(b)) => out.push_str(if *b { "true" } else { "false" }),
        (Type::Float, V::Float(x)) => out.push_str(&fmt_float(*x)),
        (Type::Decimal, V::Dec(d)) => out.push_str(&d.to_string()),
        (Type::Str, V::Str(s)) => dump_quote(s, out),
        (Type::Bytes, V::Bytes(b)) => dump_bytes(b, out),
        (Type::List(item), V::List(l)) if **item == Type::Byte => dump_bytes(&as_bytes(l), out),
        (Type::Enum(eid), V::Struct(vals)) => {
            // A case value holds its position in the enum first.
            let V::Int(tag) = vals[0] else { unreachable!() };
            // A failure by itself, `dump(NotFound("x"))`, is of a type with one
            // case, and says 1, as in the results that have `ok` before it.
            let cases = &tb.enums[*eid];
            let sid = cases[(tag as usize).min(cases.len() - 1)];
            let (name, fields) = &tb.structs[sid];
            if tb.interfaces.contains(eid) {
                return dump_fmt(&vals[1], &fields[0].1, tb, indent, compact, out);
            }
            if fields.is_empty() {
                out.push_str(name);
                return;
            }
            let payload = V::Struct(shared(vals[1..].to_vec()));
            dump_fmt(&payload, &Type::Struct(sid), tb, indent, compact, out);
        }
        (Type::Struct(_) | Type::List(_) | Type::Map(..), _) => {
            // Each level is indented by 2 more, from 2.
            if indent / 2 > tb.depth {
                out.push_str(&match (t, v) {
                    (Type::Struct(sid), _) if tb.structs[*sid].1.is_empty() => {
                        format!("{} {{}}", tb.structs[*sid].0)
                    }
                    (Type::Struct(sid), _) => format!("{} {{ ... }}", tb.structs[*sid].0),
                    (_, V::List(l)) if l.is_empty() => "[]".to_string(),
                    (_, V::List(_)) => "[...]".to_string(),
                    (_, V::Map(m)) if m.pairs.is_empty() => "{}".to_string(),
                    _ => "{...}".to_string(),
                });
                return;
            }
            if compact {
                dump_composite(v, t, tb, indent, false, out);
                return;
            }
            let mut one = String::new();
            dump_composite(v, t, tb, indent, false, &mut one);
            if indent + one.len() <= 80 {
                out.push_str(&one);
            } else {
                dump_composite(v, t, tb, indent, true, out);
            }
        }
        _ => out.push_str("<value>"),
    }
}

/// `<3 bytes: 48 69 21>`; after 32 bytes, how many more there are.
/// As runtime/dump.c.
fn dump_bytes(b: &[u8], out: &mut String) {
    use std::fmt::Write;
    let _ = write!(
        out,
        "<{} byte{}",
        b.len(),
        if b.len() == 1 { "" } else { "s" }
    );
    for (i, x) in b.iter().take(32).enumerate() {
        out.push_str(if i == 0 { ": " } else { " " });
        let _ = write!(out, "{x:02x}");
    }
    if b.len() > 32 {
        let _ = write!(out, " … {} more", b.len() - 32);
    }
    out.push('>');
}

/// Where `word` is first, from `from` on.
fn place(text: &[u8], word: &[u8], from: i64) -> Result<V, String> {
    begin_inside(text, from, "find")?;
    if word.is_empty() {
        return Ok(V::Int(from));
    }
    let from = from as usize;
    let at = text[from..].windows(word.len()).position(|w| w == word);
    Ok(at.map_or(V::None, |i| V::Int((from + i) as i64)))
}

fn begin_inside(text: &[u8], from: i64, who: &str) -> Result<(), String> {
    if from >= 0 && from as usize <= text.len() {
        return Ok(());
    }
    Err(format!(
        "`{who}` can't begin at byte {from}: there {} {} byte{}",
        if text.len() == 1 { "is" } else { "are" },
        text.len(),
        if text.len() == 1 { "" } else { "s" }
    ))
}

/// `find_any`, `find_any_ignoring_case`, and both with a place to begin
/// (`$find_any_from`): where the first of several words begins.
fn first_place(text: &[u8], method: &str, a: &[V]) -> Result<V, String> {
    let V::List(words) = &a[0] else {
        unreachable!()
    };
    let from = match a.get(1) {
        Some(V::Int(n)) => *n,
        _ => 0,
    };
    let who = method.trim_start_matches('$').trim_end_matches("_from");
    begin_inside(text, from, who)?;
    let any_case = who.ends_with("case");
    for at in from as usize..=text.len() {
        for w in words.iter() {
            let V::Str(w) = w else { unreachable!() };
            let here = text.get(at..at + w.len());
            if here.is_some_and(|t| {
                t == w.as_bytes() || any_case && t.eq_ignore_ascii_case(w.as_bytes())
            }) {
                return Ok(V::Int(at as i64));
            }
        }
    }
    Ok(V::None)
}

/// Where `word` is last.
fn last_place(text: &[u8], word: &[u8]) -> V {
    if word.is_empty() {
        return V::Int(text.len() as i64);
    }
    let at = text.windows(word.len()).rposition(|w| w == word);
    at.map_or(V::None, |i| V::Int(i as i64))
}

/// The methods of `Bytes`: `BYTES_METHODS`.
/// `int32_be` and the others: (width in bytes, big-endian, signed).
pub fn fixed_read(name: &str) -> Option<(usize, bool, bool)> {
    let (signed, rest) = match name.strip_prefix('u') {
        Some(r) => (false, r),
        None => (true, name),
    };
    let (bits, end) = rest.strip_prefix("int")?.split_once('_')?;
    let width = match bits {
        "16" => 2,
        "32" => 4,
        "64" if signed => 8,
        _ => return None,
    };
    let big = match end {
        "be" => true,
        "le" => false,
        _ => return None,
    };
    Some((width, big, signed))
}

/// The same for writing them over the bytes of a list.
fn write_message(at: i64, width: usize, len: usize) -> String {
    let have = match len {
        0 => "the list is empty".to_string(),
        1 => "the list has 1 byte (index 0)".to_string(),
        n => format!("the list has {n} bytes (indexes 0 to {})", n - 1),
    };
    format!("byte index out of bounds: writing {width} bytes from index {at}, but {have}")
}

/// Reading `width` bytes from `at` when they aren't all inside: the same
/// message as the compiled runtime's.
fn read_message(at: i64, width: usize, len: usize) -> String {
    let have = match len {
        0 => "there are no bytes".to_string(),
        1 => "there is 1 byte (index 0)".to_string(),
        n => format!("there are {n} bytes (indexes 0 to {})", n - 1),
    };
    format!("byte index out of bounds: reading {width} bytes from index {at}, but {have}")
}

fn bytes_method(name: &str, b: &[u8], a: &[V]) -> Result<V, String> {
    let int = |i: usize| match &a[i] {
        V::Int(x) => *x,
        _ => unreachable!(),
    };
    if let Some((width, big, signed)) = fixed_read(name) {
        let at = int(0);
        if at < 0 || at > b.len() as i64 - width as i64 {
            return Err(read_message(at, width, b.len()));
        }
        let mut v: u64 = 0;
        for k in 0..width {
            let byte = b[at as usize + if big { k } else { width - 1 - k }];
            v = (v << 8) | byte as u64;
        }
        let bits = 64 - 8 * width as u32;
        let n = if signed && bits > 0 {
            ((v << bits) as i64) >> bits
        } else {
            v as i64
        };
        return Ok(V::Int(n));
    }
    Ok(match name {
        "byte" => {
            let i = int(0);
            if i < 0 || i as usize >= b.len() {
                return Err(byte_message(i, b.len()));
            }
            V::Int(b[i as usize] as i64)
        }
        "$oob_byte" => return Err(byte_message(int(0), int(1) as usize)),
        "$oob_read" => return Err(read_message(int(0), int(1) as usize, int(2) as usize)),
        "records" => {
            let size = int(0);
            if size < 1 {
                return Err(format!("record size must be at least 1, but it is {size}"));
            }
            let recs: Vec<V> = b
                .chunks_exact(size as usize)
                .map(|r| V::Bytes(r.into()))
                .collect();
            V::List(shared(recs))
        }
        "slice" => {
            let (x, y) = (int(0), int(1));
            if x < 0 || y < x || y as usize > b.len() {
                return Err(format!(
                    "bytes slice out of range: {x} to {y}, but there are {} bytes",
                    b.len()
                ));
            }
            V::Bytes(b[x as usize..y as usize].into())
        }
        "find" => {
            let V::Bytes(n) = &a[0] else { unreachable!() };
            place(b, n, 0)?
        }
        n if n.contains("find_any") => first_place(b, n, a)?,
        "$find_from" => {
            let V::Bytes(n) = &a[0] else { unreachable!() };
            place(b, n, int(1))?
        }
        "find_last" => {
            let V::Bytes(n) = &a[0] else { unreachable!() };
            last_place(b, n)
        }
        "to_string" => match std::str::from_utf8(b) {
            Ok(t) => V::Str(t.into()),
            Err(_) => V::None,
        },
        "to_string_lossy" => V::Str(String::from_utf8_lossy(b).into()),
        "to_list" => V::List(shared(b.iter().map(|x| V::Int(*x as i64)).collect())),
        "hex" => {
            use std::fmt::Write;
            let mut t = String::with_capacity(b.len() * 2);
            for x in b {
                let _ = write!(t, "{x:02x}");
            }
            V::Str(t.into())
        }
        _ => unreachable!("checked: a Bytes method"),
    })
}

fn dump_quote(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\u{{{:x}}}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn dump_composite(v: &V, t: &Type, tb: &Tables, indent: usize, multi: bool, out: &mut String) {
    let sep = if multi { ",\n" } else { ", " };
    let pad = |out: &mut String, n: usize| out.extend(std::iter::repeat_n(' ', n));
    match (t, v) {
        (Type::Struct(sid), V::Struct(vals)) => {
            let (name, fields) = &tb.structs[*sid];
            out.push_str(name);
            if fields.is_empty() {
                out.push_str(" {}");
                return;
            }
            out.push_str(if multi { " {\n" } else { " { " });
            for (i, ((fname, ft), x)) in fields.iter().zip(vals.iter()).enumerate() {
                if multi {
                    pad(out, indent + 2);
                }
                out.push_str(fname);
                out.push_str(": ");
                if is_hidden(tb.hidden, *sid, i) {
                    out.push_str("[hidden]");
                } else {
                    dump_fmt(x, ft, tb, indent + 2, !multi, out);
                }
                if multi || i + 1 < fields.len() {
                    out.push_str(sep);
                }
            }
            if multi {
                pad(out, indent);
            }
            out.push_str(if multi { "}" } else { " }" });
        }
        (Type::List(item), V::List(l)) => {
            if l.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str(if multi { "[\n" } else { "[" });
            for (i, x) in l.iter().enumerate() {
                if multi {
                    pad(out, indent + 2);
                }
                dump_fmt(x, item, tb, indent + 2, !multi, out);
                if multi || i + 1 < l.len() {
                    out.push_str(sep);
                }
            }
            if multi {
                pad(out, indent);
            }
            out.push(']');
        }
        (Type::Map(_, vt), V::Map(m)) => {
            if m.pairs.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str(if multi { "{\n" } else { "{" });
            for (i, (k, x)) in m.pairs.iter().enumerate() {
                if multi {
                    pad(out, indent + 2);
                }
                match k {
                    MKey::S(s) => dump_quote(s, out),
                    MKey::I(n) => out.push_str(&n.to_string()),
                }
                out.push_str(": ");
                dump_fmt(x, vt, tb, indent + 2, !multi, out);
                if multi || i + 1 < m.pairs.len() {
                    out.push_str(sep);
                }
            }
            if multi {
                pad(out, indent);
            }
            out.push('}');
        }
        _ => out.push_str("<value>"),
    }
}

/// `#[Sensitive]` fields: which they are, and whether to write them as
/// they are (`json.encode_with_secrets`) or as "[hidden]".
struct Hide<'a> {
    hidden: &'a [Vec<bool>],
    reveal: bool,
}

fn is_hidden(hidden: &[Vec<bool>], sid: usize, i: usize) -> bool {
    hidden.get(sid).is_some_and(|h| h.get(i) == Some(&true))
}

/// A list, map or struct being written as JSON, and how far it got.
enum Open<'a> {
    List(&'a [V], &'a Type),
    Map(&'a MapV, &'a Type),
    Struct(&'a [V], usize),
}

/// Values may be nested without end (`next: Node?`), so those being written
/// are in a list instead of being calls inside one another.
fn json_encode<'a>(v: &'a V, t: &'a Type, structs: &'a Structs, hide: &Hide, out: &mut String) {
    let mut open: Vec<(Open, usize)> = Vec::new();
    let (mut v, mut t) = (v, t);
    loop {
        while let (Type::Opt(inner), false) = (t, matches!(v, V::None)) {
            t = inner;
        }
        match (t, v) {
            (Type::Int, V::Int(n)) => out.push_str(&n.to_string()),
            // JSON has no NaN or infinity.
            (Type::Float, V::Float(x)) if x.is_finite() => out.push_str(&fmt_float(*x)),
            (Type::Decimal, V::Dec(d)) => out.push_str(&d.to_string()),
            (Type::Bool, V::Bool(b)) => out.push_str(if *b { "true" } else { "false" }),
            (Type::Str, V::Str(s)) => json_str(s, out),
            (Type::List(item), V::List(l)) => {
                out.push('[');
                open.push((Open::List(l, item), 0));
            }
            (Type::Map(_, vt), V::Map(m)) => {
                out.push('{');
                open.push((Open::Map(m, vt), 0));
            }
            (Type::Enum(eid), V::Struct(vals)) => {
                let V::Int(tag) = vals[0] else { unreachable!() };
                json_str(&structs.texts[*eid][tag as usize], out);
            }
            (Type::Struct(sid), V::Struct(fields)) if check::is_time_struct(&structs[*sid].0) => {
                let (V::Int(ns), V::Int(off)) = (&fields[0], &fields[1]) else {
                    unreachable!()
                };
                out.push('"');
                out.push_str(&time_iso(*ns, *off));
                out.push('"');
            }
            (Type::Struct(sid), V::Struct(fields)) => {
                out.push('{');
                open.push((Open::Struct(fields, *sid), 0));
            }
            _ => out.push_str("null"),
        }
        // The next value of the innermost one; those with no more are closed.
        loop {
            let Some((o, i)) = open.last_mut() else {
                return;
            };
            let more = match o {
                Open::List(l, _) => *i < l.len(),
                Open::Map(m, _) => *i < m.pairs.len(),
                Open::Struct(_, sid) => *i < structs[*sid].1.len(),
            };
            if !more {
                out.push(if matches!(o, Open::List(..)) {
                    ']'
                } else {
                    '}'
                });
                open.pop();
                continue;
            }
            if *i > 0 {
                out.push(',');
            }
            let at = *i;
            *i += 1;
            match o {
                Open::List(l, item) => (v, t) = (&l[at], item),
                Open::Map(m, vt) => {
                    match &m.pairs[at].0 {
                        MKey::S(s) => json_str(s, out),
                        MKey::I(n) => out.push_str(&format!("\"{n}\"")),
                    }
                    out.push(':');
                    (v, t) = (&m.pairs[at].1, vt);
                }
                Open::Struct(fields, sid) => {
                    let (name, ft) = &structs[*sid].1[at];
                    json_str(name, out);
                    out.push(':');
                    if !hide.reveal && is_hidden(hide.hidden, *sid, at) {
                        out.push_str("\"[hidden]\"");
                        continue;
                    }
                    (v, t) = (&fields[at], ft);
                }
            }
            break;
        }
    }
}

struct Rd<'a> {
    b: &'a [u8],
    i: usize,
    depth: u32,
    /// A name the type doesn't have is a mistake.
    strict: bool,
}

impl Rd<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn lit(&mut self, w: &str) -> bool {
        if self.b[self.i..].starts_with(w.as_bytes()) {
            self.i += w.len();
            true
        } else {
            false
        }
    }
    fn hex4(&mut self) -> Option<u32> {
        let h = self.b.get(self.i..self.i + 4)?;
        let s = std::str::from_utf8(h).ok()?;
        let v = u32::from_str_radix(s, 16).ok()?;
        if !h.iter().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        self.i += 4;
        Some(v)
    }
    fn string(&mut self) -> Option<String> {
        if self.peek()? != b'"' {
            return None;
        }
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let c = self.peek()?;
            if c < 0x20 {
                return None;
            }
            self.i += 1;
            match c {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let e = self.peek()?;
                    self.i += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let mut c = self.hex4()?;
                            if (0xD800..0xDC00).contains(&c) {
                                if !self.lit("\\u") {
                                    return None;
                                }
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return None;
                                }
                                c = 0x10000 + ((c - 0xD800) << 10) + (lo - 0xDC00);
                            } else if (0xDC00..0xE000).contains(&c) {
                                return None;
                            }
                            char::from_u32(c)?
                        }
                        _ => return None,
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                c => out.push(c),
            }
        }
    }
    fn int(&mut self) -> Option<i64> {
        let neg = self.peek() == Some(b'-');
        if neg {
            self.i += 1;
        }
        let c = self.peek()?;
        if !c.is_ascii_digit() {
            return None;
        }
        if c == b'0' && self.b.get(self.i + 1).is_some_and(|d| d.is_ascii_digit()) {
            return None;
        }
        let lim: u64 = if neg {
            i64::MAX as u64 + 1
        } else {
            i64::MAX as u64
        };
        let mut v: u64 = 0;
        while let Some(c) = self.peek().filter(|c| c.is_ascii_digit()) {
            let d = (c - b'0') as u64;
            if v > (lim - d) / 10 {
                return None;
            }
            v = v * 10 + d;
            self.i += 1;
        }
        if matches!(self.peek(), Some(b'.' | b'e' | b'E')) {
            return None;
        }
        Some(if neg {
            0i64.wrapping_sub(v as i64)
        } else {
            v as i64
        })
    }
    fn skip(&mut self) -> bool {
        self.ws();
        let Some(c) = self.peek() else { return false };
        if c == b'"' {
            return self.string().is_some();
        }
        if c == b'{' || c == b'[' {
            self.depth += 1;
            if self.depth > 200 {
                return false;
            }
            let close = if c == b'{' { b'}' } else { b']' };
            self.i += 1;
            self.ws();
            if self.peek() == Some(close) {
                self.i += 1;
                self.depth -= 1;
                return true;
            }
            loop {
                if c == b'{' {
                    self.ws();
                    if self.string().is_none() {
                        return false;
                    }
                    self.ws();
                    if self.peek() != Some(b':') {
                        return false;
                    }
                    self.i += 1;
                }
                if !self.skip() {
                    return false;
                }
                self.ws();
                match self.peek() {
                    Some(b',') => self.i += 1,
                    Some(x) if x == close => {
                        self.i += 1;
                        self.depth -= 1;
                        return true;
                    }
                    _ => return false,
                }
            }
        }
        if self.lit("true") || self.lit("false") || self.lit("null") {
            return true;
        }
        if c == b'-' {
            self.i += 1;
        }
        let digits = |r: &mut Self| {
            let s = r.i;
            while r.peek().is_some_and(|c| c.is_ascii_digit()) {
                r.i += 1;
            }
            r.i > s
        };
        match self.peek() {
            Some(b'0') => self.i += 1,
            Some(c) if c.is_ascii_digit() => {
                digits(self);
            }
            _ => return false,
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            if !digits(self) {
                return false;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !digits(self) {
                return false;
            }
        }
        true
    }
}

/// A JSON number, as runtime/json.c reads it: the longest run of number
/// characters, then JSON's rules (no '+', no ".5" or "5.", no leading zeros).
fn json_number<'a>(r: &mut Rd<'a>) -> Option<&'a [u8]> {
    let s = r.i;
    if r.peek() == Some(b'-') {
        r.i += 1;
    }
    while r
        .peek()
        .is_some_and(|c| c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-'))
    {
        r.i += 1;
    }
    let p = &r.b[s..r.i];
    if p.is_empty() || p[0] == b'+' || !float_syntax(p) {
        return None;
    }
    let d = &p[(p[0] == b'-') as usize..];
    if !d.first().is_some_and(u8::is_ascii_digit)
        || (d[0] == b'0' && d.get(1).is_some_and(u8::is_ascii_digit))
    {
        return None;
    }
    if p.windows(2).any(|w| w[0] == b'.' && !w[1].is_ascii_digit()) || p.last() == Some(&b'.') {
        return None;
    }
    Some(p)
}

fn fdiv(a: i64, b: i64) -> i64 {
    a.div_euclid(b)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = fdiv(y, 400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}

/// What clocks `off` seconds east of UTC show, as runtime/date.c.
struct Clock {
    days: i64,
    year: i64,
    month: i64,
    day: i64,
    /// Seconds since midnight.
    secs: i64,
    nano: i64,
}

fn clock_at(ns: i64, off: i64) -> Clock {
    let secs = fdiv(ns, 1_000_000_000) + off;
    let days = fdiv(secs, 86_400);
    let z = days + 719468;
    let era = fdiv(z, 146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    Clock {
        days,
        year: yoe + era * 400 + i64::from(month <= 2),
        month,
        day: doy - (153 * mp + 2) / 5 + 1,
        secs: secs - days * 86_400,
        nano: ns.rem_euclid(1_000_000_000),
    }
}

/// An offset: +05:30, or +0530 without the colon.
fn offset_text(off: i64, colon: bool) -> String {
    let a = off.abs();
    let sep = if colon { ":" } else { "" };
    let sign = if off < 0 { '-' } else { '+' };
    let mut s = format!("{sign}{:02}{sep}{:02}", a / 3600, a / 60 % 60);
    if a % 60 != 0 {
        s.push_str(&format!("{sep}{:02}", a % 60));
    }
    s
}

/// A time.Time as std/time.bx's `iso()` writes it.
fn time_iso(ns: i64, off: i64) -> String {
    let c = clock_at(ns, off);
    let mut s = time_format("YYYY-MM-DDTHH:mm:ss", ns, off, "");
    if c.nano != 0 {
        s.push('.');
        s.push_str(format!("{:09}", c.nano).trim_end_matches('0'));
    }
    if off == 0 {
        s.push('Z');
    } else {
        s.push_str(&offset_text(off, true));
    }
    s
}

/// `format(layout)`, as runtime/date.c writes it. `abbr`: for `z`.
fn time_format(layout: &str, ns: i64, off: i64, abbr: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    const DAYS: [&str; 7] = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    let c = clock_at(ns, off);
    let (hour, minute, second) = (c.secs / 3600, c.secs / 60 % 60, c.secs % 60);
    let half = if hour % 12 == 0 { 12 } else { hour % 12 };
    let month = MONTHS[c.month as usize - 1];
    let day = DAYS[(c.days + 3).rem_euclid(7) as usize];
    let mut out = String::new();
    let mut rest = layout;
    while let Some(first) = rest.chars().next() {
        if first == '[' {
            let words = &rest[1..];
            let (words, after) = words.split_once(']').unwrap_or((words, ""));
            out.push_str(words);
            rest = after;
            continue;
        }
        let run = rest.len() - rest.trim_start_matches(first).len();
        let token = &rest[..run];
        rest = &rest[run..];
        out.push_str(&match token {
            "YYYY" => format!("{:04}", c.year),
            "YY" => format!("{:02}", c.year % 100),
            "MMMM" => month.into(),
            "MMM" => month[..3].into(),
            "MM" => format!("{:02}", c.month),
            "M" => c.month.to_string(),
            "DD" => format!("{:02}", c.day),
            "D" => c.day.to_string(),
            "dddd" => day.into(),
            "ddd" => day[..3].into(),
            "HH" => format!("{hour:02}"),
            "H" => hour.to_string(),
            "hh" => format!("{half:02}"),
            "h" => half.to_string(),
            "A" => if hour < 12 { "AM" } else { "PM" }.into(),
            "a" => if hour < 12 { "am" } else { "pm" }.into(),
            "mm" => format!("{minute:02}"),
            "ss" => format!("{second:02}"),
            "SSS" => format!("{:03}", c.nano / 1_000_000),
            "SSSSSS" => format!("{:06}", c.nano / 1000),
            "SSSSSSSSS" => format!("{:09}", c.nano),
            "Z" => offset_text(off, true),
            "ZZ" => offset_text(off, false),
            "z" if !abbr.is_empty() => abbr.into(),
            "z" if off == 0 => "UTC".into(),
            "z" => offset_text(off, true),
            other => other.to_string(),
        });
    }
    out
}

/// The text `time.parse` reads: ns since 1970 UTC, and its offset in seconds.
fn time_parse(s: &str) -> Option<(i64, i64)> {
    let b = s.as_bytes();
    let n = b.len();
    let num = |at: usize, len: usize| -> Option<i64> {
        let part = b.get(at..at + len)?;
        part.iter().try_fold(0i64, |v, c| {
            c.is_ascii_digit().then(|| v * 10 + i64::from(c - b'0'))
        })
    };
    if n < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let mdays = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&mo) || d < 1 || d > mdays[mo as usize - 1] {
        return None;
    }
    let (mut h, mut mi, mut sec, mut frac, mut off) = (0, 0, 0, 0, 0);
    if n > 10 {
        if !matches!(b[10], b'T' | b't' | b' ') || n < 16 || b[13] != b':' {
            return None;
        }
        h = num(11, 2)?;
        mi = num(14, 2)?;
        let mut i = 16;
        if i < n && b[i] == b':' {
            sec = num(17, 2)?;
            i = 19;
        }
        if h > 23 || mi > 59 || sec > 60 {
            return None;
        }
        if i < n && (b[i] == b'.' || b[i] == b',') {
            i += 1;
            let mut w = 0;
            while i < n && b[i].is_ascii_digit() {
                if w < 9 {
                    frac = frac * 10 + i64::from(b[i] - b'0');
                    w += 1;
                }
                i += 1;
            }
            if w == 0 {
                return None;
            }
            frac *= 10i64.pow(9 - w);
        }
        if i < n {
            if matches!(b[i], b'Z' | b'z') && i + 1 == n {
            } else if matches!(b[i], b'+' | b'-')
                && (i + 6 == n || i + 9 == n && b[i + 6] == b':')
                && b[i + 3] == b':'
            {
                let (oh, om) = (num(i + 1, 2)?, num(i + 4, 2)?);
                let os = if i + 9 == n { num(i + 7, 2)? } else { 0 };
                if oh > 23 || om > 59 || os > 59 {
                    return None;
                }
                off = ((oh * 60 + om) * 60 + os) * if b[i] == b'-' { -1 } else { 1 };
            } else {
                return None;
            }
        }
    }
    let secs = ((days_from_civil(y, mo, d) * 24 + h) * 60 + mi) * 60 + sec - off;
    // (In 128 bits: the first moment an Int can hold is under 0 whole seconds and over it
    // with its nanoseconds.)
    let ns = secs as i128 * 1_000_000_000 + frac as i128;
    Some((i64::try_from(ns).ok()?, off))
}

/// Where `b` stops being JSON (or goes over 200 levels), -1 when it's fine.
pub fn json_broken_at(b: &[u8]) -> i64 {
    let mut r = Rd {
        b,
        i: 0,
        depth: 0,
        strict: false,
    };
    if r.skip() {
        r.ws();
        if r.i == b.len() {
            return -1;
        }
    }
    r.i as i64
}

/// Is that because it goes over 200 levels?
pub fn json_too_deep(b: &[u8]) -> bool {
    let mut r = Rd {
        b,
        i: 0,
        depth: 0,
        strict: false,
    };
    !r.skip() && r.depth > 200
}

/// The text of a JSON string; "" when it isn't one.
pub fn json_unquote(b: &[u8]) -> String {
    let mut r = Rd {
        b,
        i: 0,
        depth: 0,
        strict: false,
    };
    r.string().unwrap_or_default()
}

/// Whether a JSON string is a moment a `time.Time` can be read from.
pub fn json_is_time(b: &[u8]) -> bool {
    let mut r = Rd {
        b,
        i: 0,
        depth: 0,
        strict: false,
    };
    r.string().is_some_and(|s| time_parse(&s).is_some())
}

/// The default values of fields, by type and position, for the fields a text
/// leaves out.
type Defaults = HashMap<(usize, usize), V>;

fn json_decode(r: &mut Rd, t: &Type, structs: &Structs, defaults: &Defaults) -> Option<V> {
    r.ws();
    r.peek()?;
    match t {
        Type::Int => r.int().map(V::Int),
        Type::Float => float_parse(json_number(r)?).map(V::Float),
        // Exactly: 19.90 keeps both decimals.
        Type::Decimal => Dec::parse(std::str::from_utf8(json_number(r)?).ok()?).map(V::Dec),
        Type::Bool => {
            if r.lit("true") {
                Some(V::Bool(true))
            } else if r.lit("false") {
                Some(V::Bool(false))
            } else {
                None
            }
        }
        Type::Str => r.string().map(|s| V::Str(s.into())),
        Type::Enum(eid) => {
            let s = r.string()?;
            let tag = structs.texts[*eid].iter().position(|t| *t == s)?;
            Some(V::Struct(shared(vec![V::Int(tag as i64)])))
        }
        Type::Struct(sid) if check::is_time_struct(&structs[*sid].0) => {
            let s = r.string()?;
            time_parse(&s)
                .map(|(ns, off)| V::Struct(shared(vec![V::Int(ns), V::Int(off), V::None])))
        }
        Type::Opt(inner) => {
            if r.lit("null") {
                Some(V::None)
            } else if **inner == Type::Never {
                None
            } else {
                json_decode(r, inner, structs, defaults)
            }
        }
        Type::List(item) => {
            if r.peek()? != b'[' {
                return None;
            }
            r.depth += 1;
            if r.depth > 200 {
                return None;
            }
            r.i += 1;
            let mut items = Vec::new();
            r.ws();
            if r.peek() == Some(b']') {
                r.i += 1;
                r.depth -= 1;
                return Some(V::List(shared(items)));
            }
            loop {
                items.push(json_decode(r, item, structs, defaults)?);
                r.ws();
                match r.peek()? {
                    b',' => r.i += 1,
                    b']' => {
                        r.i += 1;
                        r.depth -= 1;
                        return Some(V::List(shared(items)));
                    }
                    _ => return None,
                }
            }
        }
        Type::Map(kt, vt) => {
            if r.peek()? != b'{' {
                return None;
            }
            r.depth += 1;
            if r.depth > 200 {
                return None;
            }
            r.i += 1;
            let mut m = MapV::default();
            r.ws();
            if r.peek() == Some(b'}') {
                r.i += 1;
            } else {
                loop {
                    r.ws();
                    let key = r.string()?;
                    r.ws();
                    if r.peek()? != b':' {
                        return None;
                    }
                    r.i += 1;
                    let k = if **kt == Type::Str {
                        MKey::S(key.as_str().into())
                    } else {
                        // An Int key is written "12".
                        let mut kr = Rd {
                            b: key.as_bytes(),
                            i: 0,
                            depth: 0,
                            strict: false,
                        };
                        let n = kr.int()?;
                        // ("-0" would take the place of "0".)
                        if kr.i != key.len() || (n == 0 && key.starts_with('-')) {
                            return None;
                        }
                        MKey::I(n)
                    };
                    let v = json_decode(r, vt, structs, defaults)?;
                    *m.slot(k) = v;
                    r.ws();
                    match r.peek()? {
                        b',' => r.i += 1,
                        b'}' => {
                            r.i += 1;
                            break;
                        }
                        _ => return None,
                    }
                }
            }
            r.depth -= 1;
            Some(V::Map(Rc::new(m)))
        }
        Type::Struct(sid) => {
            if r.peek()? != b'{' {
                return None;
            }
            r.depth += 1;
            if r.depth > 200 {
                return None;
            }
            r.i += 1;
            let fields = &structs[*sid].1;
            let mut vals: Vec<Option<V>> = vec![None; fields.len()];
            r.ws();
            if r.peek() == Some(b'}') {
                r.i += 1;
            } else {
                loop {
                    r.ws();
                    let key = r.string()?;
                    r.ws();
                    if r.peek()? != b':' {
                        return None;
                    }
                    r.i += 1;
                    match fields.iter().position(|(n, _)| *n == key) {
                        Some(fi) => {
                            vals[fi] = Some(json_decode(r, &fields[fi].1, structs, defaults)?)
                        }
                        None => {
                            if r.strict || !r.skip() {
                                return None;
                            }
                        }
                    }
                    r.ws();
                    match r.peek()? {
                        b',' => r.i += 1,
                        b'}' => {
                            r.i += 1;
                            break;
                        }
                        _ => return None,
                    }
                }
            }
            let mut out = Vec::with_capacity(fields.len());
            for (i, (v, (_, ft))) in vals.into_iter().zip(fields).enumerate() {
                match v.or_else(|| defaults.get(&(*sid, i)).cloned()) {
                    Some(v) => out.push(v),
                    None if matches!(ft, Type::Opt(_)) => out.push(V::None),
                    None => return None,
                }
            }
            r.depth -= 1;
            Some(V::Struct(shared(out)))
        }
        _ => None,
    }
}

/// The function a function value calls. Every call through a value passes
/// the value itself last (closures::lower): a closure reads what it copied
/// from it, and a named function doesn't take it.
fn func_of(f: &V, args: &mut Vec<V>) -> u32 {
    match f {
        V::Func(g) => {
            args.pop();
            *g
        }
        V::Struct(fields) => match fields[0] {
            V::Func(g) => g,
            _ => unreachable!("a closure starts with its code"),
        },
        _ => unreachable!("a function value"),
    }
}

/// A case of `Received[T]`: 0 `Message`, 1 `TimedOut`, 2 `Closed`.
fn received(case: i64, message: Option<V>) -> V {
    let mut fields = vec![V::Int(case)];
    fields.extend(message);
    V::Struct(shared(fields))
}

/// What `wait()` says of a panic: its message, which can be several lines, and
/// the place, without the code that's shown below them (`\n  --> shop.bx:4:3`).
fn reason_of(msg: &str) -> &str {
    let shown = msg
        .rmatch_indices('\n')
        .find(|(i, _)| msg[i + 1..].trim_start_matches(' ').starts_with("--> "));
    shown.map_or(msg, |(i, _)| &msg[..i]).trim_end()
}
