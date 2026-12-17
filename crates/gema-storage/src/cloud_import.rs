//! Importers for Ansible inventories (INI, YAML, JSON) and Cloud provider host exports
//! (AWS EC2 CLI JSON, DigitalOcean Droplets JSON, GCP Compute Instances JSON).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::Path;

use gema_core::domain::{BackspaceMode, GroupInput, HostInput, SecretUpdate};
use gema_core::GemaError;
use serde_json::Value;

use crate::VaultStore;

const MAX_CLOUD_IMPORT_BYTES: u64 = 10 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudProvider {
    Ansible,
    AwsEc2,
    DigitalOcean,
    Gcp,
}

impl CloudProvider {
    pub const ALL: [Self; 4] = [Self::Ansible, Self::AwsEc2, Self::DigitalOcean, Self::Gcp];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ansible => "Ansible Inventory (INI / YAML / JSON)",
            Self::AwsEc2 => "AWS EC2 (DescribeInstances JSON)",
            Self::DigitalOcean => "DigitalOcean (Droplets API / JSON)",
            Self::Gcp => "GCP Compute (Instances API / JSON)",
        }
    }

    pub fn default_group_name(self) -> &'static str {
        match self {
            Self::Ansible => "Ansible Inventory",
            Self::AwsEc2 => "AWS EC2",
            Self::DigitalOcean => "DigitalOcean",
            Self::Gcp => "GCP Compute",
        }
    }

    pub fn default_file_hint(self) -> &'static str {
        match self {
            Self::Ansible => "~/inventory.ini",
            Self::AwsEc2 => "~/ec2-instances.json",
            Self::DigitalOcean => "~/droplets.json",
            Self::Gcp => "~/gcp-instances.json",
        }
    }
}

