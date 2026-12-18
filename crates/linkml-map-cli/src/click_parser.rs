//! The command-line parse upstream's click CLI makes before any parameter is checked, and the
//! usage errors (exit status 2) it ends with.
//!
//! PARITY: click 8.5 `parser.py` `_OptionParser`: the group parses its own options up to the
//! first argument that is not one (`allow_interspersed_args=False`), which names the command;
//! the command then parses all its arguments, options and positionals interleaved, up to `--`.
//! An option the command does not declare is `NoSuchOption` (with `difflib` suggestions from
//! the long options when it is spelt `--name`), shown with the command's usage; a value-taking
//! option at the end, or a flag given `=value`, is `BadOptionUsage`, raised without a context
//! and so shown without the usage. These come before every parameter check
//! (`click_params`). After those checks, positionals beyond what the command takes are
//! `Got unexpected extra argument(s)`.
//!
//! The option tables are clap's (so the port's own options are accepted as well); the
//! suggestions are drawn from upstream's options only, as click's are.

use clap::Command;
use linkml_map_core::pyfmt::py_repr_str;

/// One option as click's parser knows it.
struct Opt {
    names: Vec<String>,
    takes_value: bool,
}

/// What a command's parse needs: its options, the long names click would suggest, how many
/// positionals it takes (`None`: any number), and its usage line.
struct CommandSpec {
    opts: Vec<Opt>,
    suggest: &'static [&'static str],
    nargs: Option<usize>,
    /// `Usage: ` line after the program name, e.g. `map-data [OPTIONS] INPUT_DATA`.
    usage: String,
    /// The command path for the help hint, e.g. `map-data` (empty for the group).
    path: String,
}

/// A click usage error.
#[derive(Debug, PartialEq)]
pub(crate) struct UsageError {
    /// The usage line and help hint shown above the message (`None`: no context).
    context: Option<(String, String)>,
    message: String,
}

impl UsageError {
    /// The text click writes to stderr.
    pub(crate) fn text(&self) -> String {
        match &self.context {
            Some((usage, path)) => {
                let hint = if path.is_empty() {
                    "linkml-tr-rs --help".to_owned()
                } else {
                    format!("linkml-tr-rs {path} --help")
                };
                format!(
                    "Usage: linkml-tr-rs {usage}\nTry '{hint}' for help.\n\nError: {}",
                    self.message
                )
            }
            None => format!("Error: {}", self.message),
        }
    }
}

/// The result of the parse: the arguments clap should not see (by index: a `--` the group
/// consumed, and positionals beyond what the command takes) and the extra-arguments error to
/// raise once the parameters have been checked.
pub(crate) struct Parsed {
    pub drop: Vec<usize>,
    pub extra: Option<UsageError>,
}

/// Upstream's long options per command (`_OptionParser._long_opt`), for suggestions.
const GROUP_LONG: &[&str] = &["--verbose", "--quiet", "--help"];
const MAP_DATA_LONG: &[&str] = &[
    "--output",
    "--transformer-specification",
    "--schema",
    "--target-schema",
    "--entity",
    "--source-type",
    "--unrestricted-eval",
    "--no-unrestricted-eval",
    "--strict",
    "--no-strict",
    "--output-format",
    "--chunk-size",
    "--table-name",
    "--additional-output",
    "--continue-on-error",
    "--emit-spec",
    "--functions",
    "--help",
];
const COMPILE_LONG: &[&str] = &[
    "--output",
    "--transformer-specification",
    "--schema",
    "--target",
    "--help",
];
const DERIVE_SCHEMA_LONG: &[&str] = &["--output", "--transformer-specification", "--help"];
const INVERT_LONG: &[&str] = &[
    "--output",
    "--transformer-specification",
    "--strict",
    "--no-strict",
    "--help",
];
const VALIDATE_SPEC_LONG: &[&str] = &[
    "--entity",
    "--merge",
    "--emit-spec",
    "--source-schema",
    "--target-schema",
    "--strict",
    "--no-warnings",
    "--list-entities",
    "--help",
];
/// Upstream's command names (`Group.commands`), for suggestions.
const COMMANDS: &[&str] = &[
    "map-data",
    "compile",
    "derive-schema",
    "invert",
    "validate-spec",
];

