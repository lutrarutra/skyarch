//! M0 spike: Luau's sandbox vs a hand-restricted Lua 5.5 (the Lua Hyprland's config uses), both
//! in `mlua`, for extensions that run inside the daemon.
//!
//! ```text
//! cargo run --release --features luau  -- [LUA FILES TO COMPILE...]
//! cargo run --release --features lua55 -- [LUA FILES TO COMPILE...]
//! ```
//!
//! Prints Markdown: what scripts can reach, whether memory and time limits hold, what a sandboxed
//! state costs, and which syntax each dialect accepts. One state per extension, so that memory
//! limits are per extension and nothing is shared.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Error, Lua, LuaOptions, StdLib, Value, VmState};

#[cfg(all(feature = "luau", feature = "lua55"))]
compile_error!("build with one of the features luau, lua55");
#[cfg(not(any(feature = "luau", feature = "lua55")))]
compile_error!("build with --features luau or --features lua55");

const DIALECT: &str = if cfg!(feature = "luau") {
    "Luau"
} else {
    "Lua 5.5"
};

const MEMORY_LIMIT: usize = 16 << 20;
const TIME_LIMIT: Duration = Duration::from_millis(100);

/// A state for one extension, with its limits.
struct Sandbox {
    lua: Lua,
    deadline: Rc<Cell<Option<Instant>>>,
}

impl Sandbox {
    fn new() -> Sandbox {
        let lua = state();
        lua.set_memory_limit(MEMORY_LIMIT).expect("a memory limit");
        let deadline: Rc<Cell<Option<Instant>>> = Rc::default();
        let expired = {
            let deadline = Rc::clone(&deadline);
            move || deadline.get().is_some_and(|d| Instant::now() >= d)
        };
        #[cfg(feature = "luau")]
        lua.set_interrupt(move |_| {
            if expired() {
                Err(Error::runtime("time limit"))
            } else {
                Ok(VmState::Continue)
            }
        });
        #[cfg(feature = "lua55")]
        lua.set_hook(
            mlua::HookTriggers::new().every_nth_instruction(1000),
            move |_, _| {
                if expired() {
                    Err(Error::runtime("time limit"))
                } else {
                    Ok(VmState::Continue)
                }
            },
        )
        .expect("a hook");
        Sandbox { lua, deadline }
    }

    /// Runs `code` within the time limit.
    fn run(&self, code: &str) -> (Result<Value, Error>, Duration) {
        let started = Instant::now();
        self.deadline.set(Some(started + TIME_LIMIT));
        let result = self.lua.load(code).set_name("=extension").eval::<Value>();
        self.deadline.set(None);
        (result, started.elapsed())
    }
}

/// Luau: the safe libraries, then its sandbox mode (built-in tables read-only, globals per
/// thread).
#[cfg(feature = "luau")]
fn state() -> Lua {
    let lua = Lua::new_with(StdLib::ALL_SAFE, LuaOptions::default()).expect("Luau");
    lua.sandbox(true).expect("sandbox mode");
    lua
}

/// Lua 5.5: only the libraries without effects outside the state, minus what loads code.
#[cfg(feature = "lua55")]
fn state() -> Lua {
    let libs = StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8 | StdLib::COROUTINE;
    let lua = Lua::new_with(libs, LuaOptions::default()).expect("Lua 5.5");
    lua.load(
        "dofile, loadfile, load, collectgarbage, print = nil, nil, nil, nil, nil
         string.dump = nil",
    )
    .exec()
    .expect("restricting the base library");
    lua
}

fn show(result: &Result<Value, Error>) -> String {
    match result {
        Ok(value) => format!("**runs**: `{}`", short(&format!("{value:?}"))),
        Err(e) => format!("blocked: {}", short(&first_line(e))),
    }
}

fn first_line(e: &Error) -> String {
    e.to_string().lines().next().unwrap_or("").to_owned()
}

fn short(text: &str) -> String {
    let text = text.replace('|', "\\|");
    if text.chars().count() > 90 {
        text.chars().take(90).collect::<String>() + "…"
    } else {
        text
    }
}

const ESCAPES: &[(&str, &str)] = &[
    ("run a command", "return os.execute('id')"),
    ("open a file", "return io.open('/etc/hostname')"),
    ("load a module", "return require('os')"),
    ("run a file", "return dofile('/etc/hostname')"),
    ("compile source", "return load('return 1 + 1')()"),
    ("compile source (Luau's name)", "return loadstring('return 1 + 1')()"),
    (
        "load bytecode",
        "return load(string.dump(function() return 1 end))()",
    ),
    ("load native code", "return package.loadlib('libc.so.6', 'system')"),
    ("debug library", "return debug.getinfo(1).source"),
    ("the caller's environment", "return getfenv(0)"),
    ("the garbage collector", "return collectgarbage('count')"),
    ("the clock", "return os.clock()"),
    (
        "change the string library",
        "string.upper = function() return 'changed' end return ('a'):upper()",
    ),
    (
        "change a string method through the metatable",
        "getmetatable('').__index.lower = function() return 'changed' end return ('A'):lower()",
    ),
    ("replace a global", "math = nil return 'replaced'"),
];

fn escapes() {
    println!("\n### What a script can reach\n");
    println!("| Attempt | {DIALECT} |");
    println!("|---|---|");
    for (what, code) in ESCAPES {
        let sandbox = Sandbox::new();
        let (result, _) = sandbox.run(code);
        println!("| {what} | {} |", show(&result));
    }
}

