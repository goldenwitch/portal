#![forbid(unsafe_code)]

use std::{error::Error, fs, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use portal::{validate_manifest, ValidationReport};
use portal_community_cli::{mint_document, DRAFT_TEMPLATE};

#[derive(Debug, Parser)]
#[command(
    name = "portal-community",
    about = "Define and mint a Portal community"
)]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create a single TOML draft for the community.
    Init {
        #[arg(value_name = "PATH", default_value = "community.toml")]
        path: PathBuf,
        #[arg(long)]
        force: bool,
    },
    /// Check a TOML draft or minted manifest.
    Validate {
        #[arg(value_name = "MANIFEST")]
        path: PathBuf,
    },
    /// Validate and mint a complete TOML document in place.
    Mint {
        #[arg(value_name = "MANIFEST")]
        path: PathBuf,
    },
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    match Arguments::parse().command {
        Command::Init { path, force } => initialize(&path, force),
        Command::Validate { path } => validate(&path),
        Command::Mint { path } => mint(&path),
    }
}

fn initialize(path: &std::path::Path, force: bool) -> Result<(), Box<dyn Error>> {
    if path.exists() && !force {
        return Err(format!(
            "{} already exists; pass --force to replace it",
            path.display()
        )
        .into());
    }
    fs::write(path, DRAFT_TEMPLATE)?;
    println!("Created draft community document at {}", path.display());
    println!("Fill every placeholder, then run `portal-community validate`.");
    Ok(())
}

fn load(path: &std::path::Path) -> Result<toml::Value, Box<dyn Error>> {
    let source = fs::read_to_string(path)?;
    Ok(toml::from_str(&source)?)
}

fn print_report(report: &ValidationReport) {
    for warning in &report.warnings {
        eprintln!("warning: {warning}");
    }
    for error in &report.errors {
        eprintln!("error: {error}");
    }
}

fn validate(path: &std::path::Path) -> Result<(), Box<dyn Error>> {
    let document = load(path)?;
    let report = validate_manifest(&document);
    print_report(&report);
    if !report.is_valid() {
        return Err(format!(
            "community document is incomplete or invalid ({} issue(s))",
            report.errors.len()
        )
        .into());
    }
    println!(
        "Valid community v{}: {} Dropspots, quorum {}; hash {}",
        document["manifest"]["version"].as_str().unwrap_or_default(),
        report.dropspot_count,
        report.quorum_dropspot_count.unwrap_or_default(),
        document["manifest"]["community_hash"]
            .as_str()
            .filter(|hash| !hash.is_empty())
            .unwrap_or("pending mint")
    );
    Ok(())
}

