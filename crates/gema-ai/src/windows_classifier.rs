//! Command classifier for `cmd.exe` and PowerShell.
//!
//! The same text can reach either shell, so only syntax that both read the same way is
//! accepted, and only programs on a short list are more than `Critical`.

use crate::classifier::{critical, has_sensitive, ok};
use crate::classifier::{CommandClassification, CommandTier, CriticalReason};

/// Programs that destroy data, change the system or run other programs. Everything
/// unknown is critical too; this list only gives the clearer reason.
const DANGEROUS: &[&str] = &[
    "attrib",
    "bcdedit",
    "bitsadmin",
    "call",
    "certutil",
    "cipher",
    "cmd",
    "cscript",
    "del",
    "diskpart",
    "erase",
    "for",
    "format",
    "icacls",
    "iex",
    "if",
    "invoke-expression",
    "msiexec",
    "mshta",
    "net",
    "netsh",
    "powershell",
    "pwsh",
    "rd",
    "reg",
    "regsvr32",
    "remove-item",
    "ri",
    "rm",
    "rmdir",
    "runas",
    "rundll32",
    "sc",
    "schtasks",
    "shutdown",
    "start",
    "takeown",
    "taskkill",
    "vssadmin",
    "wmic",
    "wscript",
];

/// Read-only whatever their arguments are, once those passed [`argument_is_plain`].
const READ: &[&str] = &[
    "dir",
    "echo",
    "format-list",
    "format-table",
    "get-childitem",
    "get-command",
    "get-computerinfo",
    "get-date",
    "get-location",
    "get-netipaddress",
    "get-netipconfiguration",
    "get-nettcpconnection",
    "get-process",
    "get-psdrive",
    "get-service",
    "get-volume",
    "measure-object",
    "netstat",
    "out-string",
    "resolve-dnsname",
    "select-object",
    "sort-object",
    "test-netconnection",
    "test-path",
    "tracert",
    "ver",
    "vol",
    "where",
    "whoami",
];

/// Allowed after `|` and `&`. Nobody has checked what comes through a pipe, and other
/// programs use it: PowerShell fills parameters such as `-ComputerName` and `-Path` from
/// it, and `nslookup -` sends it to a server.
const AFTER_ANOTHER: &[&str] = &[
    "echo",
    "find",
    "findstr",
    "format-list",
    "format-table",
    "hostname",
    "measure-object",
    "out-string",
    "select-object",
    "sort",
    "sort-object",
    "ver",
    "whoami",
];

/// Read the contents of files, so they must name each file.
const READ_CONTENTS: &[&str] = &["find", "findstr", "get-content", "select-string", "type"];

const SENSITIVE: &[&str] = &[
    "system32\\config",
    "ntuser",
    "unattend",
    "sysprep",
    // Folders in `AppData` that the path policy of the file tools refuses too.
    "microsoft\\protect",
    "microsoft\\crypto",
    "microsoft\\vault",
    "gcloud",
    "github cli",
];

pub(crate) fn classify(cmd: &str) -> CommandClassification {
    let text = cmd.trim();
    if text.is_empty() || text.len() > 4000 {
        return critical(CriticalReason::Unrecognized);
    }
    let lower = text.to_ascii_lowercase().replace('/', "\\");
    let plain = lower.replace(['"', '^', '`', '\''], "");
    if has_sensitive(&plain) || SENSITIVE.iter().any(|part| plain.contains(part)) {
        return critical(CriticalReason::Dangerous);
    }
    let Some(segments) = split(text) else {
        return critical(first_program_reason(&lower));
    };

    let mut tier = CommandTier::Read;
    for (idx, segment) in segments.iter().enumerate() {
        let class = classify_segment(segment, idx == 0);
        match class.tier {
            CommandTier::Critical => return class,
            CommandTier::Read => {}
            higher => tier = higher,
        }
    }
    ok(tier)
}

fn first_program_reason(lower: &str) -> CriticalReason {
    let end = lower
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .unwrap_or(lower.len());
    if DANGEROUS.contains(&&lower[..end]) {
        CriticalReason::Dangerous
    } else {
        CriticalReason::Unrecognized
    }
}

