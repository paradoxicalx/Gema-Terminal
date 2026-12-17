use std::sync::Arc;

use gema_storage::cloud_import::{
    import_cloud_candidates, import_cloud_file, parse_ansible_inventory, parse_aws_ec2_json,
    parse_digitalocean_json, parse_gcp_compute_json, CloudProvider,
};
use gema_storage::{InMemorySecretStore, VaultStore};

fn open_mem_store() -> VaultStore {
    VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("in-memory store")
}

#[test]
fn parses_ansible_ini_yaml_and_json_inventories() {
    let ini = r#"
[all:vars]
ansible_user=ubuntu

[webservers]
web-01 ansible_host=10.20.1.10 ansible_port=2222
web-02:2202

[db]
db-primary ansible_host=10.20.2.50 ansible_user=postgres
"#;
    let parsed_ini = parse_ansible_inventory(ini).expect("INI parses");
    assert_eq!(parsed_ini.len(), 3);
    assert_eq!(parsed_ini[0].label, "web-01");
    assert_eq!(parsed_ini[0].address, "10.20.1.10");
    assert_eq!(parsed_ini[0].port, 2222);
    assert_eq!(parsed_ini[0].username.as_deref(), Some("ubuntu"));
    assert_eq!(parsed_ini[0].group_name.as_deref(), Some("webservers"));
    assert_eq!(parsed_ini[1].address, "web-02");
    assert_eq!(parsed_ini[1].port, 2202);
    assert_eq!(parsed_ini[2].username.as_deref(), Some("postgres"));

    let yaml = r#"
all:
  vars:
    ansible_user: deploy
  children:
    k8s:
      hosts:
        ctrl-01:
          ansible_host: 192.168.50.10
          ansible_port: 2200
        node-01:
          ansible_host: 192.168.50.11
"#;
    let parsed_yaml = parse_ansible_inventory(yaml).expect("YAML parses");
    assert_eq!(parsed_yaml.len(), 2);
    assert_eq!(parsed_yaml[0].label, "ctrl-01");
    assert_eq!(parsed_yaml[0].address, "192.168.50.10");
    assert_eq!(parsed_yaml[0].port, 2200);
    assert_eq!(parsed_yaml[0].username.as_deref(), Some("deploy"));
    assert_eq!(parsed_yaml[0].group_name.as_deref(), Some("k8s"));

    let json = r#"{
  "_meta": {
    "hostvars": {
      "bastion": { "ansible_host": "203.0.113.5", "ansible_user": "ops", "ansible_port": 2222 }
    }
  },
  "edge": {
    "hosts": ["bastion"]
  }
}"#;
    let parsed_json = parse_ansible_inventory(json).expect("JSON parses");
    assert_eq!(parsed_json.len(), 1);
    assert_eq!(parsed_json[0].label, "bastion");
    assert_eq!(parsed_json[0].address, "203.0.113.5");
    assert_eq!(parsed_json[0].port, 2222);
    assert_eq!(parsed_json[0].username.as_deref(), Some("ops"));
    assert_eq!(parsed_json[0].group_name.as_deref(), Some("edge"));
}

#[test]
fn parses_aws_digitalocean_and_gcp_json_exports() {
    let aws = r#"{
  "Reservations": [{
    "Instances": [
      {
        "InstanceId": "i-0deadbeef",
        "State": { "Name": "terminated" },
        "PrivateIpAddress": "10.0.0.9"
      },
      {
        "InstanceId": "i-0123456789abcdef0",
        "InstanceType": "t3.small",
        "PublicIpAddress": "54.169.10.20",
        "PrivateIpAddress": "10.0.1.20",
        "State": { "Name": "running" },
        "Placement": { "AvailabilityZone": "ap-southeast-1a" },
        "Tags": [
          { "Key": "Name", "Value": "api-gw" },
          { "Key": "Env", "Value": "prod" }
        ]
      }
    ]
  }]
}"#;
    let aws_hosts = parse_aws_ec2_json(aws).expect("AWS parses");
    assert_eq!(aws_hosts.len(), 1);
    assert_eq!(aws_hosts[0].label, "api-gw");
    assert_eq!(aws_hosts[0].address, "54.169.10.20");
    assert_eq!(aws_hosts[0].group_name.as_deref(), Some("ap-southeast-1a"));
    assert!(aws_hosts[0].tags.contains(&"Env:prod".to_string()));

    let do_json = r#"{
  "droplets": [{
    "id": 999,
    "name": "do-worker-01",
    "size_slug": "s-2vcpu-4gb",
    "region": { "slug": "sgp1" },
    "tags": ["queue", "prod"],
    "networks": {
      "v4": [
        { "ip_address": "10.104.0.2", "type": "private" },
        { "ip_address": "139.59.220.4", "type": "public" }
      ]
    }
  }]
}"#;
    let do_hosts = parse_digitalocean_json(do_json).expect("DO parses");
    assert_eq!(do_hosts.len(), 1);
    assert_eq!(do_hosts[0].label, "do-worker-01");
    assert_eq!(do_hosts[0].address, "139.59.220.4");
    assert_eq!(do_hosts[0].username.as_deref(), Some("root"));
    assert_eq!(do_hosts[0].group_name.as_deref(), Some("sgp1"));

    let gcp_json = r#"{
  "items": [{
    "name": "gke-pool-node",
    "status": "RUNNING",
    "zone": "https://www.googleapis.com/compute/v1/projects/demo/zones/asia-southeast2-a",
    "tags": { "items": ["http-server"] },
    "labels": { "tier": "backend" },
    "networkInterfaces": [{
      "networkIP": "10.184.0.4",
      "accessConfigs": [{ "natIP": "34.101.88.12" }]
    }]
  }]
}"#;
    let gcp_hosts = parse_gcp_compute_json(gcp_json).expect("GCP parses");
    assert_eq!(gcp_hosts.len(), 1);
    assert_eq!(gcp_hosts[0].label, "gke-pool-node");
    assert_eq!(gcp_hosts[0].address, "34.101.88.12");
    assert_eq!(
        gcp_hosts[0].group_name.as_deref(),
        Some("asia-southeast2-a")
    );
    assert!(gcp_hosts[0].tags.contains(&"tier:backend".to_string()));
}

#[test]
fn cloud_import_deduplicates_and_isolates_by_vault_id() {
    let store = open_mem_store();
    let dir = tempfile::tempdir().expect("tempdir");
    let inv_path = dir.path().join("hosts.ini");
    std::fs::write(
        &inv_path,
        "[apps]\napp1 ansible_host=10.50.0.10 ansible_user=deploy\n",
    )
    .unwrap();

    let first = import_cloud_file(&store, CloudProvider::Ansible, &inv_path, None).unwrap();
    assert_eq!(first.groups_created, 2); // "Ansible Inventory" + "apps"
    assert_eq!(first.hosts_imported, 1);
    assert_eq!(first.duplicates_skipped, 0);

    // Re-importing in the same vault skips duplicate
    let second = import_cloud_file(&store, CloudProvider::Ansible, &inv_path, None).unwrap();
    assert_eq!(second.hosts_imported, 0);
    assert_eq!(second.duplicates_skipped, 1);

    // Importing into a Team Vault creates separate vault-scoped entries
    let candidates = parse_ansible_inventory("[apps]\napp1 ansible_host=10.50.0.10\n").unwrap();
    let team = import_cloud_candidates(
        &store,
        CloudProvider::Ansible,
        candidates,
        Some("team-vault-1".into()),
    )
    .unwrap();
    assert_eq!(team.hosts_imported, 1);
    assert_eq!(store.list_hosts().unwrap().len(), 2);
}
