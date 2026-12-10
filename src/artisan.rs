//! `Artisan::call`: run another command of the application from the shell.

use std::ffi::OsString;

use laravel_console::console::{Console, ConsoleInternals, Invoke};

/// Runs `args`, such as `["cache:clear"]`, as the application's binary would, writing to
/// the terminal, and returns the exit status.
pub(crate) async fn call(invoke: Invoke, args: Vec<OsString>) -> u8 {
    let mut console = Console::terminal();
    (invoke.0)(args, &mut console).await
}