impl fmt::Display for CloudProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudHostCandidate {
    pub label: String,
    pub address: String,
    pub port: u16,
    pub username: Option<String>,
    pub group_name: Option<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudImportReport {
    pub provider: CloudProvider,
    pub groups_created: usize,
    pub hosts_imported: usize,
    pub duplicates_skipped: usize,
    pub warnings: Vec<String>,
}

/// Parses an Ansible inventory in JSON (`ansible-inventory --list`), YAML, or INI format.
pub fn parse_ansible_inventory(content: &str) -> Result<Vec<CloudHostCandidate>, GemaError> {
    let trimmed = content.trim().trim_start_matches('\u{feff}');
    if trimmed.is_empty() {
        return Err(GemaError::Validation(
            "Inventory content is empty".to_string(),
        ));
    }

    if trimmed.starts_with('{') {
        return parse_ansible_json(trimmed);
    }

    if looks_like_yaml_inventory(trimmed) {
        return parse_ansible_yaml(trimmed);
    }

    parse_ansible_ini(trimmed)
}

fn looks_like_yaml_inventory(content: &str) -> bool {
    let mut has_yaml_section = false;
    for raw_line in content.lines() {
        let stripped = strip_comment_preserve_quotes(raw_line);
        let line = stripped.trim();
        if line.is_empty() || line == "---" {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            return false;
        }
        if line == "all:" || line == "hosts:" || line == "children:" || line == "vars:" {
            has_yaml_section = true;
        }
    }
    has_yaml_section
}

fn parse_ansible_json(content: &str) -> Result<Vec<CloudHostCandidate>, GemaError> {
    let root: Value = serde_json::from_str(content)
        .map_err(|err| GemaError::Validation(format!("Invalid Ansible JSON inventory: {err}")))?;
    let Some(obj) = root.as_object() else {
        return Err(GemaError::Validation(
            "Ansible JSON inventory must be an object".to_string(),
        ));
    };

    let mut hostvars: HashMap<String, HashMap<String, String>> = HashMap::new();
    if let Some(meta_vars) = obj
        .get("_meta")
        .and_then(|m| m.get("hostvars"))
        .and_then(Value::as_object)
    {
        for (alias, vars_val) in meta_vars {
            if let Some(vars_obj) = vars_val.as_object() {
                let mut map = HashMap::new();
                for (k, v) in vars_obj {
                    if let Some(s) = value_to_scalar(v) {
                        map.insert(k.clone(), s);
                    }
                }
                hostvars.insert(alias.clone(), map);
            }
        }
    }

    let mut out = Vec::new();
    let mut seen: HashSet<(String, Option<String>)> = HashSet::new();

    for (group_name, group_val) in obj {
        if group_name == "_meta" {
            continue;
        }
        let Some(group_obj) = group_val.as_object() else {
            continue;
        };
        let mut group_vars = HashMap::new();
        if let Some(vars_obj) = group_obj.get("vars").and_then(Value::as_object) {
            for (k, v) in vars_obj {
                if let Some(s) = value_to_scalar(v) {
                    group_vars.insert(k.clone(), s);
                }
            }
        }
        let target_group = normalize_ansible_group(group_name);
        if let Some(hosts) = group_obj.get("hosts").and_then(Value::as_array) {
            for h_val in hosts {
                let Some(alias) = h_val.as_str() else {
                    continue;
                };
                if !seen.insert((alias.to_string(), target_group.clone())) {
                    continue;
                }
                let hv = hostvars.get(alias);
                out.push(build_ansible_candidate(
                    alias,
                    &group_vars,
                    hv,
                    target_group.clone(),
                ));
            }
        }
    }

    Ok(out)
}

fn parse_ansible_ini(content: &str) -> Result<Vec<CloudHostCandidate>, GemaError> {
    let mut current_group: Option<String> = None;
    let mut is_vars_section = false;
    let mut is_children_section = false;
    let mut group_vars: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut raw_hosts: Vec<(Option<String>, String, HashMap<String, String>)> = Vec::new();

    for raw_line in content.lines() {
        let stripped = strip_comment_preserve_quotes(raw_line);
        let line = stripped.trim();
        if line.is_empty() {
            continue;
        }

        if line.starts_with('[') && line.ends_with(']') {
            let header = &line[1..line.len() - 1].trim();
            is_vars_section = false;
            is_children_section = false;
            if let Some((grp, kind)) = header.split_once(':') {
                current_group = Some(grp.trim().to_string());
                match kind.trim() {
                    "vars" => is_vars_section = true,
                    "children" => is_children_section = true,
                    _ => {}
                }
            } else {
                current_group = Some((*header).to_string());
            }
            continue;
        }

        if is_children_section {
            continue;
        }
        if is_vars_section {
            if let (Some(grp), Some((k, v))) = (&current_group, line.split_once('=')) {
                group_vars
                    .entry(grp.clone())
                    .or_default()
                    .insert(k.trim().to_string(), trim_quotes(v.trim()));
            }
            continue;
        }

        let mut tokens = split_shell_words(line);
        if tokens.is_empty() {
            continue;
        }
        let first = tokens.remove(0);
        let (alias, inline_port) = split_host_port_suffix(&first);
        let mut hvars = HashMap::new();
        if let Some(p) = inline_port {
            hvars.insert("ansible_port".to_string(), p.to_string());
        }
        for tok in tokens {
            if let Some((k, v)) = tok.split_once('=') {
                hvars.insert(k.trim().to_string(), trim_quotes(v.trim()));
            }
        }
        raw_hosts.push((current_group.clone(), alias, hvars));
    }

    let empty_map = HashMap::new();
    let all_vars = group_vars.get("all").unwrap_or(&empty_map);
    let mut out = Vec::with_capacity(raw_hosts.len());
    for (grp, alias, hvars) in raw_hosts {
        let mut merged_group_vars = all_vars.clone();
        if let Some(ref gname) = grp {
            if let Some(gmap) = group_vars.get(gname) {
                for (k, v) in gmap {
                    merged_group_vars.insert(k.clone(), v.clone());
                }
            }
        }
        let target_group = grp.as_deref().and_then(normalize_ansible_group);
        out.push(build_ansible_candidate(
            &alias,
            &merged_group_vars,
            Some(&hvars),
            target_group,
        ));
    }
    Ok(out)
}

fn parse_ansible_yaml(content: &str) -> Result<Vec<CloudHostCandidate>, GemaError> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SectionKind {
        Group,
        Hosts,
        Vars,
        Children,
    }

