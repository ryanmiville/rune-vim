//! A small synchronous client for Neovim's msgpack-RPC API over `nvim --embed`.

use std::io::{BufReader, BufWriter, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use rmpv::Value;

pub struct Nvim {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

/// The state both sides are compared on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub lines: Vec<String>,
    pub mode: String,
    /// (line, byte column), from zero.
    pub cursor: (usize, usize),
    /// Visual mode's other end, as (line, byte column).
    pub anchor: Option<(usize, usize)>,
    /// The unnamed register and whether it's linewise.
    pub register: (String, bool),
}

impl Nvim {
    /// Starts `nvim` (or `$RUNE_VIM_NVIM`) with no config, or None when it isn't installed.
    pub fn start() -> Option<Nvim> {
        let bin = std::env::var("RUNE_VIM_NVIM").unwrap_or_else(|_| "nvim".into());
        let mut child = Command::new(bin)
            .args(["--embed", "--headless", "--clean", "-n", "-i", "NONE"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdin = BufWriter::new(child.stdin.take()?);
        let stdout = BufReader::new(child.stdout.take()?);
        let mut nvim = Nvim { child, stdin, stdout, next_id: 1 };
        nvim.command("set tabstop=4 shiftwidth=4 expandtab autoindent nostartofline");
        Some(nvim)
    }

    pub fn request(&mut self, method: &str, args: Vec<Value>) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let msg = Value::Array(vec![0.into(), id.into(), method.into(), Value::Array(args)]);
        rmpv::encode::write_value(&mut self.stdin, &msg).unwrap();
        self.stdin.flush().unwrap();
        loop {
            let v = rmpv::decode::read_value(&mut self.stdout).expect("nvim closed its output");
            let Value::Array(a) = v else { continue };
            if a.first().and_then(Value::as_u64) == Some(1) && a.get(1).and_then(Value::as_u64) == Some(id) {
                if !a[2].is_nil() {
                    panic!("nvim {method}: {}", a[2]);
                }
                return a[3].clone();
            }
        }
    }

    pub fn command(&mut self, cmd: &str) {
        self.request("nvim_command", vec![cmd.into()]);
    }

    fn call(&mut self, f: &str, args: Vec<Value>) -> Value {
        self.request("nvim_call_function", vec![f.into(), Value::Array(args)])
    }

    /// A fresh buffer holding `text` with the cursor at byte `cursor`, no undo history and
    /// empty registers.
    pub fn load(&mut self, text: &str, cursor: usize) {
        // Back to Normal mode, whatever the last case left.
        self.input("<C-\\><C-n>");
        self.command("enew!");
        self.command("set undolevels=-1");
        let lines: Vec<Value> = text.split('\n').map(Value::from).collect();
        self.request("nvim_buf_set_lines", vec![0.into(), 0.into(), (-1).into(), false.into(), Value::Array(lines)]);
        self.command("set undolevels=1000");
        let line = text[..cursor].matches('\n').count();
        let col = cursor - text[..cursor].rfind('\n').map_or(0, |i| i + 1);
        self.request("nvim_win_set_cursor", vec![0.into(), Value::Array(vec![(line as i64 + 1).into(), (col as i64).into()])]);
        for r in ["\"", "0", "1", "2", "-", "a", "b"] {
            self.call("setreg", vec![r.into(), "".into()]);
        }
    }

    pub fn input(&mut self, keys: &str) {
        self.request("nvim_input", vec![keys.into()]);
        // A request waits for typed input to be handled first.
        self.request("nvim_eval", vec!["1".into()]);
    }

    pub fn state(&mut self) -> State {
        let lines = self.request("nvim_buf_get_lines", vec![0.into(), 0.into(), (-1).into(), false.into()]);
        let lines = lines.as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect();
        let mode = self.request("nvim_get_mode", vec![]);
        let mode = mode.as_map().unwrap().iter().find(|(k, _)| k.as_str() == Some("mode")).unwrap().1.as_str().unwrap().to_owned();
        let cur = self.request("nvim_win_get_cursor", vec![0.into()]);
        let cur = cur.as_array().unwrap();
        let cursor = (cur[0].as_u64().unwrap() as usize - 1, cur[1].as_u64().unwrap() as usize);
        let anchor = if mode == "v" || mode == "V" {
            let v = self.call("getpos", vec!["v".into()]);
            let v = v.as_array().unwrap();
            Some((v[1].as_u64().unwrap() as usize - 1, v[2].as_u64().unwrap() as usize - 1))
        } else {
            None
        };
        let reg = self.call("getreg", vec!["\"".into()]).as_str().unwrap_or("").to_owned();
        let regtype = self.call("getregtype", vec!["\"".into()]).as_str().unwrap_or("").to_owned();
        let linewise = regtype == "V";
        let reg = if linewise { reg.strip_suffix('\n').unwrap_or(&reg).to_owned() } else { reg };
        State { lines, mode, cursor, anchor, register: (reg, linewise) }
    }
}

impl Drop for Nvim {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
