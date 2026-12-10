//! The `tinker` command.

use std::path::PathBuf;

use laravel::console::{Console, clap};

use crate::Setup;
use crate::runtime::Bridge;
use crate::shell::{Outcome, Shell};
use crate::value::render;

/// Interact with your application
#[derive(clap::Parser)]
#[command(name = "tinker")]
pub struct Tinker {
    /// Include file(s) before starting tinker
    include: Vec<PathBuf>,
    /// Execute the given code using Tinker
    #[arg(long, short = 'e')]
    execute: Option<String>,
    /// Write Rust instead of Rhai: start an evcxr session with the application loaded
    #[arg(long)]
    rust: bool,
}

#[laravel::console::command]
impl Tinker {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        if self.rust {
            return crate::rust::start(console, self.execute.as_deref());
        }
        let setup = laravel::resolve::<Setup>()
            .await
            .map(|setup| (*setup).clone())
            .unwrap_or_default();
        let bridge = Bridge::current()?.with_invoke(laravel_console::console::Invoke::current());
        let Self { include, execute, .. } = self;

        let (lines, failed) = bridge
            .run(move || {
                let mut shell = Shell::new(&setup);
                let mut lines = Vec::new();
                for path in &include {
                    let outcome = shell.include(path);
                    if let Some(line) = report(&shell, outcome, false, &mut lines) {
                        return Ok((lines, Some(line)));
                    }
                }
                match execute {
                    Some(code) => {
                        let outcome = shell.eval(&code);
                        let failed = report(&shell, outcome, true, &mut lines);
                        Ok((lines, failed))
                    }
                    None => {
                        // The prompt prints for itself; flush what the included files printed first.
                        for line in lines.drain(..) {
                            println!("{line}");
                        }
                        shell.repl().map(|()| (lines, None))
                    }
                }
            })
            .await??;

        for line in lines {
            console.line(line);
        }
        if let Some(error) = failed {
            console.error(error);
            return Ok(1);
        }
        Ok(0)
    }
}

/// Collects what an input printed and its value; returns the error when it failed.
fn report(shell: &Shell, outcome: Outcome, show_value: bool, lines: &mut Vec<String>) -> Option<String> {
    let printed = shell.take_output();
    lines.extend(printed.lines().map(str::to_owned));
    match outcome {
        Outcome::Value(Some(value)) if show_value => {
            lines.push(render(&value));
            None
        }
        Outcome::Value(_) => None,
        Outcome::Error(error) => Some(error),
    }
}
