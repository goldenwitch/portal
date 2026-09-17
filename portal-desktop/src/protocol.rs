use portal::{ProtocolHint, ProtocolHintError, ProtocolProfile};
use prost::Message;

pub const BOOT_IMAGE_ACTION_ID: &str = "portal.write-boot-image";
pub const BOOT_IMAGE_PATH: &str = "/portal.v1.Portal/BootImage";
pub const INVENTORY_ACTION_ID: &str = "portal.inventory-targets";
pub const INVENTORY_PATH: &str = "/portal.v1.Portal/InventoryTargets";
pub const REBOOT_ACTION_ID: &str = "portal.reboot";
pub const REBOOT_PATH: &str = "/portal.v1.Portal/Reboot";
pub const EVIDENCE_ACTION_ID: &str = "portal.collect-evidence";
pub const EVIDENCE_PATH: &str = "/portal.v1.Portal/Evidence";
pub const FRAME_ACTION_ID: &str = "portal.capture-frame";
pub const FRAME_PATH: &str = "/portal.v1.Portal/Frame";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootImageInstructionError {
    EmptyTarget,
    InvalidTarget,
    EmptyImage,
    EmptyDigest,
    InvalidDigest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootImageInstruction {
    target: String,
    image_bytes: u64,
    image_sha256: String,
}

impl BootImageInstruction {
    pub fn new(
        target: impl Into<String>,
        image_bytes: u64,
        image_sha256: impl Into<String>,
    ) -> Result<Self, BootImageInstructionError> {
        let target = target.into();
        let image_sha256 = image_sha256.into().to_ascii_lowercase();
        let target_name = target
            .strip_prefix("/dev/")
            .ok_or(BootImageInstructionError::EmptyTarget)?;
        if target_name.is_empty() {
            return Err(BootImageInstructionError::EmptyTarget);
        }
        if target_name.contains('/') {
            return Err(BootImageInstructionError::InvalidTarget);
        }
        if !target_name.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
        }) {
            return Err(BootImageInstructionError::InvalidTarget);
        }
        if image_bytes == 0 {
            return Err(BootImageInstructionError::EmptyImage);
        }
        if image_sha256.is_empty() {
            return Err(BootImageInstructionError::EmptyDigest);
        }
        if image_sha256.len() != 64
            || !image_sha256
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        {
            return Err(BootImageInstructionError::InvalidDigest);
        }
        Ok(Self {
            target,
            image_bytes,
            image_sha256,
        })
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    pub const fn image_bytes(&self) -> u64 {
        self.image_bytes
    }

    pub fn image_sha256(&self) -> &str {
        &self.image_sha256
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetIdentity {
    model: String,
    serial: String,
    size_bytes: u64,
}

impl TargetIdentity {
    pub fn new(
        model: impl Into<String>,
        serial: impl Into<String>,
        size_bytes: u64,
    ) -> Result<Self, &'static str> {
        let model = model.into();
        let serial = serial.into();
        if model.is_empty() {
            return Err("target model is empty");
        }
        if serial.is_empty() {
            return Err("target serial is empty");
        }
        if size_bytes == 0 {
            return Err("target size is zero");
        }
        Ok(Self {
            model,
            serial,
            size_bytes,
        })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn serial(&self) -> &str {
        &self.serial
    }

    pub const fn size_bytes(&self) -> u64 {
        self.size_bytes
    }
}

#[derive(Clone, PartialEq, Message)]
pub struct TargetDevice {
    #[prost(string, tag = "1")]
    path: String,
    #[prost(string, tag = "2")]
    model: String,
    #[prost(string, tag = "3")]
    serial: String,
    #[prost(uint64, tag = "4")]
    size_bytes: u64,
    #[prost(bool, tag = "5")]
    removable: bool,
    #[prost(bool, tag = "6")]
    mounted: bool,
    #[prost(bool, tag = "7")]
    holders: bool,
    #[prost(bool, tag = "8")]
    whole_disk: bool,
    #[prost(bool, tag = "9")]
    eligible: bool,
    #[prost(string, tag = "10")]
    reason: String,
}

impl TargetDevice {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        path: impl Into<String>,
        model: impl Into<String>,
        serial: impl Into<String>,
        size_bytes: u64,
        removable: bool,
        mounted: bool,
        holders: bool,
        whole_disk: bool,
        eligible: bool,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            model: model.into(),
            serial: serial.into(),
            size_bytes,
            removable,
            mounted,
            holders,
            whole_disk,
            eligible,
            reason: reason.into(),
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn serial(&self) -> &str {
        &self.serial
    }

    pub const fn size_bytes(&self) -> u64 {
        self.size_bytes
    }

    pub const fn removable(&self) -> bool {
        self.removable
    }

    pub const fn mounted(&self) -> bool {
        self.mounted
    }

    pub const fn holders(&self) -> bool {
        self.holders
    }

    pub const fn whole_disk(&self) -> bool {
        self.whole_disk
    }

    pub const fn eligible(&self) -> bool {
        self.eligible
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }
}

#[derive(Clone, PartialEq, Message)]
pub struct TargetInventoryResponse {
    #[prost(string, tag = "1")]
    source: String,
    #[prost(bool, tag = "2")]
    complete: bool,
    #[prost(message, repeated, tag = "3")]
    devices: Vec<TargetDevice>,
}

impl TargetInventoryResponse {
    pub fn new(source: impl Into<String>, complete: bool, devices: Vec<TargetDevice>) -> Self {
        Self {
            source: source.into(),
            complete,
            devices,
        }
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub const fn complete(&self) -> bool {
        self.complete
    }

    pub fn devices(&self) -> &[TargetDevice] {
        &self.devices
    }

    pub fn encode_grpc_frame(&self) -> Vec<u8> {
        encode_grpc_frame(self)
    }

    pub fn decode_grpc_frame(frame: &[u8]) -> Result<Self, PingError> {
        decode_grpc_frame(frame)
    }
}

#[derive(Clone, PartialEq, Message)]
pub struct RebootResponse {
    #[prost(string, tag = "1")]
    status: String,
}

impl RebootResponse {
    pub fn scheduled() -> Self {
        Self {
            status: "scheduled".to_owned(),
        }
    }

    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn encode_grpc_frame(&self) -> Vec<u8> {
        encode_grpc_frame(self)
    }

    pub fn decode_grpc_frame(frame: &[u8]) -> Result<Self, PingError> {
        decode_grpc_frame(frame)
    }
}

#[derive(Clone, PartialEq, Message)]
pub struct EvidenceEntry {
    #[prost(string, tag = "1")]
    key: String,
    #[prost(string, tag = "2")]
    value: String,
    #[prost(string, tag = "3")]
    status: String,
}

impl EvidenceEntry {
    pub fn new(
        key: impl Into<String>,
        value: impl Into<String>,
        status: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
            status: status.into(),
        }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn status(&self) -> &str {
        &self.status
    }
}

#[derive(Clone, PartialEq, Message)]
pub struct EvidenceResponse {
    #[prost(string, tag = "1")]
    platform: String,
    #[prost(string, tag = "2")]
    schema: String,
    #[prost(message, repeated, tag = "3")]
    entries: Vec<EvidenceEntry>,
}

impl EvidenceResponse {
    pub fn new(platform: impl Into<String>) -> Self {
        Self {
            platform: platform.into(),
            schema: "portal.evidence.v1".to_owned(),
            entries: Vec::new(),
        }
    }

    pub fn add(&mut self, entry: EvidenceEntry) {
        self.entries.push(entry);
    }

    pub fn platform(&self) -> &str {
        &self.platform
    }

    pub fn schema(&self) -> &str {
        &self.schema
    }

    pub fn entries(&self) -> &[EvidenceEntry] {
        &self.entries
    }

    pub fn encode_grpc_frame(&self) -> Vec<u8> {
        encode_grpc_frame(self)
    }

    pub fn decode_grpc_frame(frame: &[u8]) -> Result<Self, PingError> {
        decode_grpc_frame(frame)
    }
}

#[derive(Clone, PartialEq, Message)]
pub struct FrameResponse {
    #[prost(string, tag = "1")]
    status: String,
    #[prost(string, tag = "2")]
    format: String,
    #[prost(uint32, tag = "3")]
    width: u32,
    #[prost(uint32, tag = "4")]
    height: u32,
    #[prost(bytes, tag = "5")]
    image: Vec<u8>,
    #[prost(string, tag = "6")]
    message: String,
}

impl FrameResponse {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn ok(width: u32, height: u32, image: Vec<u8>) -> Self {
        Self {
            status: "ok".to_owned(),
            format: "image/x-portable-pixmap".to_owned(),
            width,
            height,
            image,
            message: String::new(),
        }
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self {
            status: "unavailable".to_owned(),
            format: String::new(),
            width: 0,
            height: 0,
            image: Vec::new(),
            message: message.into(),
        }
    }

    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn format(&self) -> &str {
        &self.format
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub fn image(&self) -> &[u8] {
        &self.image
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn encode_grpc_frame(&self) -> Vec<u8> {
        encode_grpc_frame(self)
    }

    pub fn decode_grpc_frame(frame: &[u8]) -> Result<Self, PingError> {
        decode_grpc_frame(frame)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PingError {
    InvalidFrame,
    InvalidMessage,
}

#[derive(Clone, PartialEq, Message)]
pub struct PingRequest {
    #[prost(string, tag = "1")]
    message: String,
}

impl PingRequest {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn encode_grpc_frame(&self) -> Vec<u8> {
        encode_grpc_frame(self)
    }

    pub fn decode_grpc_frame(frame: &[u8]) -> Result<Self, PingError> {
        decode_grpc_frame(frame)
    }
}

#[derive(Clone, PartialEq, Message)]
pub struct PingResponse {
    #[prost(string, tag = "1")]
    message: String,
}

impl PingResponse {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn encode_grpc_frame(&self) -> Vec<u8> {
        encode_grpc_frame(self)
    }

    pub fn decode_grpc_frame(frame: &[u8]) -> Result<Self, PingError> {
        decode_grpc_frame(frame)
    }
}

pub struct AdminProfile {
    hint: ProtocolHint,
}

impl AdminProfile {
    pub fn new() -> Result<Self, ProtocolHintError> {
        Ok(Self {
            hint: ProtocolHint::new("portal.admin", "1", "grpc")?,
        })
    }
}

impl ProtocolProfile for AdminProfile {
    fn hint(&self) -> &ProtocolHint {
        &self.hint
    }
}

fn encode_grpc_frame<M: Message>(message: &M) -> Vec<u8> {
    let encoded = message.encode_to_vec();
    let mut frame = Vec::with_capacity(5 + encoded.len());
    frame.push(0);
    frame.extend_from_slice(&(encoded.len() as u32).to_be_bytes());
    frame.extend_from_slice(&encoded);
    frame
}

fn decode_grpc_frame<M: Message + Default>(frame: &[u8]) -> Result<M, PingError> {
    if frame.len() < 5 || frame[0] != 0 {
        return Err(PingError::InvalidFrame);
    }
    let length = u32::from_be_bytes(
        frame[1..5]
            .try_into()
            .map_err(|_| PingError::InvalidFrame)?,
    ) as usize;
    if frame.len() != length + 5 {
        return Err(PingError::InvalidFrame);
    }
    M::decode(&frame[5..]).map_err(|_| PingError::InvalidMessage)
}
