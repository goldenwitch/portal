use std::convert::TryFrom;

use worker::{
    durable_object, event, js_sys::Uint8Array, Context, DurableObject, Env, Method, Request,
    Response, Result, State,
};

const BOARD_ENDPOINT_COUNT: usize = 16;
const BOARD_SLOT_COUNT: usize = 16;
const MAX_PACKET_BYTES: usize = 256 * 1024;
const BOARD_PATH_PREFIX: &str = "/board/v1/endpoint/";
const REVISION_KEY: &str = "revision";

#[derive(Clone, Copy)]
enum Operation {
    Post,
    Read,
}

fn route(path: &str) -> Option<(usize, Operation)> {
    let suffix = path.strip_prefix(BOARD_PATH_PREFIX)?;
    let (index, operation) = suffix.split_once('/')?;
    let index = index.parse::<usize>().ok()?;
    if index >= BOARD_ENDPOINT_COUNT {
        return None;
    }
    let operation = match operation {
        "post" => Operation::Post,
        "read" => Operation::Read,
        _ => return None,
    };
    Some((index, operation))
}

#[event(fetch)]
async fn fetch(request: Request, env: Env, _ctx: Context) -> Result<Response> {
    let Some((index, _operation)) = route(&request.path()) else {
        return Response::error("Not Found", 404);
    };
    if request.method() != Method::Post {
        return Response::error("Method Not Allowed", 405);
    }

    let namespace = env.durable_object("BOARD_ENDPOINT")?;
    let id = namespace.id_from_name(&format!("board-{index:02}"))?;
    let stub = id.get_stub()?;
    stub.fetch_with_request(request).await
}

#[durable_object]
pub struct BoardEndpoint {
    state: State,
}

impl DurableObject for BoardEndpoint {
    fn new(state: State, _env: Env) -> Self {
        Self { state }
    }

    async fn fetch(&self, mut request: Request) -> Result<Response> {
        if request.method() != Method::Post {
            return Response::error("Method Not Allowed", 405);
        }

        let Some((_index, operation)) = route(&request.path()) else {
            return Response::error("Not Found", 404);
        };
        match operation {
            Operation::Post => self.post(&mut request).await,
            Operation::Read => self.read().await,
        }
    }
}

impl BoardEndpoint {
    async fn post(&self, request: &mut Request) -> Result<Response> {
        let packet = request.bytes().await?;
        if packet.len() > MAX_PACKET_BYTES {
            return Response::error("Packet Too Large", 413);
        }

        let mut random = [0u8; 1];
        getrandom::fill(&mut random).map_err(|_| "randomness unavailable")?;
        let slot = usize::from(random[0]) % BOARD_SLOT_COUNT;
        let storage = self.state.storage();
        let revision = storage
            .get::<u64>(REVISION_KEY)
            .await?
            .unwrap_or(0)
            .saturating_add(1);
        let packet_key = format!("slot:{slot}:packet");
        let revision_key = format!("slot:{slot}:revision");
        let bytes = Uint8Array::new_with_length(
            u32::try_from(packet.len()).map_err(|_| "packet length overflow")?,
        );
        bytes.copy_from(&packet);
        storage.put_raw(&packet_key, bytes).await?;
        storage.put(&revision_key, revision).await?;
        storage.put(REVISION_KEY, revision).await?;
        Response::empty().map(|response| response.with_status(204))
    }

    async fn read(&self) -> Result<Response> {
        let storage = self.state.storage();
        let mut slots = Vec::new();
        for slot in 0..BOARD_SLOT_COUNT {
            let packet_key = format!("slot:{slot}:packet");
            let Some(packet) = storage.get::<Vec<u8>>(&packet_key).await? else {
                continue;
            };
            let revision = storage
                .get::<u64>(&format!("slot:{slot}:revision"))
                .await?
                .unwrap_or(0);
            slots.push((slot, revision, packet));
        }
        if slots.is_empty() {
            return Response::empty().map(|response| response.with_status(204));
        }
        Response::from_bytes(encode_snapshot(&slots))
    }
}

fn encode_snapshot(slots: &[(usize, u64, Vec<u8>)]) -> Vec<u8> {
    let mut snapshot = Vec::new();
    for (slot, revision, packet) in slots {
        let mut record = Vec::new();
        append_varint_field(&mut record, 1, *slot as u64);
        append_varint_field(&mut record, 2, *revision);
        append_bytes_field(&mut record, 3, packet);
        append_bytes_field(&mut snapshot, 1, &record);
    }
    snapshot
}

fn append_varint_field(output: &mut Vec<u8>, field: u64, value: u64) {
    append_varint(output, (field << 3) | 0);
    append_varint(output, value);
}

fn append_bytes_field(output: &mut Vec<u8>, field: u64, value: &[u8]) {
    append_varint(output, (field << 3) | 2);
    append_varint(output, value.len() as u64);
    output.extend_from_slice(value);
}

fn append_varint(output: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        output.push((value as u8) | 0x80);
        value >>= 7;
    }
    output.push(value as u8);
}
