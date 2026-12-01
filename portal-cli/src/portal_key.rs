// SPDX-License-Identifier: BUSL-1.1
use std::{
    error::Error,
    fs,
    io::{self, Write},
    path::Path,
};

use portal::{Extensions, Failure, GROUP_SECRET_BYTES, Member, PortalKey, manifest::Manifest};
use zeroize::Zeroizing;

pub(super) fn mint(
    community_path: &Path,
    group_label: &str,
    extensions_path: Option<&Path>,
    output_directory: &Path,
) -> Result<(), Box<dyn Error>> {
    // Every failed check is Step 2's InvalidPortalKey; writing the key fails with its I/O error.
    let invalid = |detail: String| portal::Error::new(Failure::InvalidPortalKey, detail);
    if !community_path
        .extension()
        .is_some_and(|extension| extension == "community")
    {
        return Err(invalid("COMMUNITY must be a .community file".to_owned()).into());
    }

    let community_bytes = fs::read(community_path)
        .map_err(|error| invalid(format!("{}: {error}", community_path.display())))?;
    let hash_path = community_path.with_extension("hash");
    let hash_bytes = fs::read(&hash_path)
        .map_err(|error| invalid(format!("{}: {error}", hash_path.display())))?;
    let manifest = Manifest::from_files(&community_bytes, &hash_bytes)
        .map_err(|error| invalid(error.to_string()))?;

    let extensions = match extensions_path {
        Some(path) => read_extensions(path).map_err(invalid)?,
        None => Extensions::none(),
    };

    let output_path = output_directory.join("portal.key");
    let mut group_secret = Zeroizing::new([0; GROUP_SECRET_BYTES]);
    getrandom::fill(&mut *group_secret)
        .map_err(|error| invalid(format!("secure entropy unavailable: {error}")))?;
    let portal_key = PortalKey::with_extensions(
        manifest,
        group_label.to_owned(),
        extensions,
        &mut group_secret,
    )
    .map_err(|error| invalid(error.to_string()))?;

    write_key_file(&output_path, &portal_key.to_file())?;
    // Step 2: once portal.key is written, minting erases group_secret; dropping the key does.
    drop(portal_key);
    println!("Minted secret PortalKey at {}", output_path.display());
    Ok(())
}

pub(super) fn validate(path: &Path) -> Result<(), Box<dyn Error>> {
    let member = Member::turn(path)?;
    let portal_key = member.key();
    let manifest = portal_key.manifest();
    println!(
        "Validated PortalKey for group {:?} in {} v{}: {} Dropspots, community hash {}",
        portal_key.group_label(),
        manifest.settings().name,
        manifest.settings().version,
        member.parameters().dropspot_count,
        manifest.hash_file()
    );
    super::report_extensions("Community", manifest.extensions());
    super::report_extensions("Group", portal_key.group_extensions());
    Ok(())
}

/// A group's extensions, from the `[extensions]` table of the TOML file at `path`.
fn read_extensions(path: &Path) -> Result<Extensions, String> {
    let text = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let source = toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    portal_cli::extensions_from_source(&source)
        .map_err(|errors| format!("{}: {}", path.display(), errors.join("; ")))
}

fn write_key_file(path: &Path, contents: &[u8]) -> Result<(), Box<dyn Error>> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        // The file is secret (Step 2).
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            io::Error::new(
                error.kind(),
                format!(
                    "{} already exists; portal.key files are immutable",
                    path.display()
                ),
            )
        } else {
            error
        }
    })?;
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
