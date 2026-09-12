#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Operator,
    Endpoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    role: Role,
}

impl Config {
    pub const fn operator() -> Self {
        Self {
            role: Role::Operator,
        }
    }

    pub const fn endpoint() -> Self {
        Self {
            role: Role::Endpoint,
        }
    }

    pub const fn role(self) -> Role {
        self.role
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Portal {
    config: Config,
}

impl Portal {
    pub const fn new(config: Config) -> Self {
        Self { config }
    }

    pub const fn phase(self) -> Phase {
        Phase::Ready
    }

    pub const fn role(self) -> Role {
        self.config.role()
    }
}
