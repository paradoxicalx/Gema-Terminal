//! SQLite Vault persistence and fail-closed OS keychain storage for Gema Terminal.

pub mod cloud_import;
pub mod external_import;
pub mod import_export;
pub mod migrations;
pub mod secrets;
#[cfg(any(windows, test))]
mod split_secret;
pub mod vault;

pub use cloud_import::{
    import_cloud_candidates, import_cloud_file, parse_ansible_inventory, parse_aws_ec2_json,
    parse_digitalocean_json, parse_gcp_compute_json, CloudHostCandidate, CloudImportReport,
    CloudProvider,
};

pub use external_import::{
    default_tabby_config_path, default_termius_db_path, detect_local_apps,
    import_external_selection, parse_tabby_config, parse_termius_export,
    read_current_leveldb_records, read_local_tabby, read_local_termius,
    read_local_termius_with_key, snappy_uncompress, DetectedLocalApp, DetectedLocalApps,
    ExternalCommitReport, ExternalImportPreview, ExternalPreviewHost, ExternalPreviewKey,
};

pub use import_export::{
    export_lintas_json, import_known_hosts_text, import_lintas_json, import_ssh_config_text,
    parse_known_hosts_file, parse_ssh_config, restore_own_backup, ImportReport,
    KnownHostsParseResult, SkippedItem, SshConfigHost, SshConfigParseResult,
};
pub use secrets::{InMemorySecretStore, OsKeyringStore, SecretStore, UnavailableSecretStore};
pub use vault::{HostSecrets, KeySecrets, VaultStore};