/// The options clap declares for `cmd`, as click's parser would hold them, plus `--help`
/// (click's help option has no short name).
fn options_of(cmd: &Command) -> Vec<Opt> {
    let mut opts: Vec<Opt> = cmd
        .get_arguments()
        .filter(|a| !a.is_positional())
        .map(|a| {
            let mut names: Vec<String> = Vec::new();
            names.extend(a.get_long().map(|l| format!("--{l}")));
            names.extend(
                a.get_all_aliases()
                    .into_iter()
                    .flatten()
                    .map(|l| format!("--{l}")),
            );
            names.extend(a.get_short().map(|s| format!("-{s}")));
            names.extend(
                a.get_all_short_aliases()
                    .into_iter()
                    .flatten()
                    .map(|s| format!("-{s}")),
            );
            Opt {
                names,
                takes_value: a.get_action().takes_values(),
            }
        })
        .collect();
    opts.push(Opt {
        names: vec!["--help".to_owned()],
        takes_value: false,
    });
    opts
}

/// The parse spec of the group and of each command.
fn spec_for(cli: &Command, name: Option<&str>) -> Option<CommandSpec> {
    let Some(name) = name else {
        return Some(CommandSpec {
            opts: options_of(cli),
            suggest: GROUP_LONG,
            nargs: None,
            usage: "[OPTIONS] COMMAND [ARGS]...".to_owned(),
            path: String::new(),
        });
    };
    let sub = cli.find_subcommand(name)?;
    let (shown, suggest, nargs, metavars) = match sub.get_name() {
        "map-data" => ("map-data", MAP_DATA_LONG, Some(1), " INPUT_DATA"),
        "compile" => ("compile", COMPILE_LONG, Some(0), ""),
        "derive-schema" => ("derive-schema", DERIVE_SCHEMA_LONG, Some(1), " SCHEMA"),
        "invert" => ("invert", INVERT_LONG, Some(1), " SCHEMA"),
        _ => ("validate-spec", VALIDATE_SPEC_LONG, None, " SPEC_FILES..."),
    };
    Some(CommandSpec {
        opts: options_of(sub),
        suggest,
        nargs,
        usage: format!("{shown} [OPTIONS]{metavars}"),
        path: shown.to_owned(),
    })
}

/// Parse `argv` (program name first) as click would, against the commands of `cli`.
///
/// # Errors
/// The first usage error click's parser raises.
pub(crate) fn parse(cli: &Command, argv: &[String]) -> Result<Parsed, UsageError> {
    let group = spec_for(cli, None).expect("the group always has a spec");
    let mut drop = Vec::new();
    let mut i = 1;
    // The group's options, up to the command name.
    while i < argv.len() {
        let arg = &argv[i];
        if arg == "--" || !is_option(arg) {
            break;
        }
        i = process_option(&group, argv, i)?;
    }
    // The group's parser consumes a `--`; the next argument still names the command.
    if argv.get(i).map(String::as_str) == Some("--") {
        drop.push(i);
        i += 1;
    }
    let Some(name) = argv.get(i) else {
        return Ok(Parsed { drop, extra: None });
    };
    i += 1;
    let Some(command) = spec_for(cli, Some(name)) else {
        // PARITY: `Group.resolve_command` raises `NoSuchCommand` with the group's context.
        return Err(UsageError {
            context: Some((group.usage.clone(), group.path.clone())),
            message: with_possibilities(
                format!("No such command {}.", py_repr_str(name)),
                name,
                COMMANDS,
            ),
        });
    };
    let mut positionals: Vec<usize> = Vec::new();
    while i < argv.len() {
        let arg = &argv[i];
        if arg == "--" {
            positionals.extend(i + 1..argv.len());
            break;
        }
        if is_option(arg) {
            i = process_option(&command, argv, i)?;
        } else {
            positionals.push(i);
            i += 1;
        }
    }
    let extra = match command.nargs {
        Some(n) if positionals.len() > n => {
            let extras: Vec<&str> = positionals[n..].iter().map(|&p| argv[p].as_str()).collect();
            // clap does not see them; the error is raised after the parameter checks.
            drop.extend_from_slice(&positionals[n..]);
            Some(UsageError {
                context: Some((command.usage.clone(), command.path.clone())),
                message: format!(
                    "Got unexpected extra argument{} ({})",
                    if extras.len() == 1 { "" } else { "s" },
                    extras.join(" ")
                ),
            })
        }
        _ => None,
    };
    Ok(Parsed { drop, extra })
}

