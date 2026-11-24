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
source. Whoever mints a group's `portal.key`
([step 2](../spec/steps/02-mint-portal.md)) reads them, and so does each
Dropspot operator who takes the community's settings from them, such as with
`portal-dropspot --community`; each accepts them only when the `.hash` file
matches. Share the hash with them through a channel you trust, and publish the
files wherever they can fetch them. Members read neither file: the
`portal.key` they turn carries the manifest and its hash.