//! Shell integration: Fenstr's rc files (written to `$XDG_DATA_HOME/fenstr/`) are
//! injected without touching the user's dotfiles; they source the user's config, then
//! report the cwd (OSC 7), prompt/command marks (OSC 133) and the command line
//! (OSC 6973), and start starship.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::status::hooks;
use crate::terminal::pty::ShellCommand;

/// Files written to the integration directory, relative to it.
const FILES: &[(&str, &str)] = &[
    (BASH_RC, include_str!("../../assets/shell/bashrc")),
    (
        "zsh/.zshenv",
        include_str!("../../assets/shell/zsh/.zshenv"),
    ),
    (
        "zsh/.zprofile",
        include_str!("../../assets/shell/zsh/.zprofile"),
    ),
    ("zsh/.zshrc", include_str!("../../assets/shell/zsh/.zshrc")),
    (FISH_INIT, include_str!("../../assets/shell/fenstr.fish")),
    (STARSHIP_TOML, include_str!("../../assets/starship.toml")),
    (hooks::HOOK_SCRIPT, hooks::SCRIPT),
];
const BASH_RC: &str = "bashrc";
const ZSH_DIR: &str = "zsh";
const FISH_INIT: &str = "fenstr.fish";
const STARSHIP_TOML: &str = "starship.toml";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    Bash,
    Zsh,
    Fish,
    /// Runs as is, without integration.
    Other,
}

impl ShellKind {
    pub fn detect(program: &str) -> Self {
        let name = program.rsplit('/').next().unwrap_or(program);
        match name.trim_start_matches('-') {
            "bash" => Self::Bash,
            "zsh" => Self::Zsh,
            "fish" => Self::Fish,
            _ => Self::Other,
        }
    }
}

/// `starship_config`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StarshipConfig {
    /// The user's own config if they have one, else [`Self::Builtin`].
    Auto,
    /// Fenstr's embedded `starship.toml`.
    Builtin,
    /// The user's own config: `STARSHIP_CONFIG` is left alone.
    User,
    Path(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptOptions {
    pub use_starship: bool,
    pub starship_config: StarshipConfig,
}

/// Where the integration files live once [`install`]ed.
#[derive(Debug, Clone)]
pub struct Integration {
    dir: PathBuf,
}

impl Integration {
    /// The Claude Code hook script.
    pub fn hook_script(&self) -> PathBuf {
        self.dir.join(hooks::HOOK_SCRIPT)
    }
}

/// `$XDG_DATA_HOME/fenstr`.
pub fn default_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.data_dir().join("fenstr"))
}

