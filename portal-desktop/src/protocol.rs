use portal::{ProtocolHint, ProtocolHintError, ProtocolProfile};
use prost::Message;

pub const BOOT_IMAGE_ACTION_ID: &str = "portal.write-boot-image";
pub const BOOT_IMAGE_PATH: &str = "/portal.v1.Portal/BootImage";
pub const INVENTORY_ACTION_ID: &str = "portal.inventory-targets";
pub const INVENTORY_PATH: &str = "/portal.v1.Portal/InventoryTargets";
pub const PREPARE_BOOT_IMAGE_ACTION_ID: &str = "portal.prepare-boot-image";
pub const PREPARE_BOOT_IMAGE_PATH: &str = "/portal.v1.Portal/PrepareBootImage";
pub const PARTITION_TARGET_ACTION_ID: &str = "portal.partition-target";
pub const PARTITION_TARGET_PATH: &str = "/portal.v1.Portal/PartitionTarget";
pub const INSTALL_PARTITION_ACTION_ID: &str = "portal.install-partition";
pub const INSTALL_PARTITION_PATH: &str = "/portal.v1.Portal/InstallPartition";
pub const REBOOT_ACTION_ID: &str = "portal.reboot";
pub const REBOOT_PATH: &str = "/portal.v1.Portal/Reboot";
pub const COMPLETE_ACTION_ID: &str = "portal.complete-void-first-boot";
pub const COMPLETE_PATH: &str = "/portal.v1.Portal/CompleteVoidFirstBoot";
pub const EVIDENCE_ACTION_ID: &str = "portal.collect-evidence";
pub const EVIDENCE_PATH: &str = "/portal.v1.Portal/Evidence";
pub const FRAME_ACTION_ID: &str = "portal.capture-frame";
pub const FRAME_PATH: &str = "/portal.v1.Portal/Frame";
pub const BOOT_IMAGE_PLAN_HEADER: &str = "portal-boot-image-plan";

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

#[derive(Clone, PartialEq, Message)]
pub struct TargetPartitionResponse {
    #[prost(string, tag = "1")]
    status: String,
    #[prost(string, tag = "2")]
    layout: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartitionImageInstruction {
    partition: String,
    parent: String,
    image_bytes: u64,
    image_sha256: String,
}

impl PartitionImageInstruction {
    pub fn new(
        partition: impl Into<String>,
        parent: impl Into<String>,
        image_bytes: u64,
        image_sha256: impl Into<String>,
    ) -> Result<Self, &'static str> {
        let partition = partition.into();
        let parent = parent.into();
        let image_sha256 = image_sha256.into().to_ascii_lowercase();
        for path in [&partition, &parent] {
            let name = path
                .strip_prefix("/dev/")
                .ok_or("device path must start with /dev/")?;
            if name.is_empty()
                || name.contains('/')
                || !name.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
                })
            {
                return Err("invalid device path");
            }
        }
        if image_bytes == 0 {
            return Err("partition image is empty");
        }
        if image_sha256.len() != 64
            || !image_sha256
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        {
            return Err("partition image digest is invalid");
        }
        Ok(Self {
            partition,
            parent,
            image_bytes,
            image_sha256,
        })
    }

    pub fn partition(&self) -> &str {
        &self.partition
    }

    pub fn parent(&self) -> &str {
        &self.parent
    }

    pub const fn image_bytes(&self) -> u64 {
        self.image_bytes
    }

    pub fn image_sha256(&self) -> &str {
        &self.image_sha256
    }
}

impl TargetPartitionResponse {
    pub fn partitioned() -> Self {
        Self {
            status: "partitioned".to_owned(),
            layout: "portal-gpt-layout-v1".to_owned(),
        }
    }

    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn layout(&self) -> &str {
        &self.layout
    }

    pub fn encode_grpc_frame(&self) -> Vec<u8> {
        encode_grpc_frame(self)
    }

    pub fn decode_grpc_frame(frame: &[u8]) -> Result<Self, PingError> {
        decode_grpc_frame(frame)
    }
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
pub struct BootImagePlanResponse {
    #[prost(string, tag = "1")]
    plan_id: String,
    #[prost(string, tag = "2")]
    target: String,
    #[prost(uint64, tag = "3")]
    image_bytes: u64,
    #[prost(string, tag = "4")]
    image_sha256: String,
}

impl BootImagePlanResponse {
    pub fn new(
        plan_id: impl Into<String>,
        target: impl Into<String>,
        image_bytes: u64,
        image_sha256: impl Into<String>,
    ) -> Self {
        Self {
            plan_id: plan_id.into(),
            target: target.into(),
            image_bytes,
            image_sha256: image_sha256.into(),
        }
    }

