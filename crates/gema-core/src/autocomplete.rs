//! Terminal command autocomplete suggestions, command history recording, and fuzzy search.

use std::collections::HashSet;

use crate::domain::Snippet;

/// Source category for a terminal autocomplete suggestion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutocompleteCategory {
    Command,
    Subcommand,
    Snippet,
    History,
}

impl AutocompleteCategory {
    /// Short fixed-width badge label rendered in the autocomplete popup.
    pub fn badge(self) -> &'static str {
        match self {
            Self::Command => "CMD",
            Self::Subcommand => "SUB",
            Self::Snippet => "SNP",
            Self::History => "HIS",
        }
    }
}

/// Single suggestion shown in the terminal autocomplete popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutocompleteSuggestion {
    pub id: String,
    pub text: String,
    pub insert_text: String,
    pub description: String,
    pub category: AutocompleteCategory,
    pub replace_len: usize,
}

struct SubcommandSpec {
    text: &'static str,
    description: &'static str,
}

struct CliSpec {
    command: &'static str,
    description: &'static str,
    subcommands: &'static [SubcommandSpec],
}

const CLI_SPECS: &[CliSpec] = &[
    CliSpec {
        command: "docker",
        description: "Container runtime & management CLI",
        subcommands: &[
            SubcommandSpec {
                text: "docker ps",
                description: "List running containers",
            },
            SubcommandSpec {
                text: "docker ps -a",
                description: "List all containers including stopped",
            },
            SubcommandSpec {
                text: "docker images",
                description: "List locally stored images",
            },
            SubcommandSpec {
                text: "docker logs -f ",
                description: "Follow container log output",
            },
            SubcommandSpec {
                text: "docker exec -it ",
                description: "Execute interactive shell in container",
            },
            SubcommandSpec {
                text: "docker compose up -d",
                description: "Start compose services in background",
            },
            SubcommandSpec {
                text: "docker compose down",
                description: "Stop and remove compose services",
            },
            SubcommandSpec {
                text: "docker compose logs -f",
                description: "Follow compose service logs",
            },
            SubcommandSpec {
                text: "docker system prune -f",
                description: "Prune unused containers, networks, images",
            },
        ],
    },
    CliSpec {
        command: "kubectl",
        description: "Kubernetes cluster command-line tool",
        subcommands: &[
            SubcommandSpec {
                text: "kubectl get pods",
                description: "List pods in current namespace",
            },
            SubcommandSpec {
                text: "kubectl get pods -A",
                description: "List pods across all namespaces",
            },
            SubcommandSpec {
                text: "kubectl get svc",
                description: "List Kubernetes services",
            },
            SubcommandSpec {
                text: "kubectl get nodes -o wide",
                description: "List cluster nodes with details",
            },
            SubcommandSpec {
                text: "kubectl describe pod ",
                description: "Show detailed pod state and events",
            },
            SubcommandSpec {
                text: "kubectl logs -f ",
                description: "Stream pod container logs",
            },
            SubcommandSpec {
                text: "kubectl apply -f ",
                description: "Apply configuration manifest",
            },
            SubcommandSpec {
                text: "kubectl exec -it ",
                description: "Execute interactive command in pod",
            },
        ],
    },
    CliSpec {
        command: "systemctl",
        description: "Control systemd system and service manager",
        subcommands: &[
            SubcommandSpec {
                text: "systemctl status ",
                description: "Show runtime status of unit",
            },
            SubcommandSpec {
                text: "systemctl restart ",
                description: "Restart systemd unit",
            },
            SubcommandSpec {
                text: "systemctl reload ",
                description: "Reload unit configuration",
            },
            SubcommandSpec {
                text: "systemctl start ",
                description: "Start systemd unit",
            },
            SubcommandSpec {
                text: "systemctl stop ",
                description: "Stop systemd unit",
            },
            SubcommandSpec {
                text: "systemctl enable --now ",
                description: "Enable and start unit immediately",
            },
            SubcommandSpec {
                text: "systemctl daemon-reload",
                description: "Reload systemd manager configuration",
            },
            SubcommandSpec {
                text: "systemctl list-units --type=service",
                description: "List active service units",
            },
        ],
    },
    CliSpec {
        command: "journalctl",
        description: "Query systemd journal logs",
        subcommands: &[
            SubcommandSpec {
                text: "journalctl -xe",
                description: "Show recent journal entries with details",
            },
            SubcommandSpec {
                text: "journalctl -u ",
                description: "Show logs for specific systemd unit",
            },
            SubcommandSpec {
                text: "journalctl -f -u ",
                description: "Follow live logs for systemd unit",
            },
            SubcommandSpec {
                text: "journalctl --vacuum-time=7d",
                description: "Remove journal logs older than 7 days",
            },
        ],
    },
    CliSpec {
        command: "git",
        description: "Distributed version control system",
        subcommands: &[
            SubcommandSpec {
                text: "git status",
                description: "Show working tree status",
            },
            SubcommandSpec {
                text: "git pull --rebase",
                description: "Fetch and rebase current branch",
            },
            SubcommandSpec {
                text: "git checkout ",
                description: "Switch branches or restore files",
            },
            SubcommandSpec {
                text: "git checkout -b ",
                description: "Create and switch to new branch",
            },
            SubcommandSpec {
                text: "git log --oneline -n 10",
                description: "Show compact recent commits",
            },
            SubcommandSpec {
                text: "git diff",
                description: "Show unstaged changes",
            },
            SubcommandSpec {
                text: "git stash",
                description: "Stash working tree modifications",
            },
        ],
    },
    CliSpec {
        command: "tar",
        description: "Archive utility",
        subcommands: &[
            SubcommandSpec {
                text: "tar -xzvf ",
                description: "Extract gzipped tar archive",
            },
            SubcommandSpec {
                text: "tar -czvf ",
                description: "Create gzipped tar archive",
            },
            SubcommandSpec {
                text: "tar -tf ",
                description: "List contents of tar archive",
            },
        ],
    },
    CliSpec {
        command: "apt",
        description: "Debian/Ubuntu package manager",
        subcommands: &[
            SubcommandSpec {
                text: "apt update && apt upgrade -y",
                description: "Refresh and upgrade packages",
            },
            SubcommandSpec {
                text: "apt install -y ",
                description: "Install packages cleanly",
            },
            SubcommandSpec {
                text: "apt search ",
                description: "Search package index",
            },
            SubcommandSpec {
                text: "apt autoremove -y",
                description: "Remove unused dependencies",
            },
        ],
    },
    CliSpec {
        command: "dnf",
        description: "Fedora/RHEL package manager",
        subcommands: &[
            SubcommandSpec {
                text: "dnf check-update",
                description: "Check for package updates",
            },
            SubcommandSpec {
                text: "dnf upgrade -y",
                description: "Upgrade installed packages",
            },
            SubcommandSpec {
                text: "dnf install -y ",
                description: "Install packages",
            },
        ],
    },
    CliSpec {
        command: "nginx",
        description: "HTTP and reverse proxy server",
        subcommands: &[
            SubcommandSpec {
                text: "nginx -t",
                description: "Test configuration syntax",
            },
            SubcommandSpec {
                text: "nginx -s reload",
                description: "Gracefully reload nginx configuration",
            },
        ],
    },
    CliSpec {
        command: "ssh",
        description: "OpenSSH remote login client",
        subcommands: &[
            SubcommandSpec {
                text: "ssh -i ",
                description: "Connect using explicit private key",
            },
            SubcommandSpec {
                text: "ssh -L ",
                description: "Open local port forward",
            },
            SubcommandSpec {
                text: "ssh -J ",
                description: "Connect via ProxyJump host",
            },
            SubcommandSpec {
                text: "ssh-keygen -t ed25519 -C ",
                description: "Generate Ed25519 SSH key pair",
            },
        ],
    },
    CliSpec {
        command: "scp",
        description: "Secure copy over SSH",
        subcommands: &[SubcommandSpec {
            text: "scp -r ",
            description: "Recursively copy directory over SSH",
        }],
    },
    CliSpec {
        command: "rsync",
        description: "Fast incremental file transfer",
        subcommands: &[SubcommandSpec {
            text: "rsync -avz --progress ",
            description: "Sync files with compression and progress",
        }],
    },
    CliSpec {
        command: "curl",
        description: "Transfer data over URLs",
        subcommands: &[
            SubcommandSpec {
                text: "curl -fsSL ",
                description: "Silent request following redirects",
            },
            SubcommandSpec {
                text: "curl -I ",
                description: "Fetch HTTP response headers only",
            },
            SubcommandSpec {
                text: "curl -X POST -H \"Content-Type: application/json\" -d ",
                description: "Send JSON POST request",
            },
        ],
    },
    CliSpec {
        command: "ss",
        description: "Socket statistics utility",
        subcommands: &[
            SubcommandSpec {
                text: "ss -tulpn",
                description: "List listening TCP/UDP ports with processes",
            },
            SubcommandSpec {
                text: "ss -anp",
                description: "Show all sockets with process info",
            },
        ],
    },
    CliSpec {
        command: "grep",
        description: "Search pattern matches in files",
        subcommands: &[
            SubcommandSpec {
                text: "grep -rn ",
                description: "Recursive search with line numbers",
            },
            SubcommandSpec {
                text: "grep -E ",
                description: "Extended regular expression search",
            },
        ],
    },
    CliSpec {
        command: "find",
        description: "Search files in directory hierarchy",
        subcommands: &[
            SubcommandSpec {
                text: "find . -name ",
                description: "Find files matching name pattern",
            },
            SubcommandSpec {
                text: "find /var/log -type f -mtime -1",
                description: "Logs modified in the last 24h",
            },
        ],
    },
    CliSpec {
        command: "tmux",
        description: "Terminal multiplexer",
        subcommands: &[
            SubcommandSpec {
                text: "tmux ls",
                description: "List active tmux sessions",
            },
            SubcommandSpec {
                text: "tmux attach -t ",
                description: "Attach to existing session",
            },
            SubcommandSpec {
                text: "tmux new -s ",
                description: "Create named tmux session",
            },
        ],
    },
    CliSpec {
        command: "psql",
        description: "PostgreSQL interactive terminal",
        subcommands: &[SubcommandSpec {
            text: "psql -U postgres -d ",
            description: "Connect to PostgreSQL database",
        }],
    },
    CliSpec {
        command: "mysql",
        description: "MySQL / MariaDB command-line client",
        subcommands: &[SubcommandSpec {
            text: "mysql -u root -p ",
            description: "Connect to MySQL server",
        }],
    },
    CliSpec {
        command: "redis-cli",
        description: "Redis command-line interface",
        subcommands: &[
            SubcommandSpec {
                text: "redis-cli ping",
                description: "Check Redis connectivity",
            },
            SubcommandSpec {
                text: "redis-cli monitor",
                description: "Stream live Redis commands",
            },
        ],
    },
    CliSpec {
        command: "ufw",
        description: "Uncomplicated Firewall manager",
        subcommands: &[
            SubcommandSpec {
                text: "ufw status verbose",
                description: "Inspect firewall status and rules",
            },
            SubcommandSpec {
                text: "ufw allow ",
                description: "Allow incoming traffic on port/service",
            },
        ],
    },
    CliSpec {
        command: "cargo",
        description: "Rust package manager and build tool",
        subcommands: &[
            SubcommandSpec {
                text: "cargo test",
                description: "Compile and run tests",
            },
            SubcommandSpec {
                text: "cargo clippy --all-targets -- -D warnings",
                description: "Run Rust lints strictly",
            },
            SubcommandSpec {
                text: "cargo fmt --all -- --check",
                description: "Verify Rust code formatting",
            },
        ],
    },
    CliSpec {
        command: "npm",
        description: "Node.js package manager",
        subcommands: &[
            SubcommandSpec {
                text: "npm run dev",
                description: "Start development script",
            },
            SubcommandSpec {
                text: "npm run build",
                description: "Run production build script",
            },
            SubcommandSpec {
                text: "npm test",
                description: "Run project test suite",
            },
        ],
    },
];

/// Computes `(replace_len, insert_text)` so accepting `candidate` completes `input` cleanly.
pub fn completion_edit(input: &str, candidate: &str) -> (usize, String) {
    if let Some(rest) = candidate.strip_prefix(input) {
        (0, rest.to_string())
    } else {
        (input.chars().count(), candidate.to_string())
    }
}

/// Computes deduplicated terminal autocomplete suggestions from command history, Vault snippets,
/// and built-in CLI specifications.
pub fn compute_suggestions(
    input: &str,
    snippets: &[Snippet],
    history: &[String],
    max_results: usize,
) -> Vec<AutocompleteSuggestion> {
    if max_results == 0 || input.contains('\r') || input.contains('\n') {
        return Vec::new();
    }
    let trimmed = input.trim_start();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let needle = trimmed.to_ascii_lowercase();
    let has_space = trimmed.contains(' ');
    let first_word = trimmed.split_whitespace().next().unwrap_or("");

    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // 1. Command history (MRU order, prefix matches first, then substring matches)
    for pass_prefix in [true, false] {
        for (idx, cmd) in history.iter().enumerate() {
            let cmd_trimmed = cmd.trim();
            if cmd_trimmed.is_empty() || cmd_trimmed == trimmed {
                continue;
            }
            let cmd_lower = cmd_trimmed.to_ascii_lowercase();
            let matches = if pass_prefix {
                cmd_lower.starts_with(&needle)
            } else {
                !cmd_lower.starts_with(&needle) && cmd_lower.contains(&needle)
            };
            if matches && seen.insert(cmd_lower) {
                let (replace_len, insert_text) = completion_edit(input, cmd_trimmed);
                out.push(AutocompleteSuggestion {
                    id: format!("his-{idx}"),
                    text: cmd_trimmed.to_string(),
                    insert_text,
                    description: "Recent command".to_string(),
                    category: AutocompleteCategory::History,
                    replace_len,
                });
                if out.len() >= max_results {
                    return out;
                }
            }
        }
    }

    // 2. Vault snippets (single-line commands only)
    for snippet in snippets {
        let one_line = snippet
            .text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if one_line.is_empty() || one_line == trimmed {
            continue;
        }
        let text_lower = one_line.to_ascii_lowercase();
        let label_lower = snippet.label.to_ascii_lowercase();
        if (text_lower.starts_with(&needle)
            || text_lower.contains(&needle)
            || label_lower.contains(&needle))
            && seen.insert(text_lower)
        {
            let (replace_len, insert_text) = completion_edit(input, &one_line);
            out.push(AutocompleteSuggestion {
                id: format!("snp-{}", snippet.id),
                text: one_line,
                insert_text,
                description: format!("Snippet: {}", snippet.label),
                category: AutocompleteCategory::Snippet,
                replace_len,
            });
            if out.len() >= max_results {
                return out;
            }
        }
    }

    // 3. Built-in CLI subcommands & commands
    for spec in CLI_SPECS {
        if has_space {
            if spec.command.eq_ignore_ascii_case(first_word) {
                for (idx, sub) in spec.subcommands.iter().enumerate() {
                    let sub_lower = sub.text.to_ascii_lowercase();
                    if sub_lower.starts_with(&needle)
                        && sub.text != trimmed
                        && seen.insert(sub_lower)
                    {
                        let (replace_len, insert_text) = completion_edit(input, sub.text);
                        out.push(AutocompleteSuggestion {
                            id: format!("sub-{}-{idx}", spec.command),
                            text: sub.text.to_string(),
                            insert_text,
                            description: sub.description.to_string(),
                            category: AutocompleteCategory::Subcommand,
                            replace_len,
                        });
                        if out.len() >= max_results {
                            return out;
                        }
                    }
                }
            }
        } else {
            let cmd_lower = spec.command.to_ascii_lowercase();
            if cmd_lower.starts_with(&needle) {
                if spec.command != trimmed && seen.insert(cmd_lower) {
                    let candidate = format!("{} ", spec.command);
                    let (replace_len, insert_text) = completion_edit(input, &candidate);
                    out.push(AutocompleteSuggestion {
                        id: format!("cmd-{}", spec.command),
                        text: spec.command.to_string(),
                        insert_text,
                        description: spec.description.to_string(),
                        category: AutocompleteCategory::Command,
                        replace_len,
                    });
                    if out.len() >= max_results {
                        return out;
                    }
                }
                for (idx, sub) in spec.subcommands.iter().enumerate() {
                    let sub_lower = sub.text.to_ascii_lowercase();
                    if seen.insert(sub_lower) {
                        let (replace_len, insert_text) = completion_edit(input, sub.text);
                        out.push(AutocompleteSuggestion {
                            id: format!("sub-{}-{idx}", spec.command),
                            text: sub.text.to_string(),
                            insert_text,
                            description: sub.description.to_string(),
                            category: AutocompleteCategory::Subcommand,
                            replace_len,
                        });
                        if out.len() >= max_results {
                            return out;
                        }
                    }
                }
            }
        }
    }

    out
}