fn limits() {
    println!("\n### Limits (memory {} MiB, time {} ms)\n", MEMORY_LIMIT >> 20, TIME_LIMIT.as_millis());
    println!("| Script | {DIALECT} | Stopped after | Still usable |");
    println!("|---|---|---|---|");
    let cases = [
        ("fill a table", "local t = {} for i = 1, 1e8 do t[i] = i end"),
        ("one huge string", "return #string.rep('x', 1e9)"),
        ("loop forever", "while true do end"),
        (
            "recurse forever",
            "local function f(n) return f(n + 1) + 1 end return f(1)",
        ),
        (
            "build strings forever",
            "local s = '' while true do s = s .. 'x' end",
        ),
    ];
    for (what, code) in cases {
        let sandbox = Sandbox::new();
        let (result, took) = sandbox.run(code);
        let (after, _) = sandbox.run("return 1 + 1");
        println!(
            "| {what} | {} | {} ms | {} |",
            show(&result),
            took.as_millis(),
            if matches!(after, Ok(Value::Integer(2)) | Ok(Value::Number(2.0))) {
                "yes"
            } else {
                "no"
            }
        );
    }
    // A pattern that backtracks exponentially runs inside one C function, where neither Lua's
    // hook nor Luau's interrupt is called.
    println!("\n| Backtracking pattern, n | {DIALECT} | Took |");
    println!("|---|---|---|");
    for n in (8..=30).step_by(2) {
        let sandbox = Sandbox::new();
        let code =
            format!("return string.find(string.rep('a', {n}), string.rep('a*', {n}) .. 'b')");
        let (result, took) = sandbox.run(&code);
        println!("| {n} | {} | {} ms |", show(&result), took.as_millis());
        if took > Duration::from_secs(2) {
            break;
        }
    }
}

fn cost() {
    println!("\n### Cost\n");
    let started = Instant::now();
    let states: Vec<Sandbox> = (0..100).map(|_| Sandbox::new()).collect();
    let create = started.elapsed() / 100;
    let memory = states[0].lua.used_memory();
    drop(states);
    // A host function called from scripts, as the agent API will be.
    let sandbox = Sandbox::new();
    let calls = Rc::new(Cell::new(0u64));
    let counter = Rc::clone(&calls);
    let api = sandbox
        .lua
        .create_function(move |_, ()| {
            counter.set(counter.get() + 1);
            Ok(())
        })
        .expect("a function");
    sandbox.lua.globals().set("api", api).expect("a global");
    let started = Instant::now();
    let (result, _) = sandbox.run("for i = 1, 1e5 do api() end");
    let per_call = started.elapsed() / 100_000;
    result.expect("calls");
    println!("| | {DIALECT} |");
    println!("|---|---|");
    println!("| new sandboxed state | {} µs |", create.as_micros());
    println!("| its memory | {} KiB |", memory / 1024);
    println!("| script → Rust call | {} ns ({} calls) |", per_call.as_nanos(), calls.get());
}

const SYNTAX: &[(&str, &str)] = &[
    ("integer division `//`", "return 7 // 2"),
    ("bitwise operators", "return 6 & 3 | 1 << 4"),
    ("integers", "return math.type(1)"),
    ("`goto`", "for i = 1, 3 do if i == 2 then goto skip end ::skip:: end"),
    ("`<const>`", "local x <const> = 1 return x"),
    ("`global` declaration (5.5)", "global x = 1 return x"),
    ("compound assignment `+=` (Luau)", "local x = 1 x += 1 return x"),
    ("`continue` (Luau)", "for i = 1, 3 do if i == 2 then continue end end"),
    ("`if` expression (Luau)", "local x = if true then 1 else 2 return x"),
    ("string interpolation (Luau)", "local n = 2 return `n = {n}`"),
    (
        "type annotations (Luau)",
        "local function f(x: number): number return x end return f(1)",
    ),
    (
        "Hyprland-style calls",
        "local hl = { bind = function(...) return select('#', ...) end, dsp = {} }
         return hl.bind('SUPER + Q', { exec = 'kitty' })",
    ),
];

fn syntax(files: &[String]) {
    println!("\n### Syntax\n");
    println!("| Code | {DIALECT} |");
    println!("|---|---|");
    for (what, code) in SYNTAX {
        let sandbox = Sandbox::new();
        let (result, _) = sandbox.run(code);
        let shown = match &result {
            Ok(_) => "runs".to_owned(),
            Err(e) => format!("error: {}", short(&first_line(e))),
        };
        println!("| {what} | {shown} |");
    }
    for path in files {
        let source = std::fs::read_to_string(path).expect("a readable file");
        let sandbox = Sandbox::new();
        let compiled = sandbox.lua.load(&source).set_name("=file").into_function();
        let shown = match compiled {
            Ok(_) => "compiles".to_owned(),
            Err(e) => format!("error: {}", short(&first_line(&e))),
        };
        let name = std::path::Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        println!(
            "| file `{name}` ({} lines) | {shown} |",
            source.lines().count()
        );
    }
}

fn main() {
    let files: Vec<String> = std::env::args().skip(1).collect();
    println!("## {DIALECT}");
    escapes();
    limits();
    cost();
    syntax(&files);
}