fn mint(path: &std::path::Path) -> Result<(), Box<dyn Error>> {
    let mut document = load(path)?;
    let summary = match mint_document(&mut document) {
        Ok(summary) => summary,
        Err(errors) => {
            for error in &errors {
                eprintln!("error: {error}");
            }
            return Err(
                format!("community is not ready to mint ({} issue(s))", errors.len()).into(),
            );
        }
    };
    let output = toml::to_string_pretty(&document)?;
    fs::write(path, output)?;
    for warning in &summary.warnings {
        eprintln!("warning: {warning}");
    }
    println!(
        "Minted community v{}: {} Dropspots, quorum {}, hash {}",
        summary.community_version,
        summary.dropspot_count,
        summary.quorum_dropspot_count,
        summary.community_hash
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_mint_records_derived_quorum() {
        let mut document: toml::Value = toml::from_str(DRAFT_TEMPLATE).unwrap();
        fill_valid_document(&mut document);

        let summary = mint_document(&mut document).unwrap();

        assert_eq!(summary.dropspot_count, 16);
        assert_eq!(summary.quorum_dropspot_count, 4);
        assert_eq!(
            document["manifest"]["community_hash"].as_str(),
            Some(summary.community_hash.as_str())
        );
        assert_eq!(
            document["derived"]["quorum_dropspot_count"].as_integer(),
            Some(4)
        );
        assert!(validate_manifest(&document).is_valid());
        assert!(mint_document(&mut document).is_err());
    }

    #[test]
    fn portal_mint_input_is_the_minted_community_manifest() {
        let mut document: toml::Value = toml::from_str(DRAFT_TEMPLATE).unwrap();
        fill_valid_document(&mut document);
        assert!(portal::CommunityManifest::from_toml(&document).is_err());

        let summary = mint_document(&mut document).unwrap();
        let manifest = portal::CommunityManifest::from_toml(&document).unwrap();

        assert_eq!(manifest.identity().hash_hex(), summary.community_hash);
        assert_eq!(manifest.dropspot_count(), 16);
        assert_eq!(manifest.quorum_dropspot_count(), 4);
        assert_eq!(manifest.required_contiguous_rounds(), 3);
        assert_eq!(manifest.round_period_ms(), 1_000);
        assert_eq!(manifest.ip_literal_sni(), "dropspot.invalid");
        assert_eq!(
            manifest.local_bound("clock_skew_seconds"),
            Some(portal::LocalBound {
                minimum: 0,
                maximum: 3_600,
                observable: false,
            })
        );
    }

    #[test]
    fn editing_a_minted_setting_invalidates_the_frozen_hash() {
        let mut document: toml::Value = toml::from_str(DRAFT_TEMPLATE).unwrap();
        fill_valid_document(&mut document);
        mint_document(&mut document).unwrap();
        document["community"]["slot_size_bytes"] = toml::Value::Integer(32768);

        let report = validate_manifest(&document);
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("community_hash does not match")));
    }

    #[test]
    fn duplicate_storage_state_ids_are_rejected() {
        let mut document: toml::Value = toml::from_str(DRAFT_TEMPLATE).unwrap();
        fill_valid_document(&mut document);
        let dropspots = document
            .get_mut("dropspots")
            .and_then(toml::Value::as_array_mut)
            .unwrap();
        let first_storage_id = dropspots[0]["storage_id"].clone();
        dropspots[1]
            .as_table_mut()
            .unwrap()
            .insert("storage_id".to_owned(), first_storage_id);

        let report = validate_manifest(&document);
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("duplicate storage state id")));
    }

    #[test]
    fn explicit_unique_target_names_are_not_forced_to_a_reference_pattern() {
        let mut document: toml::Value = toml::from_str(DRAFT_TEMPLATE).unwrap();
        fill_valid_document(&mut document);
        let dropspots = document
            .get_mut("dropspots")
            .and_then(toml::Value::as_array_mut)
            .unwrap();
        dropspots[0]["name"] = toml::Value::String("primary-east".to_owned());
        dropspots[1]["name"] = toml::Value::String("backup-west".to_owned());

        let report = validate_manifest(&document);
        assert!(report.is_valid(), "{:?}", report.errors);
    }

    #[test]
    fn shared_fault_domains_warn_without_blocking_mint() {
        let mut document: toml::Value = toml::from_str(DRAFT_TEMPLATE).unwrap();
        fill_valid_document(&mut document);
        for dropspot in document["dropspots"].as_array_mut().unwrap() {
            dropspot.as_table_mut().unwrap().insert(
                "fault_domain".to_owned(),
                toml::Value::String("shared".to_owned()),
            );
        }

        let report = validate_manifest(&document);
        assert!(report.errors.is_empty());
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("share fault domains")));
    }

    fn fill_valid_document(document: &mut toml::Value) {
        set(
            document,
            "manifest.version",
            toml::Value::String("1.0.0".to_owned()),
        );
        set(
            document,
            "community.round_period_ms",
            toml::Value::Integer(1_000),
        );
        set(
            document,
            "community.round_gap_limit_ms",
            toml::Value::Integer(5_000),
        );
        set(
            document,
            "community.mean_poll_interval_ms",
            toml::Value::Integer(1_000),
        );
        set(
            document,
            "community.dial_address_limit",
            toml::Value::Integer(8),
        );
        set(
            document,
            "community.quorum.numerator",
            toml::Value::Integer(1),
        );
        set(
            document,
            "community.quorum.denominator",
            toml::Value::Integer(4),
        );
        set(
            document,
            "community.required_contiguous_rounds",
            toml::Value::Integer(3),
        );
        set(
            document,
            "community.poll_schedule_noise.distribution",
            toml::Value::String("exponential".to_owned()),
        );
        set(
            document,
            "analysis.assumed_active_pitcher_count",
            toml::Value::Integer(1),
        );
        set(
            document,
            "protocol.km.threshold_sharing_scheme",
            toml::Value::String("test-scheme".to_owned()),
        );
        set(
            document,
            "protocol.km.share_encoding",
            toml::Value::String("test-share-encoding".to_owned()),
        );
        set(
            document,
            "protocol.km.correct_opening_proof",
            toml::Value::String("test-opening-proof".to_owned()),
        );
        set(
            document,
            "protocol.km.share_block_encoding",
            toml::Value::String("test-block-encoding".to_owned()),
        );
        for setting in [
            "leaf_lifetime_seconds",
            "max_peer_leaf_span_seconds",
            "publication_lifetime_seconds",
            "handshake_budget_seconds",
            "max_connection_seconds",
            "clock_skew_seconds",
            "max_concurrent_handshakes",
            "max_active_publications",
            "max_pending_verifications",
        ] {
            let minimum = if setting == "clock_skew_seconds" {
                0
            } else {
                1
            };
            set(
                document,
                &format!("local_bounds.{setting}.minimum"),
                toml::Value::Integer(minimum),
            );
            set(
                document,
                &format!("local_bounds.{setting}.maximum"),
                toml::Value::Integer(3_600),
            );
            set(
                document,
                &format!("local_bounds.{setting}.observable"),
                toml::Value::Boolean(false),
            );
        }

        if let Some(dropspots) = document
            .get_mut("dropspots")
            .and_then(toml::Value::as_array_mut)
        {
            for (index, dropspot) in dropspots.iter_mut().enumerate() {
                set(
                    dropspot,
                    "host",
                    toml::Value::String("dropspots.example.test".to_owned()),
                );
                set(
                    dropspot,
                    "fault_domain",
                    toml::Value::String(format!("domain-{index}")),
                );
            }
        }
    }

    fn set(root: &mut toml::Value, path: &str, value: toml::Value) {
        let mut components = path.split('.').peekable();
        let mut current = root;
        while let Some(component) = components.next() {
            if components.peek().is_none() {
                current
                    .as_table_mut()
                    .unwrap()
                    .insert(component.to_owned(), value);
                return;
            }
            current = current
                .as_table_mut()
                .unwrap()
                .entry(component.to_owned())
                .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
        }
    }
}
