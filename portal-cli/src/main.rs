#![forbid(unsafe_code)]

use std::{
    error::Error,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

use clap::{Parser, Subcommand};
use portal::manifest::Manifest;
use portal_cli::{EXAMPLE_SOURCE, error_messages, mint};

mod portal_key;
mod rendezvous;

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
    },
    /// Publish through the community's Dropspots and answer each tunnel with an HTTP/3 echo.
    Pitch {
        #[arg(value_name = "KEY")]
        key: PathBuf,
        /// An address to read knocks at; repeat for more.
        #[arg(long, value_name = "ADDRESS", required = true)]
        listen: Vec<SocketAddr>,
        /// An address to publish, where knocks reach a listening address; the listening
        /// addresses by default.
        #[arg(long, value_name = "ADDRESS")]
        advertise: Vec<SocketAddr>,
        /// Exit once this many tunnels have closed.
        #[arg(long, value_name = "COUNT")]
        tunnels: Option<u64>,
    },
    /// Find a pitcher of the group, send a message through the tunnel, and print the reply.
    Catch {
        #[arg(value_name = "KEY")]
        key: PathBuf,
        #[arg(long, value_name = "TEXT", default_value = "hello through the portal")]
        message: String,
        /// Give up after this many seconds.
        #[arg(long, value_name = "SECONDS", default_value_t = 120)]
        timeout: u64,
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
        } => portal_key::mint(&community, &group_label, &output_directory),
        Command::Pitch {
            key,
            listen,
            advertise,
            tunnels,
        } => runtime()?.block_on(rendezvous::pitch(&key, &listen, advertise, tunnels)),
        Command::Catch {
            key,
            message,
            timeout,
        } => runtime()?.block_on(rendezvous::catch(
            &key,
            &message,
            Duration::from_secs(timeout),
        )),
    }
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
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
    println!(
        "{label} {} v{}: {} Dropspots, quorum {} of {} Dropspots and {} of {} rounds, community hash {}",
        manifest.settings().name,
        manifest.settings().version,
        manifest.dropspot_count(),
        manifest.quorum_dropspot_count(),
        manifest.dropspot_count(),
        manifest.round_quorum_count(),
        manifest.settings().community.window_rounds,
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
