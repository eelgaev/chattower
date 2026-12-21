//! Lets models run Python, JavaScript and Lua in the sandbox, for what they would otherwise have to guess.

use super::own::Own;
use crate::{client::Result, sandbox::{self, Caged, Plan}, store::Error as Broken, App};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The permission, and its word in `tools_off`.
pub const CODE: &str = "code";

/// Reads the program, runs it, and like a notebook, shows the value of its last line. Errors only name lines of the program itself.
const PYTHON: &str = r#"import sys, os
os.dup2(1, 2)
def go():
    import ast, traceback
    name, code = "/tmp/code.py", sys.stdin.buffer.read()
    with open(name, "wb") as f: f.write(code)
    sys.stdout.reconfigure(line_buffering=True, errors="replace")
    sys.argv, all = [name], {"__name__": "__main__", "__file__": name}
    try:
        tree = ast.parse(code, name)
        last = tree.body.pop() if tree.body and isinstance(tree.body[-1], ast.Expr) else None
        exec(compile(tree, name, "exec"), all)
        value = eval(compile(ast.Expression(last.value), name, "eval"), all) if last else None
        if value is not None: print(value if isinstance(value, str) else repr(value))
    except SystemExit: raise
    except BaseException as e:
        at = e.__traceback__
        while at and at.tb_frame.f_code.co_filename != name: at = at.tb_next
        sys.stdout.flush()
        traceback.print_exception(type(e), e, at)
        sys.stderr.flush()
        os._exit(1)
go()
"#;

/// The same for Node.js. Programs with `import` or `await` at the top become modules, which have no last value.
/// What V8 says when it gives up stays out, as it is long and only about V8.
const JAVASCRIPT: &str = r#"const fs = require('fs'), vm = require('vm'), util = require('util'), name = '/tmp/code.js'
process.stderr.write = process.stdout.write.bind(process.stdout)
// Each would need as much memory again, and Node.js ends at once when it doesn't get it.
require('worker_threads').Worker = class { constructor() { throw new Error('Worker threads are not available here.') } }
require('module').syncBuiltinESMExports()
const show = (e) => {
  if (!(e instanceof Error) || typeof e.stack !== 'string') console.log('Uncaught ' + util.inspect(e))
  else {
    const lines = e.stack.split('\n'), at = lines.findIndex((l) => /^\s+at /.test(l)), head = at < 0 ? lines : lines.slice(0, at)
    // Node.js shows the line where it happened, which is only of interest in the program.
    if (head[0].startsWith('[eval]')) head.splice(0, head.indexOf('') + 1)
    console.log([...head, ...lines.slice(head.length).filter((l) => l.includes(name.slice(0, -2)))].join('\n'))
  }
  process.exit(1)
}
process.on('uncaughtException', show)
process.on('unhandledRejection', show)
const code = fs.readFileSync(0, 'utf8')
let script
try { script = new vm.Script(code, { filename: name }) } catch (e) {
  if (!(e instanceof SyntaxError) || !/\b(import|export|await)\b/.test(e.message)) show(e)
  fs.writeFileSync('/tmp/code.mjs', code)
  import('/tmp/code.mjs').catch(show)
}
if (script) {
  const m = { exports: {} }
  Object.assign(globalThis, { require, module: m, exports: m.exports, __filename: name, __dirname: '/tmp' })
  let value
  try { value = script.runInThisContext() } catch (e) { show(e) }
  const last = code.trimEnd().split('\n').pop().trim().replace(/;+$/, '')
  let alone = false
  try { new vm.Script('(' + last + '\n)'); alone = true } catch {}
  // Timers, sockets and the like say nothing of interest.
  const plain = (v) => v !== undefined && !(v instanceof require('events')) && !['Timeout', 'Immediate'].includes(v?.constructor?.name)
  if (alone && plain(value)) Promise.resolve(value).then((v) => { if (plain(v)) console.log(typeof v === 'string' ? v : util.inspect(v)) })
}
"#;