/// Splits into commands and words. `None` for syntax that is not certain to mean the
/// same in both shells, such as variables, escapes, blocks and redirections to files.
fn split(text: &str) -> Option<Vec<Vec<String>>> {
    let mut segments = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word: Option<String> = None;
    let mut quoted = false;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let known = c.is_ascii_alphanumeric() || " \\/:.-_*?\"|&>+~=".contains(c);
        // Other shells and programs read `\"` as a quote that does not close.
        if !known || rest.starts_with("\\\"") {
            return None;
        }
        if !quoted && word.is_none() {
            if let Some(after) = skip_harmless_redirect(rest) {
                rest = after;
                continue;
            }
        }
        rest = &rest[1..];
        match c {
            // PowerShell prints a quoted program name instead of running it.
            '"' if words.is_empty() => return None,
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            ' ' if !quoted => words.extend(word.take()),
            '>' if !quoted => return None,
            '&' | '|' if !quoted => {
                words.extend(word.take());
                if words.is_empty() {
                    return None;
                }
                segments.push(std::mem::take(&mut words));
                if rest.starts_with(c) {
                    rest = &rest[1..];
                }
            }
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    if quoted || words.is_empty() {
        return None;
    }
    segments.push(words);
    Some(segments)
}

/// Skips `>nul`, `2>nul` and `2>&1`, which write no file.
fn skip_harmless_redirect(text: &str) -> Option<&str> {
    [">nul", "1>nul", "2>nul", "2>&1"].iter().find_map(|part| {
        let head = text.get(..part.len())?;
        let after = &text[part.len()..];
        (head.eq_ignore_ascii_case(part) && (after.is_empty() || after.starts_with(' ')))
            .then_some(after)
    })
}

fn classify_segment(words: &[String], first: bool) -> CommandClassification {
    let program = words[0].to_ascii_lowercase();
    let name = program.strip_suffix(".exe").unwrap_or(&program);
    let unknown = critical(CriticalReason::Unrecognized);
    // PowerShell has its own `sc`, which writes files.
    if DANGEROUS.contains(&name) && program != "sc.exe" {
        return critical(CriticalReason::Dangerous);
    }
    let args: Vec<String> = words[1..].iter().map(|w| w.to_ascii_lowercase()).collect();
    if !args.iter().all(|arg| argument_is_plain(arg)) {
        return unknown;
    }
    if !first && !AFTER_ANOTHER.contains(&name) {
        return unknown;
    }
    let arg = |idx: usize| args.get(idx).map_or("", String::as_str);
    let read = match name {
        "arp" => args.is_empty() || (args.len() == 1 && matches!(arg(0), "-a" | "/a")),
        // The GNU programs of these names write and delete files with `-` options.
        "tree" => !args.iter().any(|a| a.starts_with('-')),
        "hostname" | "sort" => args.is_empty(),
        // `-IPAddress` and `-__Server` are other names of `-ComputerName`.
        "get-hotfix" => !args.iter().any(|a| a.starts_with('-') && a != "-id"),
        "ipconfig" => args.is_empty() || (args.len() == 1 && arg(0) == "/all"),
        // `-` alone starts a dialog that can also write files.
        "nslookup" => !args.is_empty() && !args.iter().any(|a| a == "-"),
        "ping" => !args.iter().any(|a| matches!(a.as_str(), "-t" | "/t")),
        "route" => {
            arg(0) == "print"
                && args[1..]
                    .iter()
                    .all(|a| !a.starts_with(['-', '/']) || matches!(a.as_str(), "-4" | "-6"))
        }
        "sc" => matches!(arg(0), "query" | "queryex" | "qc"),
        "git" => git_is_read_only(&args),
        "md" | "mkdir" => return ok(CommandTier::Change),
        _ if READ_CONTENTS.contains(&name) => {
            let filters_only = matches!(name, "find" | "findstr");
            !args.iter().any(|a| {
                a.contains(['*', '?'])
                    || (a.starts_with("-r") && a != "-raw")
                    || (filters_only
                        && a.starts_with(['/', '-'])
                        && !matches!(a.as_str(), "/i" | "/n" | "/v" | "/c")
                        && !a.starts_with("/c:"))
            })
        }
        // `/s` names another computer, which then receives a sign-in attempt.
        "driverquery" | "getmac" | "systeminfo" | "tasklist" => !args
            .iter()
            .any(|a| (a.starts_with("/s") || a.starts_with("-s")) && a != "/svc"),
        _ => READ.contains(&name),
    };
    if read {
        ok(CommandTier::Read)
    } else {
        unknown
    }
}

/// Refuses network paths, short names that hide the real one, PowerShell drives such as
/// `env:`, and parameters that contact another computer.
fn argument_is_plain(arg: &str) -> bool {
    let bytes = arg.as_bytes();
    let slashes = arg.replace('/', "\\");
    let short_name = bytes
        .windows(2)
        .any(|pair| pair[0] == b'~' && pair[1].is_ascii_digit());
    // `\??\` opens the same paths as `\\?\`.
    if slashes.contains("\\\\") || slashes.contains("\\??") || short_name {
        return false;
    }
    if !components_are_plain(&slashes) {
        return false;
    }
    if let Some((before, after)) = arg.split_once(':') {
        let drive = before.len() == 1
            && before.as_bytes()[0].is_ascii_alphabetic()
            && (after.is_empty() || after.starts_with(['\\', '/']));
        let switch = before
            .strip_prefix('/')
            .is_some_and(|name| name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic());
        if !(drive || switch) || after.contains(':') {
            return false;
        }
    }
    // PowerShell accepts shortened names: `-c` can be `-ComputerName` or `-CimSession`,
    // which is also called `-Session`.
    let session = arg.len() > 1 && "-session".starts_with(arg);
    !session && (!arg.starts_with("-c") || matches!(arg, "-context" | "-count"))
}

/// Refuses `a\.\b`, `a\x\..\b` and `a.\b`, which are other spellings of `a\b`. Only a
/// path that starts with `.` or `..` may contain them, and only there.
fn components_are_plain(path: &str) -> bool {
    let mut leading = true;
    path.split('\\').enumerate().all(|(idx, part)| match part {
        "." => idx == 0,
        ".." => leading,
        _ => {
            leading = false;
            !part.ends_with(['.', ' '])
        }
    })
}

fn git_is_read_only(args: &[String]) -> bool {
    let args = match args {
        [first, rest @ ..] if first == "--no-pager" => rest,
        all => all,
    };
    let Some((command, options)) = args.split_first() else {
        return false;
    };
    matches!(
        command.as_str(),
        "status" | "log" | "diff" | "show" | "rev-parse"
    ) && !options.iter().any(|a| {
        a.starts_with("--ou")
            || a.starts_with("--ext")
            || a.starts_with("--no-i")
            // `git diff` reads any two paths outside a repository.
            || a.starts_with(['/', '\\', '~'])
            || a.contains(':')
            || a.split(['/', '\\']).any(|part| part == "..")
    })
}
