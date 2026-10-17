# Versions and publishing

## Identity

A community's [community hash](../spec/manifest.md#community-hash) is its
identity: a change to any value, its name, or its version makes a new community
([Step 1](../spec/steps/01-mint-community.md)).

## Name

Name the community with a URI you control, such as the repository URL where
you publish its files.

## Publishing

A minted community's [files](../spec/manifest.md#files) hold no secrets and can
be published anywhere, such as a GitHub repository, alongside the annotated
source. PortalKey minting accepts them only when the `.hash` file matches
([Step 2](../spec/steps/02-mint-portal.md)), so share the hash with members
through a channel you trust, and publish the files wherever they can fetch
them.
