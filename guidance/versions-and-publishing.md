# Versions and publishing

## Identity

A community's identity, its
[community hash](../spec/manifest.md#community-hash), is fixed when it is
minted ([step 1](../spec/steps/01-mint-community.md)).

## Name

Name the community with a URI you control, such as the repository URL where
you publish its files.

## Publishing

A minted community's [files](../spec/manifest.md#files) hold no secrets and can
be published anywhere, such as a GitHub repository, alongside the annotated
source. PortalKey minting accepts them only when the `.hash` file matches
([step 2](../spec/steps/02-mint-portal.md)), so share the hash with members
through a channel you trust, and publish the files wherever they can fetch
them.