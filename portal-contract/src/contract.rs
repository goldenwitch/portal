// SPDX-License-Identifier: BUSL-1.1
//! The community and group contracts of `proposals/contracts.md`, read from a `PortalKey`'s
//! extensions.

use std::collections::BTreeMap;

use portal::{PortalKey, core::crypto::Sha256};
use toml::{Table, Value as Toml};

use crate::{ContractError, types::Type};

/// The community extension that holds the community contract.
pub const COMMUNITY_EXTENSION: &str = "contract-community";
/// The group extension that holds the group contract.
pub const GROUP_EXTENSION: &str = "contract-group";

/// The largest `max_message_bytes` a community may allow.
pub const MAX_MESSAGE_BYTES: u32 = 1 << 24;
/// The deepest `max_depth` a community may allow.
pub const MAX_DEPTH: usize = 32;
/// The most messages one group contract declares.
pub const MAX_MESSAGES: usize = 1024;
/// A frame's bytes before its value: its length, kind, tag, and id.
pub const FRAME_OVERHEAD: u64 = 4 + 1 + 2 + 8;

/// What a message's sender expects of its receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Behavior {
    /// One message, no answer.
    Notify,
    /// A message answered by exactly one response.
    Request,
}

impl Behavior {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "notify" => Some(Self::Notify),
            "request" => Some(Self::Request),
            _ => None,
        }
    }
}

/// The ceiling a community sets on its groups' contracts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommunityContract {
    pub max_message_bytes: u32,
    pub max_depth: usize,
    pub behaviors: Vec<Behavior>,
}

impl Default for CommunityContract {
    /// The ceiling of a community without a community contract.
    fn default() -> Self {
        Self {
            max_message_bytes: 1 << 20,
            max_depth: 8,
            behaviors: vec![Behavior::Notify, Behavior::Request],
        }
    }
}

impl CommunityContract {
    /// The community contract `bytes` hold.
    pub fn parse(bytes: &[u8]) -> Result<Self, ContractError> {
        let mut document = Document::parse(bytes, "community contract")?;
        let max_message_bytes = document.integer("max_message_bytes", 1, MAX_MESSAGE_BYTES)?;
        let max_depth = document.integer("max_depth", 1, MAX_DEPTH as u32)? as usize;
        let names = document.take("behaviors")?;
        let names = names
            .as_array()
            .filter(|names| !names.is_empty())
            .ok_or_else(|| document.error("behaviors must be a nonempty array"))?;
        let mut behaviors = Vec::new();
        for name in names {
            let behavior = name
                .as_str()
                .and_then(Behavior::parse)
                .ok_or_else(|| document.error(&format!("{name} is not a behavior")))?;
            if behaviors.contains(&behavior) {
                return Err(document.error(&format!("{name} repeats")));
            }
            behaviors.push(behavior);
        }
        document.finish()?;
        Ok(Self {
            max_message_bytes,
            max_depth,
            behaviors,
        })
    }
}

/// One message a group contract declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageType {
    pub name: String,
    pub tag: u16,
    pub behavior: Behavior,
    /// A notify's body, or a request's request.
    pub body: Type,
    /// A request's response.
    pub response: Option<Type>,
}

impl MessageType {
    /// The types this message's frames carry.
    fn types(&self) -> impl Iterator<Item = &Type> {
        std::iter::once(&self.body).chain(&self.response)
    }
}

/// The messages a group speaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupContract {
    pub max_message_bytes: u32,
    pub messages: Vec<MessageType>,
}

impl GroupContract {
    /// The group contract `bytes` hold, checked on its own; `Contract::new` checks its fit.
    pub fn parse(bytes: &[u8]) -> Result<Self, ContractError> {
        let mut document = Document::parse(bytes, "group contract")?;
        let max_message_bytes = document.integer("max_message_bytes", 1, MAX_MESSAGE_BYTES)?;
        let entries = document.take("messages")?;
        let entries = entries
            .as_array()
            .filter(|entries| (1..=MAX_MESSAGES).contains(&entries.len()))
            .ok_or_else(|| document.error(&format!("messages must be 1..{MAX_MESSAGES} tables")))?;
        let mut messages: Vec<MessageType> = Vec::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            let message = message(entry, &format!("group contract: messages[{index}]"))?;
            if messages.iter().any(|other| other.name == message.name) {
                return Err(document.error(&format!("message {} repeats", message.name)));
            }
            if messages.iter().any(|other| other.tag == message.tag) {
                return Err(document.error(&format!("tag {} repeats", message.tag)));
            }
            messages.push(message);
        }
        document.finish()?;
        Ok(Self {
            max_message_bytes,
            messages,
        })
    }
}

/// One `[[messages]]` table.
fn message(entry: &Toml, at: &str) -> Result<MessageType, ContractError> {
    let table = entry
        .as_table()
        .ok_or_else(|| ContractError::Document(format!("{at} must be a table")))?;
    let mut document = Document {
        table: table.clone(),
        at: at.to_owned(),
    };
    let name = document.take("name")?;
    let name = name
        .as_str()
        .filter(|name| portal::core::extensions::is_name(name))
        .ok_or_else(|| document.error("name must be 1..64 of a-z, 0-9, `-`, `_`"))?
        .to_owned();
    let tag = document.integer("tag", 1, u32::from(u16::MAX))? as u16;
    let behavior = document.take("behavior")?;
    let behavior = behavior
        .as_str()
        .and_then(Behavior::parse)
        .ok_or_else(|| document.error("behavior must be notify or request"))?;
    let (body, response) = match behavior {
        Behavior::Notify => (document.ty("body")?, None),
        Behavior::Request => (document.ty("request")?, Some(document.ty("response")?)),
    };
    document.finish()?;
    Ok(MessageType {
        name,
        tag,
        behavior,
        body,
        response,
    })
}

/// A group contract that fits its community's, with what the pipe needs of both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    pub community: CommunityContract,
    pub group: GroupContract,
    by_name: BTreeMap<String, usize>,
    by_tag: BTreeMap<u16, usize>,
    preamble: [u8; 32],
}

impl Contract {
    /// The contract a `PortalKey` holds: its community's `contract-community`, or the default
    /// ceiling, and its group's `contract-group`, which must fit.
    pub fn of(key: &PortalKey) -> Result<Self, ContractError> {
        let community_bytes = key
            .manifest()
            .extensions()
            .get(COMMUNITY_EXTENSION)
            .unwrap_or_default();
        let group_bytes = key
            .group_extensions()
            .get(GROUP_EXTENSION)
            .ok_or(ContractError::NoGroupContract)?;
        let community = match community_bytes.is_empty() {
            true => CommunityContract::default(),
            false => CommunityContract::parse(community_bytes)?,
        };
        let group = GroupContract::parse(group_bytes)?;
        let preamble = Sha256.hash(&[
            &prefix(b"portal.contract"),
            b"portal.contract",
            key.manifest().community_hash(),
            &prefix(community_bytes),
            community_bytes,
            &prefix(group_bytes),
            group_bytes,
        ]);
        Self::new(community, group, preamble)
    }

    /// `community` and `group`, once `group` fits inside `community`, opened with `preamble`.
    pub fn new(
        community: CommunityContract,
        group: GroupContract,
        preamble: [u8; 32],
    ) -> Result<Self, ContractError> {
        let misfit = |detail: String| ContractError::Misfit(detail);
        if group.max_message_bytes > community.max_message_bytes {
            return Err(misfit(format!(
                "max_message_bytes {} is past the community's {}",
                group.max_message_bytes, community.max_message_bytes
            )));
        }
        for message in &group.messages {
            if !community.behaviors.contains(&message.behavior) {
                return Err(misfit(format!(
                    "{} uses {:?}, which the community does not allow",
                    message.name, message.behavior
                )));
            }
            for ty in message.types() {
                if ty.depth() > community.max_depth {
                    return Err(misfit(format!(
                        "{} nests {} deep, past the community's {}",
                        message.name,
                        ty.depth(),
                        community.max_depth
                    )));
                }
                let largest = FRAME_OVERHEAD.saturating_add(ty.max_encoded_bytes());
                if largest > u64::from(group.max_message_bytes) {
                    return Err(misfit(format!(
                        "{} may take {largest} bytes, past max_message_bytes {}",
                        message.name, group.max_message_bytes
                    )));
                }
            }
        }
        let by_name = (group.messages.iter().enumerate())
            .map(|(index, message)| (message.name.clone(), index))
            .collect();
        let by_tag = (group.messages.iter().enumerate())
            .map(|(index, message)| (message.tag, index))
            .collect();
        Ok(Self {
            community,
            group,
            by_name,
            by_tag,
            preamble,
        })
    }

    pub fn message(&self, name: &str) -> Option<&MessageType> {
        self.by_name
            .get(name)
            .map(|index| &self.group.messages[*index])
    }

    pub fn message_by_tag(&self, tag: u16) -> Option<&MessageType> {
        self.by_tag
            .get(&tag)
            .map(|index| &self.group.messages[*index])
    }

    /// What each side writes before its first frame.
    pub fn preamble(&self) -> &[u8; 32] {
        &self.preamble
    }
}

fn prefix(bytes: &[u8]) -> [u8; 4] {
    u32::try_from(bytes.len())
        .expect("an extension value fits a U32")
        .to_be_bytes()
}

/// A TOML table read key by key, refusing what is left over.
struct Document {
    table: Table,
    at: String,
}

impl Document {
    fn parse(bytes: &[u8], at: &str) -> Result<Self, ContractError> {
        let invalid = |detail: String| ContractError::Document(format!("{at}: {detail}"));
        let text = std::str::from_utf8(bytes).map_err(|_| invalid("not UTF-8".to_owned()))?;
        let table = toml::from_str(text).map_err(|error| invalid(error.to_string()))?;
        Ok(Self {
            table,
            at: at.to_owned(),
        })
    }

    fn error(&self, detail: &str) -> ContractError {
        ContractError::Document(format!("{}: {detail}", self.at))
    }