/// `arg[:1] in self._opt_prefixes and arglen > 1`.
fn is_option(arg: &str) -> bool {
    arg.starts_with('-') && arg.chars().count() > 1
}

/// `_process_opts` for `argv[i]`: the index after what it consumes.
fn process_option(spec: &CommandSpec, argv: &[String], i: usize) -> Result<usize, UsageError> {
    let arg = &argv[i];
    let (long, explicit) = match arg.split_once('=') {
        Some((l, v)) => (l, Some(v)),
        None => (arg.as_str(), None),
    };
    let find = |name: &str| spec.opts.iter().find(|o| o.names.iter().any(|n| n == name));
    let is_long = |name: &str| name.starts_with("--") || name.chars().count() > 2;
    if is_long(long)
        && let Some(opt) = find(long)
    {
        if !opt.takes_value {
            if explicit.is_some() {
                return Err(bad_usage(format!(
                    "Option {} does not take a value.",
                    py_repr_str(long)
                )));
            }
            return Ok(i + 1);
        }
        if explicit.is_some() {
            return Ok(i + 1);
        }
        if argv.get(i + 1).is_none() {
            return Err(requires_argument(long));
        }
        return Ok(i + 2);
    }
    if arg.starts_with("--") {
        return Err(no_such_option(spec, long, true));
    }
    // `_match_short_opt`: each character is a short option; a value-taking one takes the
    // rest of the argument, or else the next one.
    let chars: Vec<char> = arg.chars().collect();
    for (k, ch) in chars.iter().enumerate().skip(1) {
        let name = format!("-{ch}");
        let Some(opt) = find(&name) else {
            return Err(no_such_option(spec, &name, false));
        };
        if opt.takes_value {
            if k + 1 < chars.len() {
                return Ok(i + 1);
            }
            if argv.get(i + 1).is_none() {
                return Err(requires_argument(&name));
            }
            return Ok(i + 2);
        }
    }
    Ok(i + 1)
}

fn bad_usage(message: String) -> UsageError {
    UsageError {
        context: None,
        message,
    }
}

fn requires_argument(name: &str) -> UsageError {
    bad_usage(format!(
        "Option {} requires an argument.",
        py_repr_str(name)
    ))
}

/// `NoSuchOption(opt, possibilities=self._long_opt)` for a long option, without for a short one.
fn no_such_option(spec: &CommandSpec, name: &str, suggest: bool) -> UsageError {
    let message = format!("No such option {}.", py_repr_str(name));
    UsageError {
        context: Some((spec.usage.clone(), spec.path.clone())),
        message: if suggest {
            with_possibilities(message, name, spec.suggest)
        } else {
            message
        },
    }
}

/// `format_message` with `_format_possibilities(get_close_matches(word, possibilities))`.
fn with_possibilities(message: String, word: &str, possibilities: &[&str]) -> String {
    let mut matches = get_close_matches(word, possibilities);
    if matches.is_empty() {
        return message;
    }
    matches.sort();
    let listed: Vec<String> = matches.iter().map(|m| py_repr_str(m)).collect();
    if listed.len() == 1 {
        format!("{message} Did you mean {}?", listed[0])
    } else {
        format!("{message} (Did you mean one of: {}?)", listed.join(", "))
    }
}