    pub fn plan_id(&self) -> &str {
        &self.plan_id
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
pub struct CompletionResponse {
    #[prost(string, tag = "1")]
    status: String,
}

impl CompletionResponse {
    pub fn completed() -> Self {
        Self {
            status: "completed".to_owned(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_profile_owns_message_framing_and_hint() {
        let profile = AdminProfile::new().unwrap();
        let request = PingRequest::new("hello");
        let decoded = PingRequest::decode_grpc_frame(&request.encode_grpc_frame()).unwrap();

        assert_eq!(decoded.message(), "hello");
        assert_eq!(profile.hint().identifier(), "portal.admin");
        assert_eq!(profile.hint().version(), "1");
        assert_eq!(profile.hint().encoding(), "grpc");
    }

    #[test]
    fn boot_image_instruction_validates_target_and_digest() {
        let instruction = BootImageInstruction::new(
            "/dev/nvme0n1",
            1024,
            "40FF378E6CBC74680B30EB0AF0003AF0ABC750B2589F18D4733F9F30BCC79D5B",
        )
        .unwrap();

        assert_eq!(instruction.target(), "/dev/nvme0n1");
        assert_eq!(instruction.image_bytes(), 1024);
        assert_eq!(
            instruction.image_sha256(),
            "40ff378e6cbc74680b30eb0af0003af0abc750b2589f18d4733f9f30bcc79d5b"
        );
        assert_eq!(
            BootImageInstruction::new("/dev/disk/by-id/target", 1024, "00"),
            Err(BootImageInstructionError::InvalidTarget)
        );
    }

    #[test]
    fn target_identity_requires_model_serial_and_capacity() {
        let identity =
            TargetIdentity::new("CT2000E100SSD8", "2533EAEDED10", 2_000_398_934_016).unwrap();
        assert_eq!(identity.model(), "CT2000E100SSD8");
        assert_eq!(identity.serial(), "2533EAEDED10");
        assert_eq!(identity.size_bytes(), 2_000_398_934_016);
        assert!(TargetIdentity::new("", "serial", 1).is_err());
        assert!(TargetIdentity::new("model", "", 1).is_err());
        assert!(TargetIdentity::new("model", "serial", 0).is_err());
    }

    #[test]
    fn partition_image_instruction_validates_paths_size_and_digest() {
        let instruction =
            PartitionImageInstruction::new("/dev/nvme0n1p1", "/dev/nvme0n1", 1024, "a".repeat(64))
                .unwrap();
        assert_eq!(instruction.partition(), "/dev/nvme0n1p1");
        assert_eq!(instruction.parent(), "/dev/nvme0n1");
        assert!(PartitionImageInstruction::new(
            "/dev/nvme0n1p1/bad",
            "/dev/nvme0n1",
            1024,
            "a".repeat(64),
        )
        .is_err());
    }

    #[test]
    fn evidence_response_round_trips_structured_entries() {
        let mut response = EvidenceResponse::new("linux-rescue");
        response.add(EvidenceEntry::new(
            "graphics.drm",
            "card0,status=connected",
            "ok",
        ));
        let decoded = EvidenceResponse::decode_grpc_frame(&response.encode_grpc_frame()).unwrap();

        assert_eq!(decoded.platform(), "linux-rescue");
        assert_eq!(decoded.schema(), "portal.evidence.v1");
        assert_eq!(decoded.entries().len(), 1);
        assert_eq!(decoded.entries()[0].key(), "graphics.drm");
        assert_eq!(decoded.entries()[0].status(), "ok");
    }

    #[test]
    fn target_inventory_round_trips_device_safety_fields() {
        let response = TargetInventoryResponse::new(
            "sysfs",
            true,
            vec![TargetDevice::new(
                "/dev/nvme0n1",
                "Example Disk",
                "serial-1",
                1024,
                false,
                false,
                false,
                true,
                true,
                "eligible",
            )],
        );
        let decoded =
            TargetInventoryResponse::decode_grpc_frame(&response.encode_grpc_frame()).unwrap();

        assert_eq!(decoded.source(), "sysfs");
        assert!(decoded.complete());
        assert_eq!(decoded.devices().len(), 1);
        assert_eq!(decoded.devices()[0].path(), "/dev/nvme0n1");
        assert!(decoded.devices()[0].eligible());
    }

    #[test]
    fn boot_plan_and_reboot_responses_round_trip() {
        let plan = BootImagePlanResponse::new("plan-1", "/dev/sda", 42, "a".repeat(64));
        let decoded = BootImagePlanResponse::decode_grpc_frame(&plan.encode_grpc_frame()).unwrap();
        assert_eq!(decoded.plan_id(), "plan-1");
        assert_eq!(decoded.target(), "/dev/sda");
        assert_eq!(decoded.image_bytes(), 42);

        let reboot = RebootResponse::scheduled();
        let decoded = RebootResponse::decode_grpc_frame(&reboot.encode_grpc_frame()).unwrap();
        assert_eq!(decoded.status(), "scheduled");

        let completion = CompletionResponse::completed();
        let decoded =
            CompletionResponse::decode_grpc_frame(&completion.encode_grpc_frame()).unwrap();
        assert_eq!(decoded.status(), "completed");
    }

    #[test]
    fn frame_response_round_trips_ppm_metadata() {
        let response = FrameResponse::ok(2, 1, b"P6\n2 1\n255\n\0\0\0\xff\xff\xff".to_vec());
        let decoded = FrameResponse::decode_grpc_frame(&response.encode_grpc_frame()).unwrap();

        assert_eq!(decoded.status(), "ok");
        assert_eq!(decoded.format(), "image/x-portable-pixmap");
        assert_eq!((decoded.width(), decoded.height()), (2, 1));
        assert_eq!(decoded.image(), response.image());
    }
}