    let mut stack: Vec<(usize, String, SectionKind)> = Vec::new();
    let mut group_vars: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut host_entries: HashMap<(String, String), HashMap<String, String>> = HashMap::new();
    let mut host_order: Vec<(String, String)> = Vec::new();

    for raw_line in content.lines() {
        let cleaned = strip_comment_preserve_quotes(raw_line);
        let trimmed_end = cleaned.trim_end();
        let trimmed = trimmed_end.trim();
        if trimmed.is_empty() || trimmed == "---" || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start().len();
        while stack.last().is_some_and(|(lvl, _, _)| *lvl >= indent) {
            stack.pop();
        }

        let Some((raw_k, raw_v)) = trimmed.split_once(':') else {
            continue;
        };
        let key = trim_quotes(raw_k.trim());
        let val = trim_quotes(raw_v.trim());

        let parent_kind = stack.last().map(|(_, _, k)| *k);
        let current_group = stack
            .iter()
            .rev()
            .find(|(_, _, k)| *k == SectionKind::Group)
            .map(|(_, name, _)| name.clone())
            .unwrap_or_else(|| "all".to_string());

        if val.is_empty() {
            let next_kind = match key.as_str() {
                "hosts" => SectionKind::Hosts,
                "vars" => SectionKind::Vars,
                "children" => SectionKind::Children,
                _ => {
                    if parent_kind == Some(SectionKind::Hosts) {
                        let pair = (current_group.clone(), key.clone());
                        if !host_entries.contains_key(&pair) {
                            host_order.push(pair.clone());
                        }
                        host_entries.entry(pair).or_default();
                        SectionKind::Hosts
                    } else {
                        SectionKind::Group
                    }
                }
            };
            stack.push((indent, key, next_kind));
        } else {
            if parent_kind == Some(SectionKind::Vars) {
                group_vars
                    .entry(current_group)
                    .or_default()
                    .insert(key, val);
            } else if let Some((_, host_name, SectionKind::Hosts)) = stack.last() {
                if stack
                    .iter()
                    .rev()
                    .nth(1)
                    .is_some_and(|(_, _, k)| *k == SectionKind::Hosts)
                {
                    let grp = stack
                        .iter()
                        .rev()
                        .find(|(_, _, k)| *k == SectionKind::Group)
                        .map(|(_, n, _)| n.clone())
                        .unwrap_or_else(|| "all".to_string());
                    host_entries
                        .entry((grp, host_name.clone()))
                        .or_default()
                        .insert(key, val);
                } else {
                    // Inline empty or dict host entry like `web1: null`
                    let pair = (current_group, key);
                    if !host_entries.contains_key(&pair) {
                        host_order.push(pair.clone());
                    }
                    host_entries.entry(pair).or_default();
                }
            }
        }
    }

    let empty_map = HashMap::new();
    let all_vars = group_vars.get("all").unwrap_or(&empty_map);
    let mut out = Vec::with_capacity(host_order.len());
    for (grp, alias) in host_order {
        let mut merged_group_vars = all_vars.clone();
        if let Some(gmap) = group_vars.get(&grp) {
            for (k, v) in gmap {
                merged_group_vars.insert(k.clone(), v.clone());
            }
        }
        let hvars = host_entries.get(&(grp.clone(), alias.clone()));
        let target_group = normalize_ansible_group(&grp);
        out.push(build_ansible_candidate(
            &alias,
            &merged_group_vars,
            hvars,
            target_group,
        ));
    }
    Ok(out)
}

