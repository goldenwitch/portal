use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::CompositionError;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContractRole {
    pub id: String,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContractTransition {
    pub id: String,
    pub from: String,
    pub to: String,
    pub role: String,
    pub request: String,
    pub effect: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContractManifest {
    pub identifier: String,
    pub version: String,
    pub roles: Vec<ContractRole>,
    pub states: Vec<String>,
    pub transitions: Vec<ContractTransition>,
}

impl ContractManifest {
    pub fn remote_shell() -> Self {
        Self {
            identifier: "portal.remote-shell".to_owned(),
            version: "1".to_owned(),
            roles: vec![
                ContractRole {
                    id: "controller".to_owned(),
                    capabilities: Vec::new(),
                },
                ContractRole {
                    id: "executor".to_owned(),
                    capabilities: vec!["process.exec".to_owned()],
                },
            ],
            states: vec![
                "ready".to_owned(),
                "running".to_owned(),
                "closed".to_owned(),
            ],
            transitions: vec![
                ContractTransition {
                    id: "shell.open".to_owned(),
                    from: "ready".to_owned(),
                    to: "running".to_owned(),
                    role: "controller".to_owned(),
                    request: "Open".to_owned(),
                    effect: None,
                },
                ContractTransition {
                    id: "shell.execute".to_owned(),
                    from: "running".to_owned(),
                    to: "running".to_owned(),
                    role: "executor".to_owned(),
                    request: "Execute".to_owned(),
                    effect: Some("process.exec".to_owned()),
                },
                ContractTransition {
                    id: "shell.close".to_owned(),
                    from: "running".to_owned(),
                    to: "closed".to_owned(),
                    role: "controller".to_owned(),
                    request: "Close".to_owned(),
                    effect: None,
                },
            ],
        }
    }

    pub fn validate(&self) -> Result<(), CompositionError> {
        crate::validate_token("contract identifier", &self.identifier)?;
        crate::validate_token("contract version", &self.version)?;
        if self.roles.is_empty() || self.states.is_empty() || self.transitions.is_empty() {
            return Err(CompositionError::Invalid(
                "contract needs roles, states, and transitions".to_owned(),
            ));
        }
        unique_tokens("contract role", self.roles.iter().map(|role| &role.id))?;
        unique_tokens("contract state", self.states.iter())?;
        unique_tokens(
            "contract transition",
            self.transitions.iter().map(|transition| &transition.id),
        )?;
        for role in &self.roles {
            unique_tokens("contract capability", role.capabilities.iter())?;
        }
        for transition in &self.transitions {
            crate::validate_token("contract transition", &transition.id)?;
            crate::validate_token("contract transition source", &transition.from)?;
            crate::validate_token("contract transition target", &transition.to)?;
            crate::validate_token("contract transition role", &transition.role)?;
            crate::validate_token("contract request", &transition.request)?;
            if !self.states.iter().any(|state| state == &transition.from)
                || !self.states.iter().any(|state| state == &transition.to)
            {
                return Err(CompositionError::Invalid(format!(
                    "contract transition {} references an unknown state",
                    transition.id
                )));
            }
            let role = self
                .roles
                .iter()
                .find(|role| role.id == transition.role)
                .ok_or_else(|| {
                    CompositionError::Invalid(format!(
                        "contract transition {} references an unknown role",
                        transition.id
                    ))
                })?;
            if let Some(effect) = &transition.effect {
                crate::validate_token("contract effect", effect)?;
                if !role
                    .capabilities
                    .iter()
                    .any(|capability| capability == effect)
                {
                    return Err(CompositionError::Invalid(format!(
                        "contract role {} does not declare effect {}",
                        role.id, effect
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn canonical_bytes(&self) -> Result<Vec<u8>, CompositionError> {
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    pub fn digest(&self) -> Result<[u8; 32], CompositionError> {
        self.validate()?;
        let digest = Sha256::digest(self.canonical_bytes()?);
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(&digest);
        Ok(bytes)
    }

    pub fn digest_hex(&self) -> Result<String, CompositionError> {
        Ok(self
            .digest()?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect())
    }
}

fn unique_tokens<'a>(
    name: &str,
    values: impl IntoIterator<Item = &'a String>,
) -> Result<(), CompositionError> {
    let mut seen: Vec<&String> = Vec::new();
    for value in values {
        crate::validate_token(name, value)?;
        if seen
            .iter()
            .any(|existing| existing.as_str() == value.as_str())
        {
            return Err(CompositionError::Invalid(format!(
                "duplicate {name}: {value}"
            )));
        }
        seen.push(value);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_shell_is_canonical_and_declares_its_effect() {
        let contract = ContractManifest::remote_shell();
        assert_eq!(contract.identifier, "portal.remote-shell");
        assert!(contract.validate().is_ok());
        assert_eq!(contract.roles[1].capabilities, ["process.exec"]);
        assert_eq!(contract.digest_hex().unwrap().len(), 64);
    }

    #[test]
    fn undeclared_effect_is_rejected() {
        let mut contract = ContractManifest::remote_shell();
        contract.transitions[1].effect = Some("process.spawn".to_owned());
        assert!(contract.validate().is_err());
    }
}
