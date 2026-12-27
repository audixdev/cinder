//! Command line arguments.

use std::path::PathBuf;

pub const HELP: &str = "\
A fast, lightweight terminal emulator that plays video.

Usage: cinder [options] [-e command [args...]]

Options:
  -e, --command <command...>     Run a command instead of the shell
      --backend <name>           auto (default), wayland or x11
      --working-directory <dir>  Start in this directory
      --title <title>            Window title until a program sets one
      --init-config              Write a commented example configuration; never
                                 overwrites a file
  -h, --help                     Show this help
  -V, --version                  Show the version and git revision

Settings are read from ~/.config/cinder/. See cinder(1).
";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Backend {
    #[default]
    Auto,
    Wayland,
    X11,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub backend: Backend,
    pub command: Vec<String>,
    pub working_directory: Option<PathBuf>,
    pub title: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Run(Options),
    InitConfig,
    Help,
    Version,
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Action, String> {
    let mut args = args.into_iter();
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
            _ => (arg.as_str(), None),
        };
        let mut value = |inline: Option<String>| {
            inline
                .or_else(|| args.next())
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match name {
            "-h" | "--help" => return Ok(Action::Help),
            "-V" | "--version" => return Ok(Action::Version),
            "--init-config" => return Ok(Action::InitConfig),
            "--backend" => {
                options.backend = match value(inline)?.as_str() {
                    "auto" => Backend::Auto,
                    "wayland" => Backend::Wayland,
                    "x11" => Backend::X11,
                    other => {
                        return Err(format!(
                            "unknown backend '{other}'; use auto, wayland or x11"
                        ));
                    }
                }
            }
            "--working-directory" => options.working_directory = Some(value(inline)?.into()),
            "--title" => options.title = Some(value(inline)?),
            "-e" | "--command" => {
                options.command = inline.into_iter().chain(args).collect();
                if options.command.is_empty() {
                    return Err(format!("{name} needs a command"));
                }
                break;
            }
            _ => return Err(format!("unknown option '{arg}'; see cinder --help")),
        }
    }
    Ok(Action::Run(options))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Action, String> {
        super::parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn reads_options() {
        let expected = Options {
            backend: Backend::X11,
            command: vec!["vim".into(), "--version".into()],
            working_directory: Some("/tmp".into()),
            title: None,
        };
        let args = [
            "--backend=x11",
            "--working-directory",
            "/tmp",
            "-e",
            "vim",
            "--version",
        ];
        assert_eq!(parse(&args), Ok(Action::Run(expected)));
        assert_eq!(parse(&["-V"]), Ok(Action::Version));
        assert_eq!(parse(&["--init-config"]), Ok(Action::InitConfig));
        assert_eq!(parse(&[]), Ok(Action::Run(Options::default())));
    }

    #[test]
    fn rejects_mistakes() {
        for bad in [
            &["--backend"][..],
            &["--backend", "mir"],
            &["-e"],
            &["--nope"],
            &["file"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }
}