fn build_ansible_candidate(
    alias: &str,
    group_vars: &HashMap<String, String>,
    host_vars: Option<&HashMap<String, String>>,
    group_name: Option<String>,
) -> CloudHostCandidate {
    let lookup = |k: &str| -> Option<String> {
        host_vars
            .and_then(|m| m.get(k))
            .or_else(|| group_vars.get(k))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let address = lookup("ansible_host")
        .or_else(|| lookup("ansible_ssh_host"))
        .unwrap_or_else(|| alias.to_string());
    let port = lookup("ansible_port")
        .or_else(|| lookup("ansible_ssh_port"))
        .and_then(|p| p.parse::<u16>().ok())
        .filter(|p| *p > 0)
        .unwrap_or(22);
    let username = lookup("ansible_user").or_else(|| lookup("ansible_ssh_user"));
    let mut tags = vec!["ansible".to_string()];
    if let Some(ref g) = group_name {
        tags.push(g.clone());
    }
    CloudHostCandidate {
        label: alias.to_string(),
        address,
        port,
        username,
        group_name,
        tags,
    }
}

fn normalize_ansible_group(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "all" || trimmed == "ungrouped" {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Parses `aws ec2 describe-instances` JSON output (`Reservations[].Instances[]`,
/// `Instances[]`, or a top-level array of instances).
pub fn parse_aws_ec2_json(content: &str) -> Result<Vec<CloudHostCandidate>, GemaError> {
    let root: Value = serde_json::from_str(content)
        .map_err(|err| GemaError::Validation(format!("Invalid AWS EC2 JSON: {err}")))?;

    let mut instances: Vec<&Value> = Vec::new();
    if let Some(arr) = root.as_array() {
        instances.extend(arr);
    } else if let Some(res_arr) = root.get("Reservations").and_then(Value::as_array) {
        for res in res_arr {
            if let Some(inst_arr) = res.get("Instances").and_then(Value::as_array) {
                instances.extend(inst_arr);
            }
        }
    } else if let Some(inst_arr) = root.get("Instances").and_then(Value::as_array) {
        instances.extend(inst_arr);
    } else {
        return Err(GemaError::Validation(
            "Expected AWS EC2 JSON with 'Reservations', 'Instances', or an array".to_string(),
        ));
    }

    let mut out = Vec::new();
    for inst in instances {
        let state = inst
            .get("State")
            .and_then(|s| s.get("Name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if state.eq_ignore_ascii_case("terminated") {
            continue;
        }
        let address = non_empty_json_str(inst.get("PublicIpAddress"))
            .or_else(|| non_empty_json_str(inst.get("PublicDnsName")))
            .or_else(|| non_empty_json_str(inst.get("PrivateIpAddress")))
            .or_else(|| non_empty_json_str(inst.get("PrivateDnsName")));
        let Some(address) = address else {
            continue;
        };

        let instance_id = non_empty_json_str(inst.get("InstanceId"));
        let mut name_tag: Option<String> = None;
        let mut tags = vec!["aws-ec2".to_string()];
        if let Some(tag_arr) = inst.get("Tags").and_then(Value::as_array) {
            for t in tag_arr {
                let Some(k) = non_empty_json_str(t.get("Key")) else {
                    continue;
                };
                let v = non_empty_json_str(t.get("Value")).unwrap_or_default();
                if k == "Name" && !v.is_empty() {
                    name_tag = Some(v);
                } else if !v.is_empty() {
                    tags.push(format!("{k}:{v}"));
                }
            }
        }
        let az = inst
            .get("Placement")
            .and_then(|p| non_empty_json_str(p.get("AvailabilityZone")));
        if let Some(ref zone) = az {
            tags.push(zone.clone());
        }
        if let Some(itype) = non_empty_json_str(inst.get("InstanceType")) {
            tags.push(itype);
        }

        let label = name_tag.or(instance_id).unwrap_or_else(|| address.clone());

        out.push(CloudHostCandidate {
            label,
            address,
            port: 22,
            username: None,
            group_name: az,
            tags,
        });
    }

    Ok(out)
}

/// Parses DigitalOcean Droplets JSON (`/v2/droplets` response or array).
pub fn parse_digitalocean_json(content: &str) -> Result<Vec<CloudHostCandidate>, GemaError> {
    let root: Value = serde_json::from_str(content)
        .map_err(|err| GemaError::Validation(format!("Invalid DigitalOcean JSON: {err}")))?;

    let droplets = if let Some(arr) = root.as_array() {
        arr
    } else if let Some(arr) = root.get("droplets").and_then(Value::as_array) {
        arr
    } else {
        return Err(GemaError::Validation(
            "Expected DigitalOcean JSON with 'droplets' array".to_string(),
        ));
    };

    let mut out = Vec::new();
    for d in droplets {
        let v4 = d
            .get("networks")
            .and_then(|n| n.get("v4"))
            .and_then(Value::as_array);
        let mut public_ip: Option<String> = None;
        let mut private_ip: Option<String> = None;
        if let Some(addrs) = v4 {
            for net in addrs {
                let kind = net.get("type").and_then(Value::as_str).unwrap_or("");
                let Some(ip) = non_empty_json_str(net.get("ip_address")) else {
                    continue;
                };
                if kind == "public" && public_ip.is_none() {
                    public_ip = Some(ip);
                } else if kind == "private" && private_ip.is_none() {
                    private_ip = Some(ip);
                } else if public_ip.is_none() {
                    public_ip = Some(ip);
                }
            }
        }
        let Some(address) = public_ip.or(private_ip) else {
            continue;
        };

        let label = non_empty_json_str(d.get("name"))
            .or_else(|| {
                d.get("id")
                    .and_then(Value::as_u64)
                    .map(|id| format!("droplet-{id}"))
            })
            .unwrap_or_else(|| address.clone());
        let region = d
            .get("region")
            .and_then(|r| non_empty_json_str(r.get("slug")));

        let mut tags = vec!["digitalocean".to_string()];
        if let Some(ref slug) = region {
            tags.push(slug.clone());
        }
        if let Some(size) = non_empty_json_str(d.get("size_slug")) {
            tags.push(size);
        }
        if let Some(t_arr) = d.get("tags").and_then(Value::as_array) {
            for t in t_arr {
                if let Some(ts) = non_empty_json_str(Some(t)) {
                    tags.push(ts);
                }
            }
        }

        out.push(CloudHostCandidate {
            label,
            address,
            port: 22,
            username: Some("root".to_string()),
            group_name: region,
            tags,
        });
    }

    Ok(out)
}

/// Parses GCP Compute Engine instances JSON (`gcloud compute instances list --format=json`
/// or Compute API `items` response).
pub fn parse_gcp_compute_json(content: &str) -> Result<Vec<CloudHostCandidate>, GemaError> {
    let root: Value = serde_json::from_str(content)
        .map_err(|err| GemaError::Validation(format!("Invalid GCP Compute JSON: {err}")))?;

    let mut instances: Vec<&Value> = Vec::new();
    if let Some(arr) = root.as_array() {
        instances.extend(arr);
    } else if let Some(arr) = root.get("items").and_then(Value::as_array) {
        instances.extend(arr);
    } else if let Some(obj) = root.get("items").and_then(Value::as_object) {
        for zone_entry in obj.values() {
            if let Some(arr) = zone_entry.get("instances").and_then(Value::as_array) {
                instances.extend(arr);
            }
        }
    } else {
        return Err(GemaError::Validation(
            "Expected GCP Compute JSON array or 'items'".to_string(),
        ));
    }

    let mut out = Vec::new();
    for inst in instances {
        let status = inst.get("status").and_then(Value::as_str).unwrap_or("");
        if status.eq_ignore_ascii_case("TERMINATED") {
            continue;
        }
        let mut nat_ip: Option<String> = None;
        let mut internal_ip: Option<String> = None;
        if let Some(nics) = inst.get("networkInterfaces").and_then(Value::as_array) {
            for nic in nics {
                if internal_ip.is_none() {
                    internal_ip = non_empty_json_str(nic.get("networkIP"));
                }
                if nat_ip.is_none() {
                    if let Some(configs) = nic.get("accessConfigs").and_then(Value::as_array) {
                        for cfg in configs {
                            if let Some(ip) = non_empty_json_str(cfg.get("natIP")) {
                                nat_ip = Some(ip);
                                break;
                            }
                        }
                    }
                }
            }
        }
        let Some(address) = nat_ip.or(internal_ip) else {
            continue;
        };

        let label = non_empty_json_str(inst.get("name")).unwrap_or_else(|| address.clone());
        let zone = non_empty_json_str(inst.get("zone"))
            .map(|z| z.rsplit('/').next().map(str::to_string).unwrap_or(z));
        let mut tags = vec!["gcp".to_string()];
        if let Some(ref z) = zone {
            tags.push(z.clone());
        }
        if let Some(tag_items) = inst
            .get("tags")
            .and_then(|t| t.get("items"))
            .and_then(Value::as_array)
        {
            for item in tag_items {
                if let Some(s) = non_empty_json_str(Some(item)) {
                    tags.push(s);
                }
            }
        }
        if let Some(labels) = inst.get("labels").and_then(Value::as_object) {
            for (k, v) in labels {
                if let Some(vs) = non_empty_json_str(Some(v)) {
                    tags.push(format!("{k}:{vs}"));
                }
            }
        }

        out.push(CloudHostCandidate {
            label,
            address,
            port: 22,
            username: None,
            group_name: zone,
            tags,
        });
    }

    Ok(out)
}

/// Imports parsed [`CloudHostCandidate`] entries into [`VaultStore`], organizing them into
/// `<provider>` parent group + optional subgroups while skipping duplicate `(address, port, vault_id)`.
pub fn import_cloud_candidates(
    store: &VaultStore,
    provider: CloudProvider,
    candidates: Vec<CloudHostCandidate>,
    vault_id: Option<String>,
) -> Result<CloudImportReport, GemaError> {
    let mut existing_groups = store.list_groups()?;
    let existing_hosts = store.list_hosts()?;

    let mut seen_hosts: HashSet<(String, u16, Option<String>)> = existing_hosts
        .into_iter()
        .map(|h| {
            (
                h.address.to_ascii_lowercase(),
                h.port.unwrap_or(22),
                h.vault_id,
            )
        })
        .collect();

    let mut groups_created = 0usize;
    let mut hosts_imported = 0usize;
    let mut duplicates_skipped = 0usize;
    let mut warnings = Vec::new();

    if candidates.is_empty() {
        warnings.push("No importable hosts found in inventory".to_string());
        return Ok(CloudImportReport {
            provider,
            groups_created,
            hosts_imported,
            duplicates_skipped,
            warnings,
        });
    }

    let parent_id = ensure_group(
        store,
        &mut existing_groups,
        provider.default_group_name(),
        None,
        &vault_id,
        &mut groups_created,
    )?;

    for cand in candidates {
        let addr = cand.address.trim().to_string();
        if addr.is_empty() {
            continue;
        }
        let port = if cand.port == 0 { 22 } else { cand.port };
        let key = (addr.to_ascii_lowercase(), port, vault_id.clone());
        if !seen_hosts.insert(key) {
            duplicates_skipped += 1;
            continue;
        }

        let group_id = match cand
            .group_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(sub) => ensure_group(
                store,
                &mut existing_groups,
                sub,
                Some(&parent_id),
                &vault_id,
                &mut groups_created,
            )?,
            None => parent_id.clone(),
        };

        let label = if cand.label.trim().is_empty() {
            addr.clone()
        } else {
            cand.label.trim().to_string()
        };

        store.save_host(HostInput {
            id: None,
            label,
            address: addr,
            port: Some(port),
            group_id: Some(group_id),
            tags: cand.tags,
            os_hint: None,
            username: cand.username.filter(|u| !u.trim().is_empty()),
            password: SecretUpdate::Keep,
            identity_id: None,
            key_id: None,
            jump_host_id: None,
            theme: None,
            agent_forwarding: false,
            startup_snippet_id: None,
            backspace: BackspaceMode::Default,
            mosh_enabled: false,
            telnet_enabled: false,
            telnet_port: None,
            telnet_username: None,
            telnet_password: SecretUpdate::Keep,
            proxy_type: None,
            proxy_host: None,
            proxy_port: None,
            proxy_username: None,
            proxy_password: SecretUpdate::Keep,
            favorite: false,
            vault_id: vault_id.clone(),
        })?;
        hosts_imported += 1;
    }

    Ok(CloudImportReport {
        provider,
        groups_created,
        hosts_imported,
        duplicates_skipped,
        warnings,
    })
}

/// Reads a local cloud/Ansible inventory file (up to 10 MiB) and imports into `store`.
pub fn import_cloud_file(
    store: &VaultStore,
    provider: CloudProvider,
    path: &Path,
    vault_id: Option<String>,
) -> Result<CloudImportReport, GemaError> {
    let meta = fs::metadata(path)
        .map_err(|err| GemaError::Io(format!("Failed to stat '{}': {err}", path.display())))?;
    if !meta.is_file() {
        return Err(GemaError::Validation(format!(
            "'{}' is not a regular file",
            path.display()
        )));
    }
    if meta.len() > MAX_CLOUD_IMPORT_BYTES {
        return Err(GemaError::Validation(format!(
            "Inventory file '{}' exceeds 10 MiB limit",
            path.display()
        )));
    }
    let content = fs::read_to_string(path)
        .map_err(|err| GemaError::Io(format!("Failed to read '{}': {err}", path.display())))?;
    let candidates = match provider {
        CloudProvider::Ansible => parse_ansible_inventory(&content)?,
        CloudProvider::AwsEc2 => parse_aws_ec2_json(&content)?,
        CloudProvider::DigitalOcean => parse_digitalocean_json(&content)?,
        CloudProvider::Gcp => parse_gcp_compute_json(&content)?,
    };
    import_cloud_candidates(store, provider, candidates, vault_id)
}

fn ensure_group(
    store: &VaultStore,
    cache: &mut Vec<gema_core::domain::Group>,
    name: &str,
    parent_id: Option<&str>,
    vault_id: &Option<String>,
    created_counter: &mut usize,
) -> Result<String, GemaError> {
    if let Some(found) = cache.iter().find(|g| {
        g.name.eq_ignore_ascii_case(name)
            && g.parent_id.as_deref() == parent_id
            && &g.vault_id == vault_id
    }) {
        return Ok(found.id.clone());
    }
    let saved = store.save_group(GroupInput {
        id: None,
        name: name.to_string(),
        parent_id: parent_id.map(str::to_string),
        default_username: None,
        default_port: None,
        default_identity_id: None,
        theme: None,
        vault_id: vault_id.clone(),
    })?;
    *created_counter += 1;
    let id = saved.id.clone();
    cache.push(saved);
    Ok(id)
}

fn value_to_scalar(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn non_empty_json_str(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn trim_quotes(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn strip_comment_preserve_quotes(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    for ch in line.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                out.push(ch);
            }
            Some(_) => out.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                out.push(ch);
            }
            None if ch == '#' || ch == ';' => break,
            None => out.push(ch),
        }
    }
    out
}

fn split_shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in line.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

fn split_host_port_suffix(token: &str) -> (String, Option<u16>) {
    // Preserve raw IPv6 addresses without port; split `host:port` when single colon + valid port
    if token.matches(':').count() == 1 {
        if let Some((host, port_str)) = token.split_once(':') {
            if let Ok(port) = port_str.parse::<u16>() {
                if !host.is_empty() && port > 0 {
                    return (host.to_string(), Some(port));
                }
            }
        }
    }
    (token.to_string(), None)
}