/// The same for Lua and LuaJIT: when the last line is an expression, also after `return`, what it returns is shown.
const LUA: &str = r##"io.stdout:setvbuf("line")
io.stderr = io.stdout
local code = io.read("*a")
local body = (code:gsub("%s+$", ""))
local head, last = body:match("^(.*\n)([^\n]*)$")
if not head then head, last = "", body end
local f = load("return " .. last) and load(head .. "return " .. last, "=code.lua")
if not f then
  local e
  f, e = load(code, "=code.lua")
  if not f then print(e) os.exit(1) end
end
local function report(e)
  local all, kept = {}, {}
  for l in (debug.traceback(tostring(e), 2) .. "\n"):gmatch("(.-)\n") do all[#all + 1] = l end
  for i, l in ipairs(all) do
    if l == "stack traceback:" then
      for j = i + 1, #all do if all[j]:find("code.lua:", 1, true) then kept[#kept + 1] = all[j] end end
      if #kept > 0 then table.insert(kept, 1, l) end
      return table.concat(all, "\n", 1, i - 1) .. (#kept > 0 and "\n" .. table.concat(kept, "\n") or "")
    end
  end
  return table.concat(all, "\n")
end
-- Without memory, LuaJIT can do nothing more until what the program left behind is gone.
local function finish(ok, ...)
  if not ok then collectgarbage() print((...)) os.exit(1) end
  if select("#", ...) > 1 or ... ~= nil then print(...) end
end
finish(xpcall(f, report))
"##;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Language { Python, JavaScript, Lua }
use Language::*;

impl Language {
    pub const ALL: [Language; 3] = [Python, JavaScript, Lua];
    /// Its word in the settings and for the browser.
    pub fn word(self) -> &'static str { match self { Python => "python", JavaScript => "javascript", Lua => "lua" } }
    pub fn tool(self) -> Own { match self { Python => Own::RunPython, JavaScript => Own::RunJavaScript, Lua => Own::RunLua } }
    pub fn of(o: Own) -> Language { match o { Own::RunJavaScript => JavaScript, Own::RunLua => Lua, _ => Python } }

    /// Where its interpreter is, if it is installed where the sandbox can see it. The first name that is there wins.
    pub fn program(self) -> Option<String> {
        // Without the sandbox, nothing runs.
        if !cfg!(target_os = "linux") { return None }
        let names: &[&str] = match self { Python => &["python3"], JavaScript => &["node", "nodejs"], Lua => &["lua5.4", "lua", "luajit"] };
        names.iter().flat_map(|n| ["/usr/local/bin", "/usr/bin", "/bin"].map(|d| format!("{d}/{n}"))).find(|p| visible(p))
    }
}

/// A program that the sandbox has too: in one of the folders that it sees, and not only a link to somewhere else.
fn visible(p: &str) -> bool {
    use crate::os::PermissionsExt;
    std::fs::canonicalize(p).is_ok_and(|r| (r.starts_with("/usr/") || r.starts_with("/bin/")) && std::fs::metadata(&r).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
}

/// Limits for one program, and its language.
pub struct Limits { pub memory_mb: u64, pub seconds: u64, pub language: Language }

/// The limits for a language, or `None` if an admin hasn't switched programs on, or this language off, or it isn't installed.
pub async fn limits(app: &App, language: Language) -> std::result::Result<Option<Limits>, Broken> {
    if !on(app).await? || !language_on(app, language).await? || language.program().is_none() { return Ok(None) }
    let number = async |k, or| Ok::<u64, Broken>(app.store.setting(k).await?.and_then(|v| v.parse().ok()).unwrap_or(or));
    Ok(Some(Limits { memory_mb: number("code_mb", MEMORY_MB).await?, seconds: number("code_seconds", SECONDS).await?, language }))
}
pub const MEMORY_MB: u64 = 512;
pub const SECONDS: u64 = 30;

async fn on(app: &App) -> std::result::Result<bool, Broken> { Ok(app.store.setting("code").await?.as_deref() == Some("1")) }
/// Whether an admin left a language on. They all are at first.
async fn language_on(app: &App, l: Language) -> std::result::Result<bool, Broken> { Ok(app.store.setting(&format!("code_{}", l.word())).await?.as_deref() != Some("0")) }

/// The languages that models may use now: switched on, and installed.
pub async fn languages(app: &App) -> std::result::Result<Vec<Language>, Broken> {
    let mut all = Vec::new();
    if !on(app).await? { return Ok(all) }
    for l in Language::ALL { if language_on(app, l).await? && l.program().is_some() { all.push(l) } }
    Ok(all)
}

/// Packages that models like to use and that have to be installed on the server. An admin's test notes which are there.
const PACKAGES: &str = "numpy pandas scipy sympy matplotlib networkx PIL";
/// A program that says which version of the language this is, and for Python, which of these packages it has.
fn check(l: Language) -> String {
    match l {
        Python => format!("import importlib.util, sys\nprint(sys.version.split()[0])\nprint(*[p for p in '{PACKAGES}'.split() if importlib.util.find_spec(p)])"),
        JavaScript => "'Node.js ' + process.version".into(),
        Lua => "jit and jit.version or _VERSION".into(),
    }
}

/// Starts a program. Its output has to be read until the end.
pub async fn start(program: &str, l: &Limits) -> Result<Caged> {
    let Some(at) = l.language.program() else { return crate::client::err("code_missing", l.language.word()) };
    start_with(&at, program, l).await
}

/// Most processes and threads of a program. Node.js needs about ten.
const TASKS: u16 = 32;

/// What Node.js reserves of the address space without using it, in MB. Its limit has to leave room for that. 0 until it is known.
static NODE_SPARE: AtomicU64 = AtomicU64::new(0);

/// Starts a program with this interpreter.
async fn start_with(at: &str, program: &str, l: &Limits) -> Result<Caged> {
    let memory = match l.language { JavaScript => l.memory_mb + node_spare(at).await, _ => l.memory_mb };
    let mut c = cage(at, l.language, Some(memory), l)?;
    // If it didn't even start, its output says more.
    let _ = c.write(program.as_bytes()).await;
    c.close();
    Ok(c)
}

fn cage(at: &str, language: Language, memory_mb: Option<u64>, l: &Limits) -> Result<Caged> {
    // Otherwise some programs start a thread for every processor, and each takes a part of the memory.
    let mut env = vec![("MALLOC_ARENA_MAX", "2")];
    // V8 stops at its own limit for the objects of the program, which is clearer than running out of memory anywhere.
    let heap = format!("--max-old-space-size={}", (l.memory_mb * 3 / 4).max(16));
    let run: Vec<&str> = match language {
        Python => { env.extend([("OPENBLAS_NUM_THREADS", "2"), ("OMP_NUM_THREADS", "2"), ("MPLCONFIGDIR", "/tmp"), ("PYTHONDONTWRITEBYTECODE", "1")]); vec![at, "-I", "-c", PYTHON] }
        JavaScript => { env.push(("UV_THREADPOOL_SIZE", "2")); vec![at, "--v8-pool-size=2", &heap, "-e", JAVASCRIPT] }
        Lua => vec![at, "-E", "-e", LUA],
    };
    sandbox::start(&Plan { env: &env, tmp_mb: 64, memory_mb, alone: true, tasks: Some(TASKS), most: Some((65 << 20, l.seconds)), run: &run, ..Plan::default() })
}

/// Finds out once how much Node.js reserves: right after it started, the part of its memory that isn't used yet.
/// It reserves more where its memory has no limit, so it gets a large one here.
async fn node_spare(at: &str) -> u64 {
    const MEASURE: &str = r"const fs = require('fs')
fs.readFile('/proc/self/status', () => setTimeout(() => { const s = fs.readFileSync('/proc/self/status', 'utf8'), kb = (k) => +s.split(k + ':')[1].trim().split(' ')[0]; console.log(kb('VmPeak') - kb('VmRSS')) }, 50))";
    let known = NODE_SPARE.load(Relaxed);
    if known > 0 { return known }
    let measured = async {
        let mut c = cage(at, JavaScript, Some(8192), &Limits { memory_mb: 256, seconds: 10, language: JavaScript }).ok()?;
        let _ = c.write(MEASURE.as_bytes()).await;
        c.close();
        let mut b = Vec::new();
        while c.read(&mut b).await.ok()? && b.len() < 100 {}
        text(&mut b, true).trim().parse::<u64>().ok()
    };
    // With some room for what it reserves later, like for more threads.
    let mb = match tokio::time::timeout(std::time::Duration::from_secs(10), measured).await { Ok(Some(kb)) => (kb >> 10) + 64, _ => return 1024 };
    NODE_SPARE.store(mb, Relaxed);
    mb
}

/// Finds out whether programs in a language run here: its version, and for Python, its packages.
pub async fn test(l: &Limits) -> Result<(String, String)> {
    let (mut c, mut b) = (start(&check(l.language), l).await?, Vec::new());
    while c.read(&mut b).await? && b.len() < 4096 {}
    if let Some(e) = c.problem().await { return Err(e) }
    let said = text(&mut b, true);
    if c.code().await != 0 { return crate::client::err("code_failed", if said.is_empty() { c.complaints() } else { said }) }
    let mut lines = said.lines();
    let mut next = || lines.next().unwrap_or("").to_owned();
    Ok((next(), next()))
}

/// Takes the text out of `b`, up to a character whose end is still missing.
pub fn text(b: &mut Vec<u8>, end: bool) -> String {
    let n = match std::str::from_utf8(b) { Err(e) if !end && e.error_len().is_none() => e.valid_up_to(), _ => b.len() };
    let t = String::from_utf8_lossy(&b[..n]).into_owned();
    b.drain(..n);
    t
}

/// What to say about how it ended.
pub fn ending(code: i32) -> Option<String> {
    match code {
        0 | 1 => None,
        137 | 139 | 134 | 133 | 132 => Some("[It was stopped. It may have needed too much memory.]".into()),
        152 => Some("[It was stopped, as it kept the processor busy for too long.]".into()),
        n => Some(format!("[It ended with code {n}.]")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn limits(language: Language) -> Limits { Limits { memory_mb: 256, seconds: 10, language } }

    /// Runs a program like a chat does, until it ends or `wall` seconds are over. Then it says "[time]" and -1.
    async fn run_in(at: &str, code: &str, l: &Limits, wall: u64) -> (String, i32) {
        let (mut c, mut b) = (start_with(at, code, l).await.unwrap(), Vec::new());
        let end = tokio::time::Instant::now() + Duration::from_secs(wall);
        loop {
            match tokio::time::timeout_at(end, c.read(&mut b)).await { Ok(r) => if !r.unwrap() { break }, Err(_) => return (text(&mut b, true) + "[time]", -1) }
        }
        if let Some(e) = c.problem().await { panic!("{}", e.detail) }
        (text(&mut b, true), c.code().await)
    }
    async fn run(code: &str) -> (String, i32) { run_in("/usr/bin/python3", code, &limits(Python), 10).await }

    /// Needs bubblewrap, the app itself, which limits the processes, and the interpreter, like the feature itself.
    /// Without them, these tests say so and pass.
    fn missing(at: &str) -> bool {
        let m = !["/usr/bin/bwrap", at].iter().all(|p| std::path::Path::new(p).exists()) || !sandbox::can_test();
        if m { eprintln!("skipped: bwrap, {at} or the app is missing") }
        m
    }

    /// Every interpreter that is here, with its language.
    fn all() -> Vec<(&'static str, Language)> {
        [("/usr/bin/python3", Python), ("/usr/bin/node", JavaScript), ("/usr/bin/lua5.4", Lua), ("/usr/bin/lua", Lua), ("/usr/bin/luajit", Lua)].into_iter().filter(|(at, _)| !missing(at)).collect()
    }

    #[tokio::test]
    async fn programs_run() {
        if missing("/usr/bin/python3") { return }
        assert_eq!(run("x = 6\nprint('a')\nx * 7").await, ("a\n42\n".into(), 0));
        assert_eq!(run("'שלום'").await, ("שלום\n".into(), 0));
        assert_eq!(run("import sys\nsys.exit(3)").await.1, 3);
        let (said, code) = run("def f():\n    return 1 / 0\nf()").await;
        assert!(code == 1 && said.starts_with("Traceback") && said.contains("File \"/tmp/code.py\", line 2, in f") && said.ends_with("ZeroDivisionError: division by zero\n") && !said.contains("<string>"), "{said}");
        assert!(run("x =").await.0.ends_with("SyntaxError: invalid syntax\n"));
        assert_eq!(run("import threading\nt = [threading.Thread(target=print, args=(i,)) for i in range(3)]\nfor x in t: x.start(); x.join()").await, ("0\n1\n2\n".into(), 0));
        assert!(test(&Limits { memory_mb: 512, seconds: 10, language: Python }).await.unwrap().0.starts_with("3."));
    }

    #[tokio::test]
    async fn javascript_runs() {
        let at = "/usr/bin/node";
        if missing(at) { return }
        let js = async |code: &str| run_in(at, code, &limits(JavaScript), 10).await;
        assert_eq!(js("const x = 6\nconsole.log('a')\nx * 7").await, ("a\n42\n".into(), 0));
        assert_eq!(js("'שלום';").await, ("שלום\n".into(), 0));
        assert_eq!(js("const a = [1, 2]\na.push(3)\na").await, ("[ 1, 2, 3 ]\n".into(), 0));
        assert_eq!(js("for (let i = 0; i < 2; i++)\n  console.log(i)").await, ("0\n1\n".into(), 0));
        assert_eq!(js("const f = async () => 5\nf()").await, ("5\n".into(), 0), "promises are awaited");
        assert_eq!(js("console.error('e')\nrequire('path').join('a', 'b')").await, ("e\na/b\n".into(), 0));
        assert_eq!(js("let x = 2; x").await, ("".into(), 0), "only for lines that are one expression");
        assert_eq!(js("import { join } from 'node:path'\nconsole.log(join('a', 'b'))\nawait null\nconsole.log('done')").await, ("a/b\ndone\n".into(), 0));
        assert_eq!(js("process.exit(3)").await.1, 3);
        let (said, code) = js("function f() {\n  return null.x\n}\nf()").await;
        assert!(code == 1 && said.contains("\nTypeError: Cannot read properties of null") && said.contains("at f (/tmp/code.js:2:") && !said.contains("node:"), "{said}");
        let (said, code) = js("x =").await;
        assert!(code == 1 && said.contains("SyntaxError: Unexpected end of input") && !said.contains("node:"), "{said}");
        let (said, code) = js("import fs from 'fs'\nthrow new Error('no')").await;
        assert!(code == 1 && said.starts_with("Error: no") && said.contains("/tmp/code.mjs:2"), "{said}");
        assert_eq!(js("Promise.reject(7)").await, ("Uncaught 7\n".into(), 1));
        for w in ["const { Worker } = require('worker_threads')", "import { Worker } from 'node:worker_threads'"] {
            let (said, code) = js(&format!("{w}\nnew Worker('1', {{ eval: true }})")).await;
            assert!(code == 1 && said.starts_with("Error: Worker threads are not available here.\n") && said.contains("/tmp/code.") && !said.contains("eval"), "{said}");
        }
        assert_eq!(js("WebAssembly.Memory && new WebAssembly.Memory({ initial: 10 }).buffer.byteLength").await, ("655360\n".into(), 0));
        assert!(test(&limits(JavaScript)).await.unwrap().0.starts_with("Node.js v"));
    }

    #[tokio::test]
    async fn lua_runs() {
        for at in ["/usr/bin/lua5.4", "/usr/bin/lua", "/usr/bin/luajit"] {
            if missing(at) { continue }
            let lua = async |code: &str| run_in(at, code, &limits(Lua), 10).await;
            assert_eq!(lua("local x = 6\nprint('a')\nx = x * 7\nx").await, ("a\n42\n".into(), 0), "{at}");
            assert_eq!(lua("'שלום', 2\n\n").await, ("שלום\t2\n".into(), 0), "{at}");
            assert_eq!(lua("for i = 1, 2 do\n  print(i)\nend").await, ("1\n2\n".into(), 0), "{at}");
            assert_eq!(lua("io.stderr:write('e\\n')\nprint(nil)").await, ("e\nnil\n".into(), 0), "{at}");
            assert_eq!(lua("os.exit(3)").await.1, 3, "{at}");
            let (said, code) = lua("local function f()\n  error('boom')\nend\nf()\nprint('no')").await;
            assert!(code == 1 && said.starts_with("code.lua:2: boom\nstack traceback:\n") && said.contains("code.lua:4:") && !said.contains("[C]") && !said.contains("command line"), "{at}: {said}");
            let (said, code) = lua("x =").await;
            assert!(code == 1 && said.starts_with("code.lua:1:") && said.contains("<eof>"), "{at}: {said}");
            assert!(test(&Limits { memory_mb: 256, seconds: 10, language: Lua }).await.is_ok());
        }
    }

    /// The same walls for every language: no network, nothing to write but /tmp, nothing of this computer or its
    /// users to read, no other programs, and limits for threads, memory and time that hold.
    #[tokio::test]
    async fn programs_are_locked_in() {
        let python: &[(&str, &str)] = &[
            ("open('/usr/x', 'w')", "Read-only file system"), ("open('/x', 'w')", "Read-only file system"), ("open('/dev/shm/x', 'w')", "Read-only file system"), ("open('/etc/passwd')", "No such file"), ("import os; os.listdir('/home')", "No such file"),
            ("import os; os.fork()", "Operation not permitted"), ("import subprocess; subprocess.run(['/usr/bin/id'])", "Operation not permitted"), ("import os; os.memfd_create('x')", "Operation not permitted"),
            ("import socket; socket.create_connection(('1.1.1.1', 53), 2)", "Network is unreachable"), ("import socket; socket.create_connection(('127.0.0.1', 22), 2)", "Connection refused"), ("import socket; socket.socket(socket.AF_NETLINK, socket.SOCK_RAW)", "Operation not permitted"),
            ("b = bytearray(400 << 20)", "MemoryError"), ("f = open('/tmp/x', 'wb')\nfor i in range(80): f.write(bytes(1 << 20))", "No space left"),
            ("import threading, time\nfor i in range(99): threading.Thread(target=time.sleep, args=(1,), daemon=True).start()", "can't start new thread"),
        ];
        let javascript: &[(&str, &str)] = &[
            ("require('fs').writeFileSync('/usr/x', '')", "EROFS"), ("require('fs').writeFileSync('/x', '')", "EROFS"), ("require('fs').writeFileSync('/dev/shm/x', '')", "EROFS"), ("require('fs').readFileSync('/etc/passwd')", "ENOENT"), ("require('fs').readdirSync('/home')", "ENOENT"),
            ("require('child_process').execFileSync('/usr/bin/id')", "EPERM"), ("throw require('child_process').spawnSync('/usr/bin/id').error", "EPERM"),
            ("require('net').connect(53, '1.1.1.1').on('error', (e) => { throw e })", "ENETUNREACH"), ("require('net').connect(22, '127.0.0.1').on('error', (e) => { throw e })", "ECONNREFUSED"),
            ("await fetch('http://1.1.1.1/')", "fetch failed"), ("require('dns').lookup('example.com', (e) => { throw e })", "EAI_AGAIN"),
            ("Buffer.alloc(400 << 20)", "RangeError"), ("const f = require('fs').openSync('/tmp/x', 'w')\nfor (let i = 0; i < 80; i++) require('fs').writeSync(f, Buffer.alloc(1 << 20))", "ENOSPC"),
            ("const { Worker } = require('worker_threads')\nnew Worker('setTimeout(() => {}, 9000)', { eval: true })", "not available"),
        ];
        let lua: &[(&str, &str)] = &[
            ("assert(io.open('/usr/x', 'w'))", "Read-only file system"), ("assert(io.open('/x', 'w'))", "Read-only file system"), ("assert(io.open('/dev/shm/x', 'w'))", "Read-only file system"), ("assert(io.open('/etc/passwd'))", "No such file"), ("assert(io.open('/home/x', 'w'))", "No such file"),
            ("assert(io.popen('/usr/bin/id'))", "Operation not permitted"), ("assert(os.execute('/usr/bin/id') == 0, 'refused')", "refused"),
            ("local all = {}\nfor name in assert(io.open('/proc/net/dev')):read('*a'):gmatch('\\n%s*([^%s:]+):') do all[#all + 1] = name end\nerror(table.concat(all, ' '))\nprint()", ": lo\n"),
            ("local s = string.rep('x', 400 << 20)", "not enough memory"), ("local f = io.open('/tmp/x', 'wb')\nfor i = 1, 80 do assert(f:write(string.rep('x', 1 << 20))) end assert(f:flush())", "No space left"),
        ];
        // LuaJIT can call anything in the C library, which is like a program in any other language.
        let ffi = "local ffi = require('ffi')\nffi.cdef[[int socket(int, int, int); int connect(int, const void *, unsigned); int fork(void); int syscall(long, ...); char *strerror(int);]]\nlocal function why(r) if r < 0 then error(ffi.string(ffi.C.strerror(ffi.errno()))) end end\n";
        let luajit: Vec<(String, &str)> = [
            ("why(ffi.C.connect(ffi.C.socket(2, 1, 0), ffi.new('uint8_t[16]', {2, 0, 0, 53, 1, 1, 1, 1}), 16))", "Network is unreachable"), ("why(ffi.C.fork())", "Operation not permitted"),
            ("why(ffi.C.syscall(319, 'x', 0))", "Operation not permitted"), ("why(ffi.C.socket(16, 3, 0))", "Operation not permitted"),
        ].into_iter().map(|(c, why)| (format!("{ffi}{c}"), why)).collect();
        for (at, language) in all() {
            let mut cases: Vec<(String, &str)> = match language { Python => python, JavaScript => javascript, Lua => lua }.iter().map(|(c, w)| (c.to_string(), *w)).collect();
            if at.ends_with("luajit") { cases.extend(luajit.iter().cloned()) }
            for (code, why) in cases {
                let (said, n) = run_in(at, &code, &limits(language), 20).await;
                assert!(n == 1 && said.contains(why), "{at} {code}: {n} {said}");
            }
            // Only itself and the sandbox, only what it was given, and nothing from the sandbox either.
            let (pids, env, init) = match language {
                Python => ("import os; len([p for p in os.listdir('/proc') if p.isdigit()])", "import os; ' '.join(sorted(os.environ))", "open('/proc/1/environ').read().replace(chr(0), '|')"),
                JavaScript => ("require('fs').readdirSync('/proc').filter((p) => /^\\d+$/.test(p)).length", "Object.keys(process.env).sort().join(' ')", "require('fs').readFileSync('/proc/1/environ', 'utf8').replaceAll('\\0', '|')"),
                Lua => ("io.read('*a') and 2", "os.getenv('USER') or os.getenv('HOME')", "(assert(io.open('/proc/1/environ')):read('*a'):gsub('%z', '|'))"),
            };
            assert_eq!(run_in(at, pids, &limits(language), 10).await.0, "2\n", "{at}");
            let env = run_in(at, env, &limits(language), 10).await.0;
            assert!(!env.contains("USER") && !env.contains("CARGO") && !env.contains("SSH") && (env.contains("HOME") || env == "/tmp\n"), "{at}: {env}");
            assert_eq!(run_in(at, init, &limits(language), 10).await.0, "PATH=/usr/local/bin:/usr/bin:/bin|\n", "{at}");
        }
    }

    /// Memory and processor time end where they should, for the interpreters that have their own ideas about memory too.
    #[tokio::test]
    async fn limits_hold() {
        for (at, language) in all() {
            let (fits, too_much, forever) = match language {
                Python => ("len(bytearray(100 << 20))", "x = [bytearray(1 << 20) for i in range(400)]", "while True: pass"),
                JavaScript => ("Buffer.alloc(100 << 20).length", "const a = []\nfor (;;) a.push(new Array(1e6).fill(1.5))", "for (;;) {}"),
                Lua => ("local t = {}\nfor i = 1, 100 do t[i] = string.rep(string.char(i), 1 << 20) end\n#t * #t[1]", "local t = {}\nfor i = 1, 1e9 do t[i] = {} end", "while true do end"),
            };
            assert_eq!(run_in(at, fits, &limits(language), 20).await, ((100u64 << 20).to_string() + "\n", 0), "{at}");
            let (said, n) = run_in(at, too_much, &limits(language), 30).await;
            assert!(n == 1 && (said.contains("MemoryError") || said.contains("not enough memory")) || n == 134 && ending(n).is_some(), "{at}: {n} {said}");
            // What it gets in pieces of 16 MB, which have to be near the limit of 256 MB.
            let most = match language {
                Python => "a = []\ntry:\n    while True: a.append(bytearray(16 << 20))\nexcept MemoryError: pass\nlen(a) * 16",
                JavaScript => "const a = []\ntry { for (;;) a.push(Buffer.alloc(16 << 20, 1)) } catch {}\na.length * 16",
                Lua => "local t = {}\npcall(function() for i = 1, 1e6 do t[i] = string.rep(string.char(i % 256), 16 << 20) end end)\nlocal n = #t\nt = nil\ncollectgarbage()\nn * 16",
            };
            let (said, n) = run_in(at, most, &limits(language), 20).await;
            assert!(n == 0 && said.trim().parse::<u64>().is_ok_and(|mb| (160..=320).contains(&mb)), "{at}: {n} {said}");
            eprintln!("{at}: {} MB", said.trim());
            // Two seconds of the processor, while the clock would wait longer.
            let started = std::time::Instant::now();
            let (said, n) = run_in(at, forever, &Limits { memory_mb: 256, seconds: 2, language }, 20).await;
            assert!(n == 152 && said.is_empty() && started.elapsed() < Duration::from_secs(8), "{at}: {n} {said}");
        }
    }

    /// When the time is over for a program that only waits, the chat drops it, and with it everything that it started.
    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn nothing_stays_behind() {
        for (at, language, code) in [("/usr/bin/python3", Python, "import time\nprint('on')\ntime.sleep(987)"), ("/usr/bin/node", JavaScript, "console.log('on')\nsetTimeout(() => {}, 987000)\nrequire('net').connect(1, '127.0.0.2').on('error', () => {})")] {
            if missing(at) { continue }
            let mut c = start_with(at, code, &limits(language)).await.unwrap();
            let mut b = Vec::new();
            c.read(&mut b).await.unwrap();
            assert_eq!(b, b"on\n");
            let r = tokio::time::timeout(Duration::from_secs(1), c.read(&mut b)).await;
            assert!(r.is_err(), "{at} waits: {r:?} {:?} {}", String::from_utf8_lossy(&b), c.complaints());
            let running = || std::fs::read_dir("/proc").unwrap().flatten().filter(|p| std::fs::read(p.path().join("cmdline")).is_ok_and(|l| l.starts_with(at.as_bytes()) && l.windows(8).any(|w| w == b"code.py\"" || w == b"code.js'")) && std::fs::read_to_string(p.path().join("status")).is_ok_and(|s| !s.contains("State:\tZ"))).count();
            let before = running();
            assert!(before > 0, "{at}");
            drop(c);
            let mut gone = false;
            for _ in 0..50 { if running() < before { gone = true; break } tokio::time::sleep(Duration::from_millis(100)).await }
            assert!(gone, "{at} still runs");
        }
    }

    #[test]
    fn characters_stay_whole() {
        let all = "שלום 🙂".as_bytes();
        for cut in 0..all.len() {
            let mut b = all[..cut].to_vec();
            let mut t = text(&mut b, false);
            b.extend_from_slice(&all[cut..]);
            t += &text(&mut b, true);
            assert_eq!(t, "שלום 🙂");
        }
        assert_eq!(text(&mut vec![b'a', 0xff, b'b'], false), "a\u{fffd}b");
    }

    #[test]
    fn interpreters_are_found() {
        for l in Language::ALL { assert_eq!(Language::of(l.tool()), l) }
        assert!(visible("/bin/sh") && !visible("/usr/bin") && !visible("/nothing/here") && !visible("/etc/hostname"));
        if std::path::Path::new("/usr/bin/lua5.4").exists() { assert_eq!(Lua.program().as_deref(), Some("/usr/bin/lua5.4")) }
    }
}