    fn take(&mut self, key: &str) -> Result<Toml, ContractError> {
        self.table
            .remove(key)
            .ok_or_else(|| self.error(&format!("{key} is required")))
    }

    fn integer(&mut self, key: &str, min: u32, max: u32) -> Result<u32, ContractError> {
        let value = self.take(key)?;
        value
            .as_integer()
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| (min..=max).contains(value))
            .ok_or_else(|| self.error(&format!("{key} must be an integer in {min}..{max}")))
    }

    fn ty(&mut self, key: &str) -> Result<Type, ContractError> {
        let value = self.take(key)?;
        Type::from_toml(&value, &format!("{}.{key}", self.at))
    }

    fn finish(&self) -> Result<(), ContractError> {
        match self.table.keys().next() {
            None => Ok(()),
            Some(key) => Err(self.error(&format!("{key} is not part of a contract"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUP: &str = r#"
max_message_bytes = 4096

[[messages]]
name = "sum"
tag = 1
behavior = "request"
request = { struct = [{ name = "a", type = "u64" }, { name = "b", type = "u64" }] }
response = "u64"

[[messages]]
name = "log"
tag = 2
behavior = "notify"
body = { string = 1024 }
"#;

    fn contract(community: CommunityContract, group: &str) -> Result<Contract, ContractError> {
        Contract::new(community, GroupContract::parse(group.as_bytes())?, [0; 32])
    }

    #[test]
    fn a_group_contract_reads_and_fits_the_default_ceiling() {
        let contract = contract(CommunityContract::default(), GROUP).unwrap();
        let sum = contract.message("sum").unwrap();
        assert_eq!(sum.behavior, Behavior::Request);
        assert_eq!(sum.response, Some(Type::U64));
        assert_eq!(contract.message_by_tag(2).unwrap().name, "log");
        assert!(contract.message("nothing").is_none());

        let community = CommunityContract::parse(
            b"max_message_bytes = 4096\nmax_depth = 2\nbehaviors = [\"request\", \"notify\"]\n",
        )
        .unwrap();
        assert!(Contract::new(community, contract.group, [0; 32]).is_ok());
    }

    #[test]
    fn a_group_contract_that_does_not_fit_is_refused() {
        let ceiling = |max_message_bytes, max_depth, behaviors: &[Behavior]| CommunityContract {
            max_message_bytes,
            max_depth,
            behaviors: behaviors.to_vec(),
        };
        let both = [Behavior::Notify, Behavior::Request];
        for (community, expected) in [
            (ceiling(2048, 8, &both), "max_message_bytes 4096"),
            (ceiling(4096, 1, &both), "sum nests 2 deep"),
            (ceiling(4096, 8, &[Behavior::Notify]), "sum uses Request"),
        ] {
            match contract(community, GROUP) {
                Err(ContractError::Misfit(detail)) => {
                    assert!(detail.contains(expected), "{detail}")
                }
                other => panic!("{other:?}"),
            }
        }
        // A message whose largest frame is past the group's own bound.
        let big = GROUP.replace("{ string = 1024 }", "{ string = 4082 }");
        match contract(CommunityContract::default(), &big) {
            Err(ContractError::Misfit(detail)) => assert!(detail.contains("log may take 4101")),
            other => panic!("{other:?}"),
        }
        let fits = GROUP.replace("{ string = 1024 }", "{ string = 4077 }");
        assert!(contract(CommunityContract::default(), &fits).is_ok());
    }

    #[test]
    fn contract_documents_outside_their_forms_are_refused() {
        for group in [
            GROUP.replace("tag = 2", "tag = 1"),
            GROUP.replace("name = \"log\"", "name = \"sum\""),
            GROUP.replace("tag = 2", "tag = 0"),
            GROUP.replace("behavior = \"notify\"", "behavior = \"stream\""),
            GROUP.replace("body = ", "request = "),
            GROUP.replace("response = \"u64\"", ""),
            GROUP.replace("max_message_bytes = 4096", "max_message_bytes = 0"),
            format!("{GROUP}extra = 1\n"),
            GROUP.replace("tag = 2", "tag = 2\nextra = 1"),
            "max_message_bytes = 64\nmessages = []\n".to_owned(),
            "not toml".to_owned(),
        ] {
            assert!(
                matches!(
                    GroupContract::parse(group.as_bytes()),
                    Err(ContractError::Document(_))
                ),
                "{group}"
            );
        }
        for community in [
            "max_message_bytes = 1\nmax_depth = 1\nbehaviors = []\n",
            "max_message_bytes = 1\nmax_depth = 1\nbehaviors = [\"notify\", \"notify\"]\n",
            "max_message_bytes = 1\nmax_depth = 33\nbehaviors = [\"notify\"]\n",
            "max_message_bytes = 16777217\nmax_depth = 1\nbehaviors = [\"notify\"]\n",
            "max_depth = 1\nbehaviors = [\"notify\"]\n",
        ] {
            assert!(
                CommunityContract::parse(community.as_bytes()).is_err(),
                "{community}"
            );
        }
    }
}
