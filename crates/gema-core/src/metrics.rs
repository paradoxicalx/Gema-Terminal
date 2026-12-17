//! Agentless Linux server health metrics probe command and pure output parser.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Single-shot read-only shell probe executed on an auxiliary channel or local host.
pub const METRICS_COMMAND: &str = concat!(
    "echo \"===HOST===\"; ",
    "hostname 2>/dev/null || uname -n; ",
    "cat /proc/uptime 2>/dev/null || echo \"0 0\"; ",
    "echo \"===LOAD===\"; ",
    "cat /proc/loadavg 2>/dev/null || uptime; ",
    "nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || echo 1; ",
    "echo \"===MEM===\"; ",
    "cat /proc/meminfo 2>/dev/null || free -k 2>/dev/null; ",
    "echo \"===DISK===\"; ",
    "df -kP / 2>/dev/null; ",
    "echo \"===PROC===\"; ",
    "ps -eo pid,user,pcpu,pmem,comm --sort=-pcpu 2>/dev/null | head -n 6 || ",
    "ps -eo pid,user,pcpu,pmem,comm 2>/dev/null | head -n 6",
);

/// Process usage snapshot inside [`ServerMetrics`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerProcessInfo {
    pub pid: u32,
    pub user: String,
    pub cpu_percent: f32,
    pub mem_percent: f32,
    pub command: String,
}

/// Parsed snapshot of host CPU, memory, disk, load average, uptime, and top processes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMetrics {
    pub hostname: String,
    pub uptime: String,
    pub load_avg: [f32; 3],
    pub cpu_percent: u8,
    pub mem_total_mb: u64,
    pub mem_used_mb: u64,
    pub mem_percent: u8,
    pub disk_total_gb: f32,
    pub disk_used_gb: f32,
    pub disk_percent: u8,
    pub disk_mount: String,
    pub processes: Vec<ServerProcessInfo>,
    pub collected_at: String,
}

/// Formats an integer uptime duration in seconds as `Xd Yh Zm`, `Xh Ym`, or `Xm`.
pub fn format_uptime_seconds(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let mins = (seconds % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours}h {mins}m")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

/// Parses output produced by [`METRICS_COMMAND`], gracefully falling back on missing sections.
pub fn parse_linux_metrics_output(raw: &str) -> ServerMetrics {
    let mut sections: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut current: Option<&str> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("===") {
            if let Some(name) = rest.strip_suffix("===") {
                if !name.is_empty() && name.bytes().all(|b| b.is_ascii_uppercase()) {
                    current = Some(name);
                    sections.entry(name).or_default();
                    continue;
                }
            }
        }
        if let Some(sec) = current {
            if !trimmed.is_empty() {
                sections.entry(sec).or_default().push(trimmed);
            }
        }
    }

    // 1. Host & Uptime
    let host_lines = sections.get("HOST").map(Vec::as_slice).unwrap_or(&[]);
    let hostname = host_lines
        .first()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_string();
    let uptime_secs = host_lines
        .get(1)
        .and_then(|l| l.split_whitespace().next())
        .and_then(|tok| tok.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| v.floor() as u64)
        .unwrap_or(0);
    let uptime = format_uptime_seconds(uptime_secs);

    // 2. Load & CPU
    let load_lines = sections.get("LOAD").map(Vec::as_slice).unwrap_or(&[]);
    let (l1, l5, l15) = parse_load_triplet(load_lines.first().copied().unwrap_or(""));
    let cores = load_lines
        .get(1)
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(1)
        .max(1);
    let cpu_percent = ((l1 / cores as f32) * 100.0).round().clamp(0.0, 100.0) as u8;

    // 3. Memory (/proc/meminfo in kB or `free -k`)
    let mem_lines = sections.get("MEM").map(Vec::as_slice).unwrap_or(&[]);
    let mut mem_total_kb: u64 = 0;
    let mut mem_avail_kb: u64 = 0;
    let mut mem_free_kb: u64 = 0;
    for line in mem_lines {
        if let Some(v) = parse_meminfo_kb(line, "MemTotal:") {
            mem_total_kb = v;
        } else if let Some(v) = parse_meminfo_kb(line, "MemAvailable:") {
            mem_avail_kb = v;
        } else if let Some(v) = parse_meminfo_kb(line, "MemFree:") {
            mem_free_kb = v;
        }
    }
    if mem_total_kb == 0 {
        for line in mem_lines {
            if let Some(rest) = line.strip_prefix("Mem:") {
                let mut cols = rest
                    .split_whitespace()
                    .filter_map(|t| t.parse::<u64>().ok());
                if let (Some(total), Some(used), Some(free)) =
                    (cols.next(), cols.next(), cols.next())
                {
                    mem_total_kb = total;
                    mem_avail_kb = cols
                        .nth(2)
                        .or(Some(free))
                        .unwrap_or(total.saturating_sub(used));
                }
            }
        }
    }
    let effective_free_kb = if mem_avail_kb > 0 {
        mem_avail_kb
    } else {
        mem_free_kb
    };
    let mem_total_mb = (mem_total_kb + 512) / 1024;
    let mem_used_kb = mem_total_kb.saturating_sub(effective_free_kb);
    let mem_used_mb = if mem_total_kb > 0 {
        (mem_used_kb + 512) / 1024
    } else {
        0
    };
    let mem_percent = (mem_used_mb * 100 + mem_total_mb / 2)
        .checked_div(mem_total_mb)
        .unwrap_or(0)
        .min(100) as u8;

    // 4. Disk (`df -kP /`)
    let disk_lines = sections.get("DISK").map(Vec::as_slice).unwrap_or(&[]);
    let mut disk_total_gb: f32 = 0.0;
    let mut disk_used_gb: f32 = 0.0;
    let mut disk_percent: u8 = 0;
    let mut disk_mount = "/".to_string();
    if let Some(df_row) = disk_lines
        .iter()
        .copied()
        .find(|l| !l.to_ascii_lowercase().starts_with("filesystem") && l.contains('/'))
    {
        let parts: Vec<&str> = df_row.split_whitespace().collect();
        if parts.len() >= 6 {
            let total_kb = parts[1].parse::<u64>().unwrap_or(0);
            let used_kb = parts[2].parse::<u64>().unwrap_or(0);
            let cap_str = parts[4].trim_end_matches('%');
            let kb_per_gb = (1024 * 1024) as f32;
            disk_total_gb = ((total_kb as f32 / kb_per_gb) * 10.0).round() / 10.0;
            disk_used_gb = ((used_kb as f32 / kb_per_gb) * 10.0).round() / 10.0;
            disk_percent = cap_str.parse::<u8>().unwrap_or_else(|_| {
                if disk_total_gb > 0.0 {
                    ((disk_used_gb / disk_total_gb) * 100.0)
                        .round()
                        .clamp(0.0, 100.0) as u8
                } else {
                    0
                }
            });
            disk_mount = parts[5].to_string();
        }
    }

    // 5. Top Processes
    let proc_lines = sections.get("PROC").map(Vec::as_slice).unwrap_or(&[]);
    let mut processes = Vec::new();
    for line in proc_lines {
        let mut tokens = line.split_whitespace();
        let Some(first) = tokens.next() else {
            continue;
        };
        if first.eq_ignore_ascii_case("pid") {
            continue;
        }
        let Ok(pid) = first.parse::<u32>() else {
            continue;
        };
        let Some(user) = tokens.next() else {
            continue;
        };
        let Some(cpu_tok) = tokens.next() else {
            continue;
        };
        let Some(mem_tok) = tokens.next() else {
            continue;
        };
        let rest: Vec<&str> = tokens.collect();
        if rest.is_empty() {
            continue;
        }
        processes.push(ServerProcessInfo {
            pid,
            user: user.to_string(),
            cpu_percent: cpu_tok.parse::<f32>().unwrap_or(0.0),
            mem_percent: mem_tok.parse::<f32>().unwrap_or(0.0),
            command: rest.join(" "),
        });
    }

    ServerMetrics {
        hostname,
        uptime,
        load_avg: [l1, l5, l15],
        cpu_percent,
        mem_total_mb,
        mem_used_mb,
        mem_percent,
        disk_total_gb,
        disk_used_gb,
        disk_percent,
        disk_mount,
        processes,
        collected_at: chrono::Utc::now().to_rfc3339(),
    }
}

fn parse_load_triplet(line: &str) -> (f32, f32, f32) {
    let mut nums = line
        .split_whitespace()
        .filter_map(|t| t.parse::<f32>().ok());
    if let (Some(a), Some(b), Some(c)) = (nums.next(), nums.next(), nums.next()) {
        return (a, b, c);
    }
    // Handle `uptime` fallback line containing `load average: 0.42, 0.30, 0.21`
    if let Some((_, rhs)) = line.split_once("load average:") {
        let vals: Vec<f32> = rhs
            .split(',')
            .filter_map(|p| p.trim().parse::<f32>().ok())
            .collect();
        if vals.len() >= 3 {
            return (vals[0], vals[1], vals[2]);
        }
    }
    (0.0, 0.0, 0.0)
}

fn parse_meminfo_kb(line: &str, prefix: &str) -> Option<u64> {
    if line.len() < prefix.len() || !line[..prefix.len()].eq_ignore_ascii_case(prefix) {
        return None;
    }
    line[prefix.len()..]
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_uptime_seconds_across_ranges() {
        assert_eq!(format_uptime_seconds(45), "0m");
        assert_eq!(format_uptime_seconds(3_720), "1h 2m");
        assert_eq!(format_uptime_seconds(180_120), "2d 2h 2m");
    }

    #[test]
    fn parses_full_linux_metrics_output_accurately() {
        let raw = "\
===HOST===
prod-app-01
180125.44 350000.12
===LOAD===
1.50 1.25 0.90 2/412 19982
4
===MEM===
MemTotal:        8192000 kB
MemFree:         1024000 kB
MemAvailable:    4096000 kB
===DISK===
Filesystem     1024-blocks     Used Available Capacity Mounted on
/dev/nvme0n1p1   104857600 52428800  52428800      50% /
===PROC===
  PID USER     %CPU %MEM COMMAND
 1422 postgres 24.5 18.2 postgres worker
  811 root      5.1  1.4 sshd
";
        let m = parse_linux_metrics_output(raw);
        assert_eq!(m.hostname, "prod-app-01");
        assert_eq!(m.uptime, "2d 2h 2m");
        assert_eq!(m.load_avg, [1.5, 1.25, 0.9]);
        assert_eq!(m.cpu_percent, 38);
        assert_eq!(m.mem_total_mb, 8000);
        assert_eq!(m.mem_used_mb, 4000);
        assert_eq!(m.mem_percent, 50);
        assert_eq!(m.disk_total_gb, 100.0);
        assert_eq!(m.disk_used_gb, 50.0);
        assert_eq!(m.disk_percent, 50);
        assert_eq!(m.disk_mount, "/");
        assert_eq!(m.processes.len(), 2);
        assert_eq!(m.processes[0].pid, 1422);
        assert_eq!(m.processes[0].user, "postgres");
        assert_eq!(m.processes[0].command, "postgres worker");
    }

    #[test]
    fn falls_back_to_memfree_and_handles_malformed_or_empty_sections() {
        let raw = "\
===HOST===
legacy-box
not-a-number
===MEM===
MemTotal:        2048000 kB
MemFree:          512000 kB
===PROC===
PID USER %CPU %MEM COMMAND
garbage line
99 root bad bad sh
";
        let m = parse_linux_metrics_output(raw);
        assert_eq!(m.hostname, "legacy-box");
        assert_eq!(m.uptime, "0m");
        assert_eq!(m.mem_total_mb, 2000);
        assert_eq!(m.mem_used_mb, 1500);
        assert_eq!(m.mem_percent, 75);
        assert_eq!(m.processes.len(), 1);
        assert_eq!(m.processes[0].pid, 99);
        assert_eq!(m.processes[0].cpu_percent, 0.0);

        let empty = parse_linux_metrics_output("");
        assert_eq!(empty.hostname, "unknown");
        assert_eq!(empty.cpu_percent, 0);
        assert!(empty.processes.is_empty());
    }
}
