//! How synchronous script functions run the application's async code.
//!
//! The shell runs on a blocking thread of its own. Each call into the application spawns a task
//! on the command's runtime, inside the command's context, and waits for it, so database queries,
//! the cache and every other helper work as they do in the command itself.

use std::cell::RefCell;
use std::future::Future;

use laravel::context::Context;
use laravel_console::console::Invoke;
use tokio::runtime::Handle;

#[derive(Clone)]
pub(crate) struct Bridge {
    handle: Handle,
    context: Context,
    /// How the running command runs another, for `Artisan::call`: only inside the `tinker` command.
    invoke: Option<Invoke>,
}

thread_local! {
    static BRIDGE: RefCell<Option<Bridge>> = const { RefCell::new(None) };
}

impl Bridge {
    /// The bridge to the current task's runtime and application context.
    ///
    /// # Errors
    ///
    /// Fails outside the application: a command, a request or `Application::scope`.
    pub(crate) fn current() -> laravel::Result<Self> {
        let context = Context::current().ok_or_else(|| {
            laravel::Error::msg("Tinker runs inside the application: in a command or `Application::scope`")
        })?;
        Ok(Self {
            handle: Handle::current(),
            context,
            invoke: None,
        })
    }

    /// Lets `Artisan::call` run the application's commands.
    pub(crate) fn with_invoke(mut self, invoke: Invoke) -> Self {
        self.invoke = Some(invoke);
        self
    }

    /// Makes this bridge the one that [`block_on`] uses on the current thread.
    pub(crate) fn enter(self) {
        BRIDGE.with(|bridge| *bridge.borrow_mut() = Some(self));
    }

    /// Runs `work` on a blocking thread that can reach the application through [`block_on`].
    pub(crate) async fn run<T: Send + 'static>(self, work: impl FnOnce() -> T + Send + 'static) -> laravel::Result<T> {
        tokio::task::spawn_blocking(move || {
            self.enter();
            work()
        })
        .await
        .map_err(|error| laravel::Error::msg(format!("the Tinker shell stopped: {error}")))
    }
}

/// Runs an async piece of the application from a Tinker function and waits for its result.
///
/// Use it in the functions you add with
/// [`TinkerServiceProvider::extend`](crate::TinkerServiceProvider::extend):
///
/// ```ignore
/// engine.register_fn("active_users", || -> Result<i64, Box<rhai::EvalAltResult>> {
///     laravel_tinker::block_on(async { User::query().filter(User::active.eq(true)).count().await })
///         .map(|count| count as i64)
///         .map_err(laravel_tinker::script_error)
/// });
/// ```
///
/// # Errors
///
/// Returns the future's error, or an error when it's called outside a Tinker shell or the task
/// panics.
pub fn block_on<T, F>(future: F) -> laravel::Result<T>
where
    F: Future<Output = laravel::Result<T>> + Send + 'static,
    T: Send + 'static,
{
    let bridge = BRIDGE
        .with(|bridge| bridge.borrow().clone())
        .ok_or_else(|| laravel::Error::msg("`laravel_tinker::block_on` works only inside a Tinker shell"))?;
    let task = bridge.handle.spawn(bridge.context.clone().scope(future));
    bridge
        .handle
        .block_on(task)
        .map_err(|error| laravel::Error::msg(format!("the task panicked: {error}")))?
}

/// The running command's way to run another, when the shell runs as the `tinker` command.
pub(crate) fn invoke() -> Option<Invoke> {
    BRIDGE.with(|bridge| bridge.borrow().as_ref().and_then(|bridge| bridge.invoke.clone()))
}

/// Turns an application error into a script error, for the functions you add to Tinker.
pub fn script_error(error: impl std::fmt::Display) -> Box<rhai::EvalAltResult> {
    error.to_string().into()
}
