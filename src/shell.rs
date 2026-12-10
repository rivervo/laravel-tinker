//! The shell: a Rhai engine with the application's bindings, the variables and functions a
//! session defines, and the interactive prompt.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use rhai::{AST, Dynamic, Engine, EvalAltResult, ParseErrorType, Scope};
use rustyline::completion::{Completer, Pair};
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::validate::{ValidationContext, ValidationResult, Validator};
use rustyline::{Context, Editor, Helper};

use crate::Setup;
use crate::value::render;

pub(crate) struct Shell {
    engine: Engine,
    scope: Scope<'static>,
    /// The functions the session has defined so far.
    functions: AST,
    /// What scripts printed since the last [`take_output`](Self::take_output).
    output: Rc<RefCell<String>>,
    completions: Vec<String>,
    models: Vec<&'static str>,
}

/// What one input did.
pub(crate) enum Outcome {
    /// The input's value, unless it had none.
    Value(Option<Dynamic>),
    /// The input failed; the message says why.
    Error(String),
}

impl Shell {
    pub(crate) fn new(setup: &Setup) -> Self {
        let mut engine = Engine::new();
        engine.set_max_expr_depths(256, 256);
        let output = Rc::new(RefCell::new(String::new()));
        let printed = Rc::clone(&output);
        engine.on_print(move |text| {
            let mut out = printed.borrow_mut();
            out.push_str(text);
            out.push('\n');
        });
        let debugged = Rc::clone(&output);
        engine.on_debug(move |text, _, _| {
            let mut out = debugged.borrow_mut();
            out.push_str(text);
            out.push('\n');
        });
        // `dump(value)` prints a value as the shell shows results, as Laravel's `dump` does.
        let dumped = Rc::clone(&output);
        engine.register_fn("dump", move |value: Dynamic| {
            let mut out = dumped.borrow_mut();
            out.push_str(&render(&value));
            out.push('\n');
            value
        });
        crate::bindings::register(&mut engine, &setup.models);
        for extend in &setup.extensions {
            extend(&mut engine);
        }

        Self {
            engine,
            scope: Scope::new(),
            functions: AST::empty(),
            output,
            completions: crate::bindings::completions(&setup.models),
            models: setup.models.iter().map(|model| model.name).collect(),
        }
    }

    /// Runs `code` in the session, so later inputs see its variables and functions.
    pub(crate) fn eval(&mut self, code: &str) -> Outcome {
        let code = laravel_syntax(code);
        let ast = match self.engine.compile_with_scope(&self.scope, &code) {
            Ok(ast) => ast,
            Err(error) => return Outcome::Error(error.to_string()),
        };
        self.functions = self.functions.merge(&ast.clone_functions_only());
        let program = self.functions.merge(&ast);
        match self.engine.eval_ast_with_scope::<Dynamic>(&mut self.scope, &program) {
            Ok(value) if value.is_unit() => Outcome::Value(None),
            Ok(value) => Outcome::Value(Some(value)),
            Err(error) => Outcome::Error(message(&error)),
        }
    }

    /// Runs a script file in the session, as Tinker's `include` argument does.
    pub(crate) fn include(&mut self, path: &Path) -> Outcome {
        match std::fs::read_to_string(path) {
            Ok(code) => self.eval(&code),
            Err(error) => Outcome::Error(format!("can't read {}: {error}", path.display())),
        }
    }

    /// Takes what scripts printed since the last call.
    pub(crate) fn take_output(&self) -> String {
        std::mem::take(&mut *self.output.borrow_mut())
    }