/// Records an executed shell command into MRU `history`, respecting leading-whitespace privacy
/// (`ignorespace`), secret-pattern filtering, deduplication, and `max_entries` cap.
pub fn record_command_history(
    history: &mut Vec<String>,
    raw_cmd: &str,
    max_entries: usize,
) -> bool {
    if raw_cmd.starts_with(' ') || raw_cmd.starts_with('\t') {
        return false;
    }
    let cleaned = raw_cmd.trim();
    if cleaned.chars().count() < 2 || cleaned.contains('\n') || cleaned.contains('\r') {
        return false;
    }
    let lower = cleaned.to_ascii_lowercase();
    const SECRET_MARKERS: &[&str] = &[
        "password=",
        "passwd=",
        "token=",
        "api_key=",
        "apikey=",
        "secret=",
        "sshpass -p",
        "authorization: bearer",
    ];
    if SECRET_MARKERS.iter().any(|marker| lower.contains(marker)) {
        return false;
    }

    history.retain(|entry| entry != cleaned);
    history.insert(0, cleaned.to_string());
    history.truncate(max_entries.max(1));
    true
}

/// Computes a fuzzy match score for `query` against `haystack`. Returns `None` if `query`
/// does not match sequentially.
pub fn fuzzy_score(query: &str, haystack: &str) -> Option<i32> {
    let q_trimmed = query.trim();
    if q_trimmed.is_empty() {
        return Some(0);
    }

    let q_lower = q_trimmed.to_lowercase();
    let h_lower = haystack.to_lowercase();
    let q_chars: Vec<char> = q_lower.chars().collect();
    let h_chars: Vec<char> = h_lower.chars().collect();

    if h_lower == q_lower {
        return Some(250);
    }

    let mut score: i32 = if h_lower.starts_with(&q_lower) {
        120
    } else if h_lower.contains(&q_lower) {
        70
    } else {
        0
    };

    let mut qi = 0usize;
    let mut prev_match: Option<usize> = None;
    for (hi, ch) in h_chars.iter().enumerate() {
        if qi < q_chars.len() && *ch == q_chars[qi] {
            score += 10;
            if prev_match == Some(hi.saturating_sub(1)) {
                score += 12;
            }
            if hi == 0 || is_word_sep(h_chars[hi - 1]) {
                score += 10;
            }
            prev_match = Some(hi);
            qi += 1;
        }
    }

    if qi != q_chars.len() {
        return None;
    }

    let len_penalty = (h_chars.len().saturating_sub(q_chars.len())) as i32;
    Some(score - len_penalty.min(40))
}

