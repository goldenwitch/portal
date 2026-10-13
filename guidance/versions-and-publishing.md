# Versions and publishing

## Identity

A community is identified by its
[community hash](../spec/manifest.md#community-hash), computed from the
manifest's canonical form. The source can carry comments and spacing and can be
edited on any system; minting it gives the same `.community` and `.hash`
[files](../spec/manifest.md#files). Both are lowercase hex with no whitespace,
so committing, cloning, and downloading them leaves them exact, and an altered
`.community` file no longer matches its hash.

Every value is fixed at minting, and changing any of them makes a new
community. A Dropspot that goes away stays in the list, so size the list and choose
operators for the community's whole life.

## Name

Name the community with a URI you control, such as the repository URL where
you publish its files. Two minters who choose identical settings still mint
different communities when their names differ.

## Publishing

A minted community is `NAME.community` and `NAME.hash`
([files](../spec/manifest.md#files)). Both hold no secrets and can be
published anywhere, such as a GitHub repository, alongside the annotated
source. PortalKey minting takes both files, computes the community hash of the
manifest in the `.community` file, and accepts the community only when the
`.hash` file holds that hash
([step 2](../spec/steps/02-mint-portal.md)). Share the hash with members
through a channel you trust, and publish the files wherever they can fetch
them.