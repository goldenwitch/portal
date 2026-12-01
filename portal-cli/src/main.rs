// SPDX-License-Identifier: BUSL-1.1
#![forbid(unsafe_code)]

use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Parser, Subcommand};
use portal::{core::parameters::Parameters, manifest::Manifest};
use portal_cli::{EXAMPLE_SOURCE, error_messages, mint};

mod portal_key;

#[derive(Debug, Parser)]
#[command(
    name = "portal-cli",
    about = "Provision and validate Portal communities and keys"
)]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create an editable manifest source from the example community.
    Init {
        #[arg(value_name = "SOURCE", default_value = "manifest.toml")]
        path: PathBuf,
        #[arg(long)]
        force: bool,
    },
    /// Check a .community file and its .hash, or report what keeps a source from minting.
    Validate {
        #[arg(value_name = "FILE")]
        path: PathBuf,
    },
    /// Write a source's canonical form to a .community file and its hash to a .hash file.
    Mint {
        #[arg(value_name = "SOURCE")]
        source: PathBuf,
        /// The .community file to write; the source's name with `.community` by default.
        #[arg(value_name = "COMMUNITY")]
        community: Option<PathBuf>,
        #[arg(long)]
        force: bool,
    },
    /// Create a secret portal.key from a verified community.
    MintKey {
        #[arg(value_name = "COMMUNITY")]
        community: PathBuf,
        #[arg(long, value_name = "LABEL")]
        group_label: String,
        #[arg(long = "output-dir", value_name = "DIRECTORY", default_value = ".")]
        output_directory: PathBuf,
        /// A TOML file whose `[extensions]` table holds the group's extensions.
        #[arg(long, value_name = "FILE")]
        extensions: Option<PathBuf>,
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
            source,
            community,
            force,
        } => {
            let community = community.unwrap_or_else(|| source.with_extension("community"));
            mint_community(&source, &community, force)
        }
        Command::MintKey {
            community,
            group_label,
            output_directory,
            extensions,
        } => portal_key::mint(
            &community,
            &group_label,
            extensions.as_deref(),
            &output_directory,
        ),
    }
}

fn initialize(path: &Path, force: bool) -> Result<(), Box<dyn Error>> {
    refuse_overwrite(path, force)?;
    fs::write(path, EXAMPLE_SOURCE)?;
    println!("Created manifest source {}", path.display());
    Ok(())
}

fn validate(path: &Path) -> Result<(), Box<dyn Error>> {
    if path.extension().is_some_and(|extension| extension == "key") {
        return portal_key::validate(path);
    }

    let bytes = fs::read(path)?;
    if path
        .extension()
        .is_some_and(|extension| extension == "community")
    {
        let hash_path = path.with_extension("hash");
        let hash =
            fs::read(&hash_path).map_err(|error| format!("{}: {error}", hash_path.display()))?;
        return match Manifest::from_files(&bytes, &hash) {
            Ok(manifest) => {
                report_manifest("Community", &manifest);
                Ok(())
            }
            Err(error) => fail(error_messages(error)),
        };
    }

    let source = toml::from_str(std::str::from_utf8(&bytes)?)?;
    match mint(&source) {
        Ok(_) => {
            println!(
                "{} is a complete manifest source; run `portal-cli mint` to write its .community and .hash files",
                path.display()
            );
            Ok(())
        }
        Err(errors) => fail(errors),
    }
}

fn mint_community(
    source_path: &Path,
    community_path: &Path,
    force: bool,
) -> Result<(), Box<dyn Error>> {
    let source = toml::from_str(&fs::read_to_string(source_path)?)?;
    let manifest = match mint(&source) {
        Ok(manifest) => manifest,
        Err(errors) => return fail(errors),
    };
    let hash_path = community_path.with_extension("hash");
    refuse_overwrite(community_path, force)?;
    refuse_overwrite(&hash_path, force)?;
    fs::write(community_path, manifest.community_file())?;
    fs::write(&hash_path, manifest.hash_file())?;
    report_manifest("Minted community", &manifest);
    Ok(())
}

fn report_manifest(label: &str, manifest: &Manifest) {
    let parameters = Parameters::of(manifest);
    println!(
        "{label} {} v{}: {} Dropspots, quorum {} of {} Dropspots and {} of {} rounds, community hash {}",
        manifest.settings().name,
        manifest.settings().version,
        parameters.dropspot_count,
        parameters.quorum_dropspot_count,
        parameters.dropspot_count,
        parameters.round_quorum_count,
        parameters.window_rounds,
        manifest.hash_file()
    );
    report_extensions("Community", manifest.extensions());
}

/// Names each extension, its size, and whether it is secret. Values are left to the extension layers that
/// read them: they may be long, and binary.
pub(crate) fn report_extensions(scope: &str, extensions: &portal::Extensions) {
    for (name, extension) in extensions.iter() {
        let secret = if extension.is_secret() {
            ", secret"
        } else {
            ""
        };
        println!(
            "{scope} extension {name}: {} bytes{secret}",
            extension.value().len()
        );
    }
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
