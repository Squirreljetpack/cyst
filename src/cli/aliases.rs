use std::ffi::OsString;

pub use crate::config::AliasMap;

/// Long flags that consume the following argument as their value.
const VALUE_LONG_FLAGS: &[&str] = &["--host", "--type", "--state"];

/// Short flag characters that consume a value (possibly attached in a cluster).
const VALUE_SHORT_FLAGS: &[char] = &['H', 't'];

/// Real subcommand names; these always win over `[aliases]` keys.
pub const REAL_SUBCOMMANDS: &[&str] = &["logs", "print", "config"];

fn flag_consumes_next(text: &str) -> bool {
    if text.starts_with("--") {
        return !text.contains('=') && VALUE_LONG_FLAGS.contains(&text);
    }
    if let Some(cluster) = text.strip_prefix('-')
        && !cluster.is_empty()
    {
        let mut chars = cluster.chars();
        while let Some(c) = chars.next() {
            if VALUE_SHORT_FLAGS.contains(&c) {
                return chars.next().is_none();
            }
        }
    }
    false
}

/// Expand configured compound aliases in `argv` (program name included).
///
/// Global flags before the command token are preserved (including the values
/// of value-taking flags and bundled short flag clusters); expansion stops at
/// `--` or at the first positional token that is not an alias.
pub fn expand_aliases(argv: Vec<OsString>, aliases: &AliasMap) -> Vec<OsString> {
    let mut out = Vec::with_capacity(argv.len() + 2);
    let mut iter = argv.into_iter();

    let Some(program) = iter.next() else {
        return out;
    };
    out.push(program);

    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy();

        if text == "--" {
            out.push(arg);
            out.extend(iter);
            return out;
        }

        if text.starts_with('-') {
            let consumes_value = flag_consumes_next(&text);
            out.push(arg);
            if consumes_value && let Some(value) = iter.next() {
                out.push(value);
            }
            continue;
        }

        if !REAL_SUBCOMMANDS.contains(&text.as_ref())
            && let Some(expansion) = aliases.get(text.as_ref())
        {
            out.extend(expansion.iter().map(OsString::from));
            out.extend(iter);
            return out;
        }

        out.push(arg);
        out.extend(iter);
        return out;
    }

    out
}

/// Normalize the optional `logs -b/--boot` value before clap parses it.
///
/// clap's `num_args = 0..=1` consumes the next token unconditionally, so a bare
/// `-b` before a unit name or another flag would be parsed as that token's
/// value. Convert bare occurrences to the explicit current-boot value, leaving
/// numeric values such as `-b -1` intact.
pub fn normalize_logs_boot(argv: Vec<OsString>) -> Vec<OsString> {
    let mut i = 1;
    while i < argv.len() {
        let text = argv[i].to_string_lossy();
        if text == "--" {
            return argv;
        }
        if text.starts_with('-') {
            let consumes = flag_consumes_next(&text);
            i += if consumes { 2 } else { 1 };
            continue;
        }
        break;
    }
    let Some(command) = argv.get(i) else {
        return argv;
    };
    if command.to_string_lossy() != "logs" {
        return argv;
    }

    let mut out = Vec::with_capacity(argv.len() + 1);
    out.extend_from_slice(&argv[..=i]);
    let mut j = i + 1;
    while j < argv.len() {
        let text = argv[j].to_string_lossy();
        if text == "--" {
            out.extend_from_slice(&argv[j..]);
            break;
        }
        if text == "-b" || text == "--boot" {
            let next_is_int = argv
                .get(j + 1)
                .is_some_and(|value| value.to_string_lossy().parse::<i32>().is_ok());
            if next_is_int {
                out.push(argv[j].clone());
                out.push(argv[j + 1].clone());
                j += 2;
                continue;
            }
            out.push(OsString::from("--boot=0"));
            j += 1;
            continue;
        }
        out.push(argv[j].clone());
        j += 1;
    }
    out
}

/// Compact `Aliases:` footer appended to `--help`.
pub fn aliases_footer(aliases: &AliasMap) -> String {
    if aliases.is_empty() {
        return String::new();
    }

    let width = aliases.keys().map(String::len).max().unwrap_or(0);
    let mut out = String::from("Aliases:\n");
    for (name, expansion) in aliases {
        out.push_str(&format!("  {name:<width$}  {}\n", expansion.join(" ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    fn strings(items: Vec<OsString>) -> Vec<String> {
        items
            .into_iter()
            .map(|item| item.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn expands_alias_after_global_flags_with_values_and_bundled_short_clusters() {
        let aliases = crate::config::default_aliases();
        let expanded = expand_aliases(
            argv(&[
                "cyst",
                "-u",
                "-H",
                "user@host",
                "-ut",
                "service,timer",
                "--state",
                "failed",
                "up",
                "nginx",
            ]),
            &aliases,
        );
        assert_eq!(
            strings(expanded),
            [
                "cyst",
                "-u",
                "-H",
                "user@host",
                "-ut",
                "service,timer",
                "--state",
                "failed",
                "enable",
                "--now",
                "nginx",
            ]
        );

        // Attached short values do not swallow the next token.
        let attached = expand_aliases(argv(&["cyst", "-t=service", "down", "nginx"]), &aliases);
        assert_eq!(
            strings(attached),
            ["cyst", "-t=service", "disable", "--now", "nginx"]
        );
    }

    #[test]
    fn preserves_arguments_after_alias_and_stops_at_separator() {
        let aliases = crate::config::default_aliases();
        let expanded = expand_aliases(argv(&["cyst", "ban", "nginx", "--", "-x"]), &aliases);
        assert_eq!(
            strings(expanded),
            ["cyst", "mask", "--now", "nginx", "--", "-x"]
        );

        let after_separator = expand_aliases(argv(&["cyst", "--", "up"]), &aliases);
        assert_eq!(strings(after_separator), ["cyst", "--", "up"]);
    }

    #[test]
    fn real_subcommands_win_over_alias_names() {
        let mut aliases = crate::config::default_aliases();
        aliases.insert("logs".into(), vec!["stop".into()]);
        let expanded = expand_aliases(argv(&["cyst", "logs", "up"]), &aliases);
        assert_eq!(strings(expanded), ["cyst", "logs", "up"]);

        let expanded = expand_aliases(argv(&["cyst", "s", "nginx"]), &aliases);
        assert_eq!(strings(expanded), ["cyst", "status", "nginx"]);
    }

    #[test]
    fn bare_boot_flag_does_not_swallow_the_next_argument() {
        let aliases = crate::config::default_aliases();
        let expanded = expand_aliases(argv(&["cyst", "err", "nginx"]), &aliases);
        let normalized = normalize_logs_boot(expanded);
        assert_eq!(
            strings(normalized),
            [
                "cyst",
                "logs",
                "--all",
                "--priority",
                "err",
                "--boot=0",
                "nginx",
            ]
        );

        let explicit = normalize_logs_boot(argv(&["cyst", "logs", "-b", "-1", "-k"]));
        assert_eq!(strings(explicit), ["cyst", "logs", "-b", "-1", "-k"]);
    }
}
