#![forbid(unsafe_code)]

use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Parser, Subcommand};
use portal::manifest::{Manifest, ManifestError};
use portal_community_cli::{
    DRAFT_TEMPLATE, error_messages, fault_domain_warnings, hex, mint, settings_from_draft,
};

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
    /// Create an editable TOML draft for a community.
    Init {
        #[arg(value_name = "DRAFT", default_value = "community.toml")]
        path: PathBuf,
        #[arg(long)]
        force: bool,
    },
    /// Check a community manifest, or report what keeps a draft from being one.
    Validate {
        #[arg(value_name = "FILE")]
        path: PathBuf,
    },
    /// Write the manifest for a complete draft and report its community hash.
    Mint {
        #[arg(value_name = "DRAFT")]
        draft: PathBuf,
        #[arg(value_name = "MANIFEST")]
        manifest: PathBuf,
        /// Active pitchers the community is minted for; relation 2 must hold for them.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        assumed_active_pitchers: u64,
        #[arg(long)]
        force: bool,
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
        Command::Mint {
            draft,
            manifest,
            assumed_active_pitchers,
            force,
        } => mint_manifest(&draft, &manifest, assumed_active_pitchers, force),
    }
}

fn initialize(path: &Path, force: bool) -> Result<(), Box<dyn Error>> {
    refuse_overwrite(path, force)?;
    fs::write(path, DRAFT_TEMPLATE)?;
    println!("Created community draft {}", path.display());
    Ok(())
}

fn validate(path: &Path) -> Result<(), Box<dyn Error>> {
    let bytes = fs::read(path)?;
    let syntax_error = match Manifest::parse(&bytes) {
        Ok(manifest) => {
            report_manifest("Community manifest", &manifest);
            return Ok(());
        }
        Err(constraints @ ManifestError::Constraints(_)) => {
            return fail(error_messages(constraints));
        }
        Err(syntax) => syntax,
    };

    // Drafts never hold the Protocol block, so a file with one is a manifest.
    let draft = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| toml::from_str::<toml::Value>(text).ok())
        .filter(|draft| draft.get("protocol").is_none());
    let Some(draft) = draft else {
        return fail(vec![format!("not a community manifest: {syntax_error}")]);
    };
    let manifest = settings_from_draft(&draft)
        .and_then(|settings| Manifest::new(settings).map_err(error_messages));
    match manifest {
        Ok(_) => {
            println!(
                "{} is a complete draft; run `portal-community mint` to write its manifest",
                path.display()
            );
            Ok(())
        }
        Err(errors) => fail(errors),
    }
}

fn mint_manifest(
    draft_path: &Path,
    manifest_path: &Path,
    assumed_active_pitchers: u64,
    force: bool,
) -> Result<(), Box<dyn Error>> {
    let draft = toml::from_str(&fs::read_to_string(draft_path)?)?;
    let manifest = match mint(&draft, assumed_active_pitchers) {
        Ok(manifest) => manifest,
        Err(errors) => return fail(errors),
    };
    refuse_overwrite(manifest_path, force)?;
    fs::write(manifest_path, manifest.as_bytes())?;
    report_manifest("Minted community", &manifest);
    Ok(())
}

fn report_manifest(label: &str, manifest: &Manifest) {
    for warning in fault_domain_warnings(manifest) {
        eprintln!("warning: {warning}");
    }
    println!(
        "{label} v{}: {} Dropspots, quorum {}, community hash {}",
        manifest.settings().version,
        manifest.dropspot_count(),
        manifest.quorum_dropspot_count(),
        hex(manifest.community_hash())
    );
}

fn refuse_overwrite(path: &Path, force: bool) -> Result<(), Box<dyn Error>> {
    if path.exists() && !force {
        return Err(format!(
            "{} already exists; pass --force to replace it",
            path.display()
        )
        .into());
    }
    Ok(())
}

fn fail(errors: Vec<String>) -> Result<(), Box<dyn Error>> {
    for error in &errors {
        eprintln!("error: {error}");
    }
    Err(format!("{} issue(s)", errors.len()).into())
}
