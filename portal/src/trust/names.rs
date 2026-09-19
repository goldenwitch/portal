use std::{fmt, net::IpAddr, str::FromStr};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CanonicalName(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanonicalNameError {
    Empty,
    TooLong,
    NonAscii,
    Uppercase,
    Wildcard,
    IpLiteral,
    EmptyLabel,
    LabelTooLong,
    InvalidCharacter,
    LeadingHyphen,
    TrailingHyphen,
    FinalLabelMustContainLetter,
}

impl fmt::Display for CanonicalNameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Empty => "canonical name is empty",
            Self::TooLong => "canonical name exceeds 253 bytes",
            Self::NonAscii => "canonical name must be ASCII",
            Self::Uppercase => "canonical name must be lowercase",
            Self::Wildcard => "wildcard names are not canonical",
            Self::IpLiteral => "IP literals are not canonical names",
            Self::EmptyLabel => "canonical name contains an empty label",
            Self::LabelTooLong => "canonical name label exceeds 63 bytes",
            Self::InvalidCharacter => "canonical name contains an invalid character",
            Self::LeadingHyphen => "canonical name label starts with a hyphen",
            Self::TrailingHyphen => "canonical name label ends with a hyphen",
            Self::FinalLabelMustContainLetter => "canonical name final label must contain a letter",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for CanonicalNameError {}

impl CanonicalName {
    pub fn parse(value: &str) -> Result<Self, CanonicalNameError> {
        if value.is_empty() {
            return Err(CanonicalNameError::Empty);
        }
        // authentication.md §Provisioned profile defines the 1..=253-byte name and 1..=63-byte label limits.
        if value.len() > 253 {
            return Err(CanonicalNameError::TooLong);
        }
        if IpAddr::from_str(value).is_ok() {
            return Err(CanonicalNameError::IpLiteral);
        }

        let bytes = value.as_bytes();
        if bytes.iter().any(|byte| !byte.is_ascii()) {
            return Err(CanonicalNameError::NonAscii);
        }
        if bytes.iter().any(|byte| byte.is_ascii_uppercase()) {
            return Err(CanonicalNameError::Uppercase);
        }
        if bytes.contains(&b'*') {
            return Err(CanonicalNameError::Wildcard);
        }

        let mut labels = value.split('.').peekable();
        while let Some(label) = labels.next() {
            if label.is_empty() {
                return Err(CanonicalNameError::EmptyLabel);
            }
            if label.len() > 63 {
                return Err(CanonicalNameError::LabelTooLong);
            }
            let label_bytes = label.as_bytes();
            if label_bytes[0] == b'-' {
                return Err(CanonicalNameError::LeadingHyphen);
            }
            if label_bytes[label_bytes.len() - 1] == b'-' {
                return Err(CanonicalNameError::TrailingHyphen);
            }
            if label_bytes
                .iter()
                .any(|byte| !(byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-'))
            {
                return Err(CanonicalNameError::InvalidCharacter);
            }
            if labels.peek().is_none() && !label_bytes.iter().any(|byte| byte.is_ascii_lowercase())
            {
                return Err(CanonicalNameError::FinalLabelMustContainLetter);
            }
        }

        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Debug for CanonicalName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("CanonicalName")
            .field(&self.0)
            .finish()
    }
}

impl fmt::Display for CanonicalName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl TryFrom<&str> for CanonicalName {
    type Error = CanonicalNameError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl TryFrom<String> for CanonicalName {
    type Error = CanonicalNameError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_canonical_dns_names() {
        for name in ["endpoint.test", "a1.b-2.example", "z.example"] {
            assert!(CanonicalName::parse(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn rejects_noncanonical_name_forms() {
        for name in [
            "Endpoint.test",
            "endpoint.test.",
            "*.endpoint.test",
            "127.0.0.1",
            "2001:db8::1",
            "-endpoint.test",
            "endpoint-.test",
            "endpoint.123",
        ] {
            assert!(CanonicalName::parse(name).is_err(), "{name}");
        }

        let too_long = format!("{}ab", "a.".repeat(126));
        assert_eq!(too_long.len(), 254);
        assert_eq!(
            CanonicalName::parse(&too_long),
            Err(CanonicalNameError::TooLong)
        );

        let long_label = format!("{}.test", "a".repeat(64));
        assert_eq!(
            CanonicalName::parse(&long_label),
            Err(CanonicalNameError::LabelTooLong)
        );
    }
}