/// `difflib.get_close_matches(word, possibilities)` (`n=3`, `cutoff=0.6`): the best three by
/// `SequenceMatcher(None, x, word).ratio()`, highest score first, ties by the larger string.
fn get_close_matches<'a>(word: &str, possibilities: &[&'a str]) -> Vec<&'a str> {
    let mut scored: Vec<(f64, &str)> = possibilities
        .iter()
        .map(|x| (ratio(x, word), *x))
        .filter(|(score, _)| *score >= 0.6)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| b.1.cmp(a.1)));
    scored.into_iter().take(3).map(|(_, x)| x).collect()
}

/// `SequenceMatcher(None, a, b).ratio()`: `2 * M / (len(a) + len(b))`, `M` the size of the
/// matching blocks.
fn ratio(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let total = a.len() + b.len();
    if total == 0 {
        return 1.0;
    }
    2.0 * matching_size(&a, &b) as f64 / total as f64
}

/// The total size of `get_matching_blocks()`, with `__chain_b`'s autojunk (no `isjunk`).
fn matching_size(a: &[char], b: &[char]) -> usize {
    use std::collections::HashMap;
    let mut b2j: HashMap<char, Vec<usize>> = HashMap::new();
    for (j, c) in b.iter().enumerate() {
        b2j.entry(*c).or_default().push(j);
    }
    if b.len() >= 200 {
        let ntest = b.len() / 100 + 1;
        b2j.retain(|_, idxs| idxs.len() <= ntest);
    }
    let mut total = 0;
    let mut queue = vec![(0, a.len(), 0, b.len())];
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = find_longest_match(a, b, &b2j, alo, ahi, blo, bhi);
        if k > 0 {
            total += k;
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    total
}

/// `SequenceMatcher.find_longest_match` with no junk: the longest block, earliest in `a`, then
/// in `b`, extended over neighbours `b2j` leaves out.
fn find_longest_match(
    a: &[char],
    b: &[char],
    b2j: &std::collections::HashMap<char, Vec<usize>>,
    alo: usize,
    ahi: usize,
    blo: usize,
    bhi: usize,
) -> (usize, usize, usize) {
    use std::collections::HashMap;
    let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0);
    let mut j2len: HashMap<usize, usize> = HashMap::new();
    for (i, c) in a.iter().enumerate().take(ahi).skip(alo) {
        let mut newj2len = HashMap::new();
        for &j in b2j.get(c).map(Vec::as_slice).unwrap_or_default() {
            if j < blo {
                continue;
            }
            if j >= bhi {
                break;
            }
            let k = j
                .checked_sub(1)
                .and_then(|p| j2len.get(&p))
                .copied()
                .unwrap_or(0)
                + 1;
            newj2len.insert(j, k);
            if k > bestsize {
                besti = i + 1 - k;
                bestj = j + 1 - k;
                bestsize = k;
            }
        }
        j2len = newj2len;
    }
    while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] {
        besti -= 1;
        bestj -= 1;
        bestsize += 1;
    }
    while besti + bestsize < ahi
        && bestj + bestsize < bhi
        && a[besti + bestsize] == b[bestj + bestsize]
    {
        bestsize += 1;
    }
    (besti, bestj, bestsize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn difflib_ratio_and_close_matches() {
        // Values from CPython's difflib.
        assert!((ratio("--strict", "--stric") - 14.0 / 15.0).abs() < 1e-12);
        let mut close = get_close_matches("--entit", MAP_DATA_LONG);
        close.sort_unstable();
        assert_eq!(close, ["--entity", "--no-strict", "--strict"]);
        assert_eq!(get_close_matches("--version", GROUP_LONG), ["--verbose"]);
        assert!(get_close_matches("--x", MAP_DATA_LONG).is_empty());
    }
}