    /// The prompt, until `exit` or Ctrl+D.
    pub(crate) fn repl(&mut self) -> laravel::Result<()> {
        let helper = ShellHelper {
            names: Rc::new(RefCell::new(self.completions.clone())),
        };
        let names = Rc::clone(&helper.names);
        let mut editor: Editor<ShellHelper, rustyline::history::FileHistory> =
            Editor::new().map_err(|error| laravel::Error::msg(error.to_string()))?;
        editor.set_helper(Some(helper));
        let history = history_path();
        if let Some(history) = &history {
            let _ = editor.load_history(history);
        }

        println!(
            "Tinker for Laravel Rust {} (Rhai). Type `help` for examples and `exit` to leave.",
            env!("CARGO_PKG_VERSION")
        );
        loop {
            match editor.readline("> ") {
                Ok(line) => {
                    let input = line.trim();
                    if input.is_empty() {
                        continue;
                    }
                    let _ = editor.add_history_entry(input);
                    match input.trim_end_matches(';') {
                        "exit" | "quit" | "exit()" | "quit()" => break,
                        "help" => {
                            println!("{}", help(&self.models));
                            continue;
                        }
                        "models" => {
                            println!("{}", self.models_line());
                            continue;
                        }
                        "ls" => {
                            println!("{}", self.variables_line());
                            continue;
                        }
                        _ => {}
                    }
                    let outcome = self.eval(input);
                    print!("{}", self.take_output());
                    match outcome {
                        Outcome::Value(Some(value)) => println!("= {}", render(&value)),
                        Outcome::Value(None) => {}
                        Outcome::Error(error) => eprintln!("\n   ERROR  {error}\n"),
                    }
                    let mut all = self.completions.clone();
                    all.extend(self.scope.iter().map(|(name, _, _)| name.to_owned()));
                    *names.borrow_mut() = all;
                }
                Err(ReadlineError::Interrupted) => {}
                Err(ReadlineError::Eof) => break,
                Err(error) => return Err(laravel::Error::msg(error.to_string())),
            }
        }
        if let Some(history) = &history {
            if let Some(folder) = history.parent() {
                let _ = std::fs::create_dir_all(folder);
            }
            let _ = editor.save_history(history);
        }
        Ok(())
    }

    fn models_line(&self) -> String {
        if self.models.is_empty() {
            "No models. Add them with `TinkerServiceProvider::new().model::<User>()`.".to_owned()
        } else {
            self.models.join(", ")
        }
    }

    fn variables_line(&self) -> String {
        let names: Vec<&str> = self.scope.iter().map(|(name, _, _)| name).collect();
        if names.is_empty() {
            "No variables yet.".to_owned()
        } else {
            names.join(", ")
        }
    }
}

/// Rewrites Laravel spellings that Rhai reserves: `call` is a Rhai keyword, so `Artisan::call(..)`
/// runs as `Artisan::run(..)`.
fn laravel_syntax(code: &str) -> std::borrow::Cow<'_, str> {
    const CALL: &str = "Artisan::call";
    if !code.contains(CALL) {
        return code.into();
    }
    let mut out = String::with_capacity(code.len());
    let mut rest = code;
    while let Some(index) = rest.find(CALL) {
        let after = &rest[index + CALL.len()..];
        let is_call = after.trim_start().starts_with('(');
        let starts_word = rest[..index]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == ':'));
        out.push_str(&rest[..index]);
        out.push_str(if is_call && starts_word { "Artisan::run" } else { CALL });
        rest = after;
    }
    out.push_str(rest);
    out.into()
}

/// An error without Rhai's call-chain wrappers, with its position when it has one.
fn message(error: &EvalAltResult) -> String {
    match error {
        EvalAltResult::ErrorInFunctionCall(_, _, inner, _) | EvalAltResult::ErrorInModule(_, inner, _) => {
            message(inner)
        }
        EvalAltResult::ErrorRuntime(value, _) if value.is_string() => value.to_string(),
        other => other.to_string(),
    }
}

/// Where the prompt keeps its history, as PsySH keeps it under `~/.config/psysh`.
fn history_path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(config.join("laravel-tinker").join("history"))
}