fn is_word_sep(ch: char) -> bool {
    matches!(ch, ' ' | '-' | '_' | '/' | '.' | ':')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_snippet(id: &str, label: &str, text: &str) -> Snippet {
        Snippet {
            id: id.to_string(),
            label: label.to_string(),
            text: text.to_string(),
            tags: Vec::new(),
            vault_id: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn autocomplete_suggests_cli_subcommands_snippets_and_history_with_suffix() {
        let history = vec!["docker compose restart web".to_string()];
        let snippets = vec![test_snippet(
            "s1",
            "Inspect Docker Disk",
            "docker system df -v",
        )];

        let items = compute_suggestions("dock", &snippets, &history, 10);
        assert!(items.len() >= 4);
        assert_eq!(items[0].category, AutocompleteCategory::History);
        assert_eq!(items[0].insert_text, "er compose restart web");
        assert_eq!(items[0].replace_len, 0);

        assert!(items.iter().any(
            |s| s.category == AutocompleteCategory::Snippet && s.text == "docker system df -v"
        ));
        assert!(items
            .iter()
            .any(|s| s.category == AutocompleteCategory::Command && s.text == "docker"));
        assert!(items
            .iter()
            .any(|s| s.category == AutocompleteCategory::Subcommand && s.text == "docker ps"));

        let empty = compute_suggestions("   ", &snippets, &history, 10);
        assert!(empty.is_empty());
    }

    #[test]
    fn record_command_history_deduplicates_caps_and_skips_private_or_secret_lines() {
        let mut history = Vec::new();
        assert!(!record_command_history(
            &mut history,
            " secret-leading-space",
            10
        ));
        assert!(!record_command_history(&mut history, "x", 10));
        assert!(!record_command_history(
            &mut history,
            "curl -H 'Authorization: Bearer abc' https://api.test",
            10
        ));
        assert!(!record_command_history(
            &mut history,
            "env PASSWORD=hunter2 ./deploy.sh",
            10
        ));
        assert!(history.is_empty());

        assert!(record_command_history(&mut history, "git status", 2));
        assert!(record_command_history(&mut history, "kubectl get pods", 2));
        assert!(record_command_history(&mut history, "git status", 2));
        assert_eq!(history, vec!["git status", "kubectl get pods"]);

        assert!(record_command_history(&mut history, "docker ps", 2));
        assert_eq!(history, vec!["docker ps", "git status"]);
    }

    #[test]
    fn fuzzy_score_ranks_prefix_above_subsequence_and_rejects_non_matches() {
        let prefix = fuzzy_score("prod", "prod-api-01").expect("prefix match");
        let mid = fuzzy_score("prod", "edge-prod-01").expect("substring match");
        let subseq = fuzzy_score("pa1", "prod-api-01").expect("subsequence match");
        assert!(prefix > mid);
        assert!(mid > subseq);
        assert!(fuzzy_score("zzz", "prod-api-01").is_none());
        assert_eq!(fuzzy_score("   ", "anything"), Some(0));
    }
}
