#![forbid(unsafe_code)]

use std::{
    error::Error,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Parser, Subcommand};
use portal::{GROUP_SECRET_BYTES, Portal, PortalKey, manifest::Manifest};
use portal_community_cli::{EXAMPLE_SOURCE, error_messages, mint};
use zeroize::Zeroizing;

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
        } => mint_portal_key(&community, &group_label, &output_directory),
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
        let portal = Portal::open(path)?;
        report_portal_key(&portal);
        return Ok(());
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
                "{} is a complete manifest source; run `portal-community mint` to write its .community and .hash files",
                path.display()
            );
            Ok(())
        }
        Err(errors) => fail(errors),
    }
}

fn mint_portal_key(
    community_path: &Path,
    group_label: &str,
    output_directory: &Path,
) -> Result<(), Box<dyn Error>> {
    if !community_path
        .extension()
        .is_some_and(|extension| extension == "community")
    {
        return Err("COMMUNITY must be a .community file".into());
    }

    let community_bytes = fs::read(community_path)?;
    let hash_path = community_path.with_extension("hash");
    let hash_bytes =
        fs::read(&hash_path).map_err(|error| format!("{}: {error}", hash_path.display()))?;
    let manifest =
        Manifest::from_files(&community_bytes, &hash_bytes).map_err(|error| error.to_string())?;

    let output_path = output_directory.join("portal.key");
    refuse_overwrite(&output_path, false)?;

    let mut group_secret = Zeroizing::new([0; GROUP_SECRET_BYTES]);
    getrandom::fill(&mut *group_secret)
        .map_err(|error| format!("secure entropy unavailable: {error}"))?;
    let portal_key = PortalKey::from_secret(manifest, group_label.to_owned(), &mut group_secret)
        .map_err(|error| error.to_string())?;
    let portal_key_file = portal_key.to_file().map_err(|error| error.to_string())?;

    write_portal_key_file(&output_path, &portal_key_file)?;
    drop(portal_key_file);
    drop(portal_key);
    println!("Minted secret PortalKey at {}", output_path.display());
    Ok(())
}

fn write_portal_key_file(path: &Path, contents: &[u8]) -> Result<(), Box<dyn Error>> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    if let Err(error) = file.write_all(contents) {
        drop(file);
        if let Err(cleanup_error) = fs::remove_file(path) {
            return Err(format!(
                "{error}; additionally failed to remove partial portal.key: {cleanup_error}"
            )
            .into());
        }
        return Err(error.into());
    }
    Ok(())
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
    println!(
        "{label} {} v{}: {} Dropspots, quorum {}, community hash {}",
        manifest.settings().name,
        manifest.settings().version,
        manifest.dropspot_count(),
        manifest.quorum_dropspot_count(),
        manifest.hash_file()
    );
}

fn report_portal_key(portal: &Portal) {
    let portal_key = portal.key();
    let manifest = portal_key.manifest();
    println!(
        "Validated PortalKey for group {:?} in {} v{}: {} Dropspots, community hash {}",
        portal_key.group_label(),
        manifest.settings().name,
        manifest.settings().version,
        manifest.dropspot_count(),
        manifest.hash_file()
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
