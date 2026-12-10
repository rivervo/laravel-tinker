//! `tinker --rust`: a Rust session through [evcxr](https://github.com/evcxr/evcxr), with the
//! application loaded.
//!
//! The command starts `evcxr` (install it with `cargo install evcxr_repl`) with your application
//! crate as a dependency and boots it once. Run code inside the application with [`t!`](crate::t):
//!
//! ```text
//! >> t!(User::query().count().await)
//! Ok(3)
//! >> let user = t!(User::find_or_fail(1).await)?;
//! >> t!(laravel::cache::get::<u64>("visits").await)
//! ```
//!
//! Each line compiles, so the first one takes as long as building the application, and later
//! ones a second or two. It needs the Rust toolchain on the machine; the Rhai shell doesn't.

use std::future::Future;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use laravel::Application;
use laravel::console::Console;

static APP: OnceLock<Application> = OnceLock::new();
static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// Keeps the application for [`run`]. The session's prelude calls it with `app::create()`.
///
/// # Panics
///
/// Panics when the runtime can't start.
pub fn boot(app: Application) {
    let _ = APP.set(app);
}

/// Runs `callback` inside the booted application and waits for it. [`t!`](crate::t) calls it.
///
/// # Panics
///
/// Panics before [`boot`], or when the application fails to boot.
pub fn run<T>(callback: impl AsyncFnOnce() -> T) -> T {
    let app = APP.get().expect("call laravel_tinker::rust::boot(app::create()) first");
    runtime().block_on(app.scope(callback))
}

/// Waits for a future outside the application, such as one that doesn't use its helpers.
pub fn wait<F: Future>(future: F) -> F::Output {
    runtime().block_on(future)
}

fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("the Tinker runtime starts")
    })
}

/// Runs the code inside the application, as `t!(User::query().count().await)`.
#[macro_export]
macro_rules! t {
    ($($code:tt)*) => {
        $crate::rust::run(async || { $($code)* })
    };
}

/// Starts the evcxr session for the `tinker --rust` command.
pub(crate) fn start(console: &mut Console, execute: Option<&str>) -> laravel::Result<u8> {
    let root = laravel::config().app.base_path.clone();
    let crate_info = CrateInfo::read(&root)?;
    let folder = std::env::temp_dir().join(format!("laravel-tinker-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join("init.evcxr"), crate_info.init())?;
    std::fs::write(folder.join("prelude.rs"), crate_info.prelude())?;

    if execute.is_none() {
        console.line(format!(
            "Rust session for {} through evcxr. The first line builds the application, which takes a while.",
            crate_info.package
        ));
        console
            .line("Run code in the application with t!(..), as in t!(User::query().count().await). Leave with :quit.");
    }
    let mut command = Command::new(std::env::var_os("TINKER_EVCXR").unwrap_or_else(|| "evcxr".into()));
    command.env("EVCXR_CONFIG_DIR", &folder).current_dir(&root);
    let status = match execute {
        None => command.status(),
        Some(code) => command.stdin(Stdio::piped()).spawn().and_then(|mut child| {
            if let Some(mut stdin) = child.stdin.take() {
                writeln!(stdin, "{code}\n:quit")?;
            }
            child.wait()
        }),
    };
    let _ = std::fs::remove_dir_all(&folder);
    match status {
        Ok(status) => Ok(u8::try_from(status.code().unwrap_or(1)).unwrap_or(1)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            console.error(
                "evcxr isn't installed. Install it with `cargo install evcxr_repl`, or set TINKER_EVCXR to its path.",
            );
            Ok(1)
        }
        Err(error) => Err(error.into()),
    }
}

/// The application crate the session depends on.
struct CrateInfo {
    root: PathBuf,
    package: String,
    library: String,
    has_models: bool,
}

impl CrateInfo {
    fn read(root: &Path) -> laravel::Result<Self> {
        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).map_err(|error| {
            laravel::Error::msg(format!(
                "tinker --rust needs the application's Cargo.toml in {}: {error}",
                root.display()
            ))
        })?;
        let package = manifest_value(&manifest, "package", "name")
            .ok_or_else(|| laravel::Error::msg("Cargo.toml has no [package] name"))?;
        let library = manifest_value(&manifest, "lib", "name").unwrap_or_else(|| package.replace('-', "_"));
        let lib_rs = std::fs::read_to_string(root.join("src/lib.rs")).unwrap_or_default();
        if lib_rs.is_empty() {
            return Err(laravel::Error::msg(
                "tinker --rust loads the application's library (src/lib.rs), as the Laravel Rust skeleton has it",
            ));
        }
        Ok(Self {
            root: root.to_owned(),
            package,
            library,
            has_models: lib_rs.contains("pub mod models"),
        })
    }

    fn init(&self) -> String {
        // `TINKER_RUST_DEP` replaces the published version, such as `{ path = "../laravel-tinker" }`.
        let tinker = std::env::var("TINKER_RUST_DEP").unwrap_or_else(|_| format!("\"={}\"", env!("CARGO_PKG_VERSION")));
        format!(
            ":dep {package} = {{ path = {root:?} }}\n:dep laravel-tinker = {tinker}\n",
            package = self.package,
            root = self.root.display().to_string(),
        )
    }

    fn prelude(&self) -> String {
        let library = &self.library;
        let models = if self.has_models {
            format!("use {library}::models::*;\n")
        } else {
            String::new()
        };
        format!("use laravel_tinker::t;\n{models}laravel_tinker::rust::boot({library}::create());\n")
    }
}

/// A `key = "value"` line from a `[section]` of a Cargo manifest, enough for `name`.
fn manifest_value(manifest: &str, section: &str, key: &str) -> Option<String> {
    let header = format!("[{section}]");
    let mut inside = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == header;
            continue;
        }
        if !inside {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name.trim() == key {
            return Some(value.trim().trim_matches('"').to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_the_package_and_library_names() {
        let manifest = "[package]\nname = \"my-app\"\nversion = \"0.1.0\"\n\n[lib]\nname = \"app\"\n";
        assert_eq!(manifest_value(manifest, "package", "name").as_deref(), Some("my-app"));
        assert_eq!(manifest_value(manifest, "lib", "name").as_deref(), Some("app"));
        assert_eq!(manifest_value("[package]\nname = \"x\"\n", "lib", "name"), None);
    }

    #[test]
    fn the_session_depends_on_the_app_and_boots_it() {
        let info = CrateInfo {
            root: PathBuf::from("/srv/app"),
            package: "my-app".into(),
            library: "app".into(),
            has_models: true,
        };
        assert!(info.init().starts_with(":dep my-app = { path = \"/srv/app\" }\n"));
        assert_eq!(
            info.prelude(),
            "use laravel_tinker::t;\nuse app::models::*;\nlaravel_tinker::rust::boot(app::create());\n"
        );
    }
}