fn help(models: &[&str]) -> String {
    let model = models.first().copied().unwrap_or("User");
    format!(
        r#"Tinker runs Rhai, a small scripting language, with your application loaded.

  DB::table("users").where("votes", ">", 100).order_by("id", "desc").limit(5).get()
  DB::table("users").where("email", "taylor@example.com").first()
  DB::table("users").count()                    DB::table("orders").sum("total")
  DB::table("users").where("id", 1).update(#{{name: "Taylor"}})
  DB::select("select * from users where id = ?", [1])
  DB::connection("reporting").table("events").count()
  {model}::find(1)        {model}::where("active", true).latest().get()        {model}::count()
  Cache::get("key")       Cache::put("key", "value", 60)       Cache::forget("key")
  Artisan::call("cache:clear")
  config("app.env")       env("APP_URL")       now()       dump(value)

  let user = {model}::find(1);   user.email        fn twice(x) {{ x * 2 }}

Shell commands: help, models, ls (variables), exit."#
    )
}

struct ShellHelper {
    names: Rc<RefCell<Vec<String>>>,
}

impl Completer for ShellHelper {
    type Candidate = Pair;

    fn complete(&self, line: &str, pos: usize, _: &Context<'_>) -> rustyline::Result<(usize, Vec<Pair>)> {
        let before = &line[..pos];
        let start = before
            .rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
            .map_or(0, |index| index + 1);
        let word = &before[start..];
        if word.is_empty() {
            return Ok((pos, Vec::new()));
        }
        let mut candidates: Vec<Pair> = self
            .names
            .borrow()
            .iter()
            .filter(|name| name.starts_with(word))
            .map(|name| Pair {
                display: name.clone(),
                replacement: name.clone(),
            })
            .collect();
        candidates.dedup_by(|a, b| a.replacement == b.replacement);
        Ok((start, candidates))
    }
}

impl Hinter for ShellHelper {
    type Hint = String;
}

impl Highlighter for ShellHelper {}

impl Validator for ShellHelper {
    fn validate(&self, context: &mut ValidationContext<'_>) -> rustyline::Result<ValidationResult> {
        Ok(if is_incomplete(context.input()) {
            ValidationResult::Incomplete
        } else {
            ValidationResult::Valid(None)
        })
    }
}

impl Helper for ShellHelper {}

/// Whether `code` stops in the middle, such as an unclosed `{`, so the prompt asks for more lines.
pub(crate) fn is_incomplete(code: &str) -> bool {
    let Err(error) = Engine::new_raw().compile(code) else {
        return false;
    };
    match *error.0 {
        ParseErrorType::UnexpectedEOF => true,
        // A missing `}`, `]` or `)` reported past the last character: the input stops early.
        ParseErrorType::MissingToken(..) => {
            let lines: Vec<&str> = code.lines().collect();
            let last = lines.last().map_or(0, |line| line.chars().count());
            error.1.line() == Some(lines.len().max(1)) && error.1.position().is_some_and(|column| column > last)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unclosed_blocks_ask_for_more_lines() {
        assert!(is_incomplete("fn twice(x) {"));
        assert!(is_incomplete("let rows = ["));
        assert!(!is_incomplete("let x = 1;"));
        assert!(!is_incomplete("fn twice(x) { x * 2 }"));
        assert!(is_incomplete("let x = (1 +"));
        assert!(!is_incomplete("let = ;"));
    }

    #[test]
    fn artisan_call_runs_as_artisan_run() {
        assert_eq!(
            laravel_syntax(r#"Artisan::call("cache:clear")"#),
            r#"Artisan::run("cache:clear")"#
        );
        assert_eq!(
            laravel_syntax("let x = Artisan::call (\"a\"); 1"),
            "let x = Artisan::run (\"a\"); 1"
        );
        assert_eq!(laravel_syntax("MyArtisan::call(1)"), "MyArtisan::call(1)");
        assert_eq!(laravel_syntax("1 + 1"), "1 + 1");
    }
}
