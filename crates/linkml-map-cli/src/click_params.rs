//! The parameter checks upstream's click CLI makes before a command runs, and the usage
//! error (exit status 2) it gives when one fails.
//!
//! PARITY: click (8.x, `core.py` `Command.parse_args` and `iter_params_for_processing`)
//! processes the options in the order they first appear on the command line, then the
//! arguments, then every parameter that was not given, in declaration order; the first
//! failing check is reported. `types.py` `Choice.convert` and `Path.convert` word the
//! failures, and `Argument` a missing required argument.

use std::path::Path;

use clap::ArgMatches;
use linkml_map_core::pyfmt::py_repr_str;

/// What click checks about one parameter's values.
pub(crate) enum Check {
    /// `click.Choice(choices)` (case-sensitive).
    Choice(&'static [&'static str]),
    /// `click.INT`: `int(value)`.
    Int,
    /// `click.Path(exists=..., dir_okay=..., writable=...)`, with click's defaults otherwise
    /// (`file_okay=True`, `readable=True`, `allow_dash=False`).
    Path {
        exists: bool,
        dir_okay: bool,
        writable: bool,
    },
    /// No check on the value; only whether a required argument was given.
    None,
}

/// One click parameter: its clap id(s), how click names it in messages, and its check.
pub(crate) struct Param {
    /// The clap ids whose values are this parameter's (several when the port has an alias
    /// spelt as a separate option).
    pub ids: &'static [&'static str],
    /// click's `param.get_error_hint`: `'-F' / '--functions'`, or `'SPEC_FILES...'`.
    pub hint: &'static str,
    /// An argument (processed after every option) rather than an option.
    pub argument: bool,
    /// A required argument: click's `Missing argument` when it has no value.
    pub required: bool,
    pub check: Check,
}

/// Check `params` as click does for `command`, whose usage line ends in `metavars`, and end
/// the process with click's usage error (status 2) on the first failure.
pub(crate) fn check_or_exit(command: &str, metavars: &str, matches: &ArgMatches, params: &[Param]) {
    if let Err(message) = check(matches, params) {
        eprintln!(
            "Usage: linkml-tr-rs {command} [OPTIONS] {metavars}\n\
             Try 'linkml-tr-rs {command} --help' for help.\n\n\
             Error: {message}"
        );
        std::process::exit(2);
    }
}

/// The values of a parameter on the command line, each with its position.
fn values(matches: &ArgMatches, param: &Param) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for id in param.ids {
        let (Ok(Some(values)), Some(indices)) =
            (matches.try_get_many::<String>(id), matches.indices_of(id))
        else {
            continue;
        };
        out.extend(indices.zip(values.cloned()));
    }
    out.sort_by_key(|(i, _)| *i);
    out
}

/// click's processing order and checks; the message of the first failure.
fn check(matches: &ArgMatches, params: &[Param]) -> Result<(), String> {
    let given: Vec<(&Param, Vec<(usize, String)>)> = params
        .iter()
        .map(|p| (p, values(matches, p)))
        .filter(|(_, v)| !v.is_empty())
        .collect();
    // Options by first appearance, then arguments in declaration order.
    let mut options: Vec<_> = given.iter().filter(|(p, _)| !p.argument).collect();
    options.sort_by_key(|(_, v)| v[0].0);
    let arguments = given.iter().filter(|(p, _)| p.argument);
    for (param, values) in options.into_iter().chain(arguments) {
        for (_, value) in values {
            check_value(&param.check, value)
                .map_err(|detail| format!("Invalid value for {}: {detail}", param.hint))?;
        }
    }
    for param in params {
        if param.required && values(matches, param).is_empty() {
            return Err(format!("Missing argument {}.", param.hint));
        }
    }
    Ok(())
}

/// `Choice.convert` / `Path.convert`: the failure detail for one value.
fn check_value(check: &Check, value: &str) -> Result<(), String> {
    match check {
        Check::None => Ok(()),
        Check::Int => match linkml_map_core::expr::python_int_value(value) {
            Some(_) => Ok(()),
            None => Err(format!("{} is not a valid integer.", py_repr_str(value))),
        },
        Check::Choice(choices) => {
            if choices.contains(&value) {
                return Ok(());
            }
            let listed: Vec<String> = choices.iter().map(|c| py_repr_str(c)).collect();
            Err(format!(
                "{} is not one of {}.",
                py_repr_str(value),
                listed.join(", ")
            ))
        }
        Check::Path {
            exists,
            dir_okay,
            writable,
        } => {
            // `self.name`: "file" when directories are refused, "path" otherwise.
            let noun = if *dir_okay { "Path" } else { "File" };
            let shown = py_repr_str(value);
            let path = Path::new(value);
            // `os.stat` follows symbolic links.
            let Ok(meta) = std::fs::metadata(path) else {
                return if *exists {
                    Err(format!("{noun} {shown} does not exist."))
                } else {
                    Ok(())
                };
            };
            if !dir_okay && meta.is_dir() {
                return Err(format!("{noun} {shown} is a directory."));
            }
            let readable = if meta.is_dir() {
                std::fs::read_dir(path).is_ok()
            } else {
                std::fs::File::open(path).is_ok()
            };
            if !readable {
                return Err(format!("{noun} {shown} is not readable."));
            }
            if *writable
                && !meta.is_dir()
                && std::fs::OpenOptions::new().append(true).open(path).is_err()
            {
                return Err(format!("{noun} {shown} is not writable."));
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_and_path_messages_are_clicks() {
        let formats = Check::Choice(&["yaml", "json"]);
        assert_eq!(check_value(&formats, "yaml"), Ok(()));
        assert_eq!(
            check_value(&formats, "YAML").unwrap_err(),
            "'YAML' is not one of 'yaml', 'json'."
        );
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().to_str().unwrap();
        let file_only = Check::Path {
            exists: true,
            dir_okay: false,
            writable: false,
        };
        assert_eq!(
            check_value(&file_only, d).unwrap_err(),
            format!("File '{d}' is a directory.")
        );
        let missing = format!("{d}/nope");
        assert_eq!(
            check_value(&file_only, &missing).unwrap_err(),
            format!("File '{missing}' does not exist.")
        );
        let any = Check::Path {
            exists: false,
            dir_okay: true,
            writable: false,
        };
        assert_eq!(check_value(&any, &missing), Ok(()));
        let exists = Check::Path {
            exists: true,
            dir_okay: true,
            writable: false,
        };
        assert_eq!(
            check_value(&exists, "it's").unwrap_err(),
            "Path \"it's\" does not exist."
        );
    }
}