/// Writes the integration files into `dir`, rewriting only those that changed (a
/// running shell may be reading them). Atomic per file.
pub fn install(dir: &Path) -> io::Result<Integration> {
    for (name, content) in FILES {
        let path = dir.join(name);
        // Scripts Claude Code runs directly must be executable.
        let mode = if name.ends_with(".sh") { 0o755 } else { 0o644 };
        let up_to_date = std::fs::read(&path).is_ok_and(|old| old == content.as_bytes())
            && std::fs::metadata(&path).is_ok_and(|m| m.permissions().mode() & 0o777 == mode);
        if up_to_date {
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        std::fs::write(&tmp, content)?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(Integration {
        dir: dir.to_path_buf(),
    })
}

/// Quotes `s` for fish (single quotes; only `\` and `'` are special inside).
fn fish_quote(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// The command and extra environment to start `shell` with. Without an
/// [`Integration`] (files could not be written) the shell runs as is.
/// The user configured starship: `$STARSHIP_CONFIG` names a file, or starship's default
/// `~/.config/starship.toml` exists.
fn has_user_starship_config(env_var: &impl Fn(&str) -> Option<String>) -> bool {
    let set = env_var("STARSHIP_CONFIG").filter(|p| !p.is_empty());
    let default = env_var("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| format!("{h}/.config/starship.toml"));
    set.or(default).is_some_and(|p| Path::new(&p).is_file())
}

pub fn prepare(
    integration: Option<&Integration>,
    mut shell: ShellCommand,
    prompt: &PromptOptions,
    env_var: impl Fn(&str) -> Option<String>,
) -> (ShellCommand, Vec<(String, String)>) {
    let mut env = Vec::new();
    let builtin = || integration.map(|i| i.dir.join(STARSHIP_TOML));
    let starship_config = match &prompt.starship_config {
        StarshipConfig::Auto if has_user_starship_config(&env_var) => None,
        StarshipConfig::Auto | StarshipConfig::Builtin => builtin(),
        StarshipConfig::User => None,
        StarshipConfig::Path(p) => Some(p.clone()),
    };
    if let Some(cfg) = starship_config {
        let cfg = cfg.to_string_lossy().into_owned();
        // Directly for shells without integration; the rc files re-export it after
        // the user's config so it wins over a STARSHIP_CONFIG set there.
        env.push(("STARSHIP_CONFIG".to_owned(), cfg.clone()));
        env.push(("FENSTR_STARSHIP_CONFIG".to_owned(), cfg));
    }
    if prompt.use_starship {
        env.push(("FENSTR_USE_STARSHIP".to_owned(), "1".to_owned()));
    }

    let Some(integration) = integration else {
        return (shell, env);
    };
    let dir = &integration.dir;
    match ShellKind::detect(&shell.program) {
        // `--rcfile` can't be combined with arbitrary user arguments (e.g. `-l`).
        ShellKind::Bash if shell.args.is_empty() => {
            shell.args = vec![
                "--rcfile".to_owned(),
                dir.join(BASH_RC).to_string_lossy().into_owned(),
                "-i".to_owned(),
            ];
        }
        ShellKind::Zsh => {
            if let Some(original) = env_var("ZDOTDIR") {
                env.push(("FENSTR_ORIG_ZDOTDIR".to_owned(), original));
            }
            env.push((
                "ZDOTDIR".to_owned(),
                dir.join(ZSH_DIR).to_string_lossy().into_owned(),
            ));
        }
        ShellKind::Fish => {
            let init = dir.join(FISH_INIT);
            shell.args.push("-C".to_owned());
            shell
                .args
                .push(format!("source {}", fish_quote(&init.to_string_lossy())));
        }
        ShellKind::Bash | ShellKind::Other => {}
    }
    (shell, env)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULTS: PromptOptions = PromptOptions {
        use_starship: true,
        starship_config: StarshipConfig::Builtin,
    };

    #[test]
    fn auto_prefers_the_users_starship_config() {
        let home = std::env::temp_dir().join(format!("fenstr-starship-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".config")).unwrap();
        let home_str = home.to_string_lossy().into_owned();
        let auto = PromptOptions {
            use_starship: true,
            starship_config: StarshipConfig::Auto,
        };
        let env_with = |starship: Option<String>| {
            let home = home_str.clone();
            move |k: &str| match k {
                "HOME" => Some(home.clone()),
                "STARSHIP_CONFIG" => starship.clone(),
                _ => None,
            }
        };
        let starship_env = |env_var| {
            let (_, env) = prepare(Some(&integration()), sh("/bin/bash"), &auto, env_var);
            get(&env, "STARSHIP_CONFIG").map(str::to_owned)
        };

        // No config of their own: Fenstr's prompt.
        assert_eq!(
            starship_env(env_with(None)).as_deref(),
            Some("/data/fenstr/starship.toml")
        );
        // ~/.config/starship.toml exists: left alone.
        std::fs::write(home.join(".config/starship.toml"), "").unwrap();
        assert_eq!(starship_env(env_with(None)), None);
        // $STARSHIP_CONFIG pointing nowhere doesn't count.
        let missing = home.join("nope.toml").to_string_lossy().into_owned();
        assert!(starship_env(env_with(Some(missing))).is_some());
        std::fs::remove_dir_all(&home).unwrap();
    }

    fn sh(program: &str) -> ShellCommand {
        ShellCommand {
            program: program.to_owned(),
            args: Vec::new(),
        }
    }

    fn integration() -> Integration {
        Integration {
            dir: PathBuf::from("/data/fenstr"),
        }
    }

    fn get<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
        env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    #[test]
    fn detects_shells() {
        assert_eq!(ShellKind::detect("/usr/bin/bash"), ShellKind::Bash);
        assert_eq!(ShellKind::detect("-zsh"), ShellKind::Zsh);
        assert_eq!(ShellKind::detect("fish"), ShellKind::Fish);
        assert_eq!(ShellKind::detect("/bin/dash"), ShellKind::Other);
    }

    #[test]
    fn bash_gets_the_rcfile() {
        let (cmd, env) = prepare(Some(&integration()), sh("/bin/bash"), &DEFAULTS, |_| None);
        assert_eq!(cmd.args, ["--rcfile", "/data/fenstr/bashrc", "-i"]);
        assert_eq!(
            get(&env, "STARSHIP_CONFIG"),
            Some("/data/fenstr/starship.toml")
        );
        assert_eq!(get(&env, "FENSTR_USE_STARSHIP"), Some("1"));
        // Bash with its own arguments runs as configured.
        let custom = ShellCommand {
            program: "bash".into(),
            args: vec!["-l".into()],
        };
        let (cmd, _) = prepare(Some(&integration()), custom, &DEFAULTS, |_| None);
        assert_eq!(cmd.args, ["-l"]);
    }

    #[test]
    fn zsh_keeps_the_users_zdotdir() {
        let (cmd, env) = prepare(Some(&integration()), sh("zsh"), &DEFAULTS, |k| {
            (k == "ZDOTDIR").then(|| "/home/u/.config/zsh".to_owned())
        });
        assert!(cmd.args.is_empty());
        assert_eq!(get(&env, "ZDOTDIR"), Some("/data/fenstr/zsh"));
        assert_eq!(
            get(&env, "FENSTR_ORIG_ZDOTDIR"),
            Some("/home/u/.config/zsh")
        );
        let (_, env) = prepare(Some(&integration()), sh("zsh"), &DEFAULTS, |_| None);
        assert_eq!(get(&env, "FENSTR_ORIG_ZDOTDIR"), None);
    }

    #[test]
    fn fish_sources_the_init_file() {
        let odd = Integration {
            dir: PathBuf::from("/data/it's here"),
        };
        let (cmd, _) = prepare(Some(&odd), sh("/usr/bin/fish"), &DEFAULTS, |_| None);
        assert_eq!(cmd.args, ["-C", r"source '/data/it\'s here/fenstr.fish'"]);
    }

    #[test]
    fn starship_options() {
        let user = PromptOptions {
            use_starship: false,
            starship_config: StarshipConfig::User,
        };
        let (_, env) = prepare(Some(&integration()), sh("bash"), &user, |_| None);
        assert_eq!(get(&env, "STARSHIP_CONFIG"), None);
        assert_eq!(get(&env, "FENSTR_USE_STARSHIP"), None);
        let path = PromptOptions {
            use_starship: true,
            starship_config: StarshipConfig::Path("/p.toml".into()),
        };
        let (_, env) = prepare(None, sh("bash"), &path, |_| None);
        assert_eq!(get(&env, "FENSTR_STARSHIP_CONFIG"), Some("/p.toml"));
    }

    #[test]
    fn other_shells_and_no_integration_run_as_is() {
        let (cmd, env) = prepare(Some(&integration()), sh("/bin/dash"), &DEFAULTS, |_| None);
        assert!(cmd.args.is_empty());
        assert_eq!(
            get(&env, "STARSHIP_CONFIG"),
            Some("/data/fenstr/starship.toml")
        );
        let (cmd, env) = prepare(None, sh("bash"), &DEFAULTS, |_| None);
        assert!(cmd.args.is_empty());
        assert_eq!(
            get(&env, "STARSHIP_CONFIG"),
            None,
            "builtin file not written"
        );
    }

    #[test]
    fn install_writes_files_once() {
        let dir = std::env::temp_dir().join(format!("fenstr-shell-test-{}", std::process::id()));
        install(&dir).unwrap();
        let rc = dir.join("zsh/.zshrc");
        assert!(rc.is_file() && dir.join("starship.toml").is_file());
        let hook = std::fs::metadata(dir.join(hooks::HOOK_SCRIPT)).unwrap();
        assert_eq!(hook.permissions().mode() & 0o777, 0o755);
        let before = std::fs::metadata(&rc).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        install(&dir).unwrap();
        assert_eq!(std::fs::metadata(&rc).unwrap().modified().unwrap(), before);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
