//! Tinker for [Laravel Rust](https://crates.io/crates/laravel-rust): an unofficial port of
//! [laravel/tinker](https://github.com/laravel/tinker) by Rivervo.
//!
//! `app tinker` opens an interactive console with the application booted. You type
//! [Rhai](https://rhai.rs), a small scripting language, so every line runs at once, with no
//! compiler on the server:
//!
//! ```text
//! > User::where("votes", ">", 100).latest().limit(5).get()
//! > DB::table("users").where("id", 1).update(#{name: "Taylor"})
//! > Cache::forget("settings")
//! > Artisan::call("cache:clear")
//! ```
//!
//! `app tinker --rust` writes Rust instead, through [evcxr](https://github.com/evcxr/evcxr).
//!
//! Register the provider, with the models the shell should know by name:
//!
//! ```ignore
//! Application::configure()
//!     .with_providers(|providers| {
//!         providers.add(laravel_tinker::TinkerServiceProvider::new().model::<User>().model::<Post>());
//!     })
//! ```

mod artisan;
mod bindings;
mod command;
mod runtime;
pub mod rust;
mod shell;
mod value;

use std::sync::Arc;

use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::model::Model;

pub use command::Tinker;
pub use rhai;
pub use runtime::{block_on, script_error};

use bindings::ModelInfo;
use shell::{Outcome, Shell};

type Extension = Arc<dyn Fn(&mut rhai::Engine) + Send + Sync>;

/// The models and functions the shell gets, from [`TinkerServiceProvider`].
#[derive(Clone, Default)]
pub(crate) struct Setup {
    pub(crate) models: Vec<ModelInfo>,
    pub(crate) extensions: Vec<Extension>,
}

/// Registers the `tinker` command, with the models and functions its shell knows.
#[derive(Clone, Default)]
pub struct TinkerServiceProvider {
    setup: Setup,
}

impl TinkerServiceProvider {
    /// Creates the provider.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Lets scripts reach the model by its struct's name, as in `User::find(1)`.
    ///
    /// Model functions read rows as maps of columns. Saving through a model's hooks isn't ported:
    /// write with `DB::table(..)` (see the README).
    #[must_use]
    pub fn model<M: Model>(self) -> Self {
        let name = M::META.name;
        self.model_as::<M>(name)
    }

    /// Lets scripts reach the model under another name, such as `Admin` for a second `User` model.
    #[must_use]
    pub fn model_as<M: Model>(mut self, name: &'static str) -> Self {
        let meta = &M::META;
        self.setup.models.retain(|model| model.name != name);
        self.setup.models.push(ModelInfo {
            name,
            table: meta.table,
            key: meta.key.name(),
            connection: meta.connection,
            columns: meta.columns.iter().map(|field| field.name).collect(),
        });
        self
    }

    /// Adds your own functions, types or modules to the shell's engine.
    ///
    /// ```ignore
    /// TinkerServiceProvider::new().extend(|engine| {
    ///     engine.register_fn("refund", |order_id: i64| -> Result<bool, Box<rhai::EvalAltResult>> {
    ///         laravel_tinker::block_on(async move { crate::billing::refund(order_id).await })
    ///             .map_err(laravel_tinker::script_error)
    ///     });
    /// })
    /// ```
    #[must_use]
    pub fn extend(mut self, extend: impl Fn(&mut rhai::Engine) + Send + Sync + 'static) -> Self {
        self.setup.extensions.push(Arc::new(extend));
        self
    }
}

impl ServiceProvider for TinkerServiceProvider {
    fn register(&self, app: &mut Registrar) {
        app.commands().add::<Tinker>();
        app.instance(self.setup.clone());
    }
}

/// Runs `code` in a new shell, as `tinker --execute` does, and returns what it printed followed
/// by its value. Use it in tests, or to run a script from your own code.
///
/// # Errors
///
/// Fails when the script fails, or outside the application.
pub async fn execute(code: impl Into<String>) -> laravel::Result<String> {
    let code = code.into();
    let setup = laravel::resolve::<Setup>()
        .await
        .map(|setup| (*setup).clone())
        .unwrap_or_default();
    let bridge = runtime::Bridge::current()?;
    bridge
        .run(move || {
            let mut shell = Shell::new(&setup);
            let outcome = shell.eval(&code);
            let mut out = shell.take_output();
            match outcome {
                Outcome::Value(Some(value)) => out.push_str(&value::render(&value)),
                Outcome::Value(None) => {}
                Outcome::Error(error) => return Err(laravel::Error::msg(error)),
            }
            Ok(out.trim_end().to_owned())
        })
        .await?
}
