// SPDX-License-Identifier: BUSL-1.1
//! Typed handlers and the peer they answer, over a portal's stream.

use std::{
    collections::HashMap,
    future::Future,
    io,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{Notify, mpsc, oneshot, watch},
};

use crate::{
    Bridge, ContractError, Error, Message,
    contract::{Behavior, Contract, FRAME_OVERHEAD, MessageType},
    types::{Type, Value},
};

const NOTIFY: u8 = 0;
const REQUEST: u8 = 1;
const RESPONSE: u8 = 2;
const UNHANDLED: u8 = 3;

/// Frames waiting for the stream; past it, sending waits.
const OUTGOING: usize = 64;

/// A stream a contract runs over.
pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static {
    /// Both directions ended cleanly.
    fn finish(&mut self) {}
    /// The contract broke, or the stream failed: give it up.
    fn abandon(&mut self) {}
}

impl Stream for portal::Portal {
    fn finish(&mut self) {
        self.close();
    }

    fn abandon(&mut self) {
        self.abort();
    }
}

impl Stream for tokio::io::DuplexStream {}

type Boxed<T> = Pin<Box<dyn Future<Output = T> + Send>>;
type NotifyHandler = Arc<dyn Fn(Value) -> Boxed<()> + Send + Sync>;
/// A request's handler: the encoded response, or `None` when it does not fit its type.
type RequestHandler = Arc<dyn Fn(Value) -> Boxed<Option<Vec<u8>>> + Send + Sync>;

/// The handlers one side registers, before it runs them over a stream.
pub struct Handlers {
    contract: Arc<Contract>,
    notify: HashMap<u16, NotifyHandler>,
    request: HashMap<u16, RequestHandler>,
}

impl Contract {
    /// No handlers yet: a side that registers none still sends.
    pub fn handlers(self) -> Handlers {
        Handlers {
            contract: Arc::new(self),
            notify: HashMap::new(),
            request: HashMap::new(),
        }
    }
}

impl Handlers {
    /// Handles every `M` the peer notifies, one after another in the order they arrive.
    pub fn on_notify<M, F, Fut>(&mut self, handler: F) -> Result<&mut Self, ContractError>
    where
        M: Message + Send + 'static,
        F: Fn(M) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let message = bound::<M>(&self.contract, Behavior::Notify)?;
        let tag = message.tag;
        self.notify.insert(
            tag,
            Arc::new(move |value| match M::from_value(value) {
                Some(message) => Box::pin(handler(message)),
                None => Box::pin(async {}),
            }),
        );
        Ok(self)
    }

    /// Answers every `Req` the peer requests with the `Resp` that `handler` makes. Requests
    /// are handled concurrently.
    pub fn on_request<Req, Resp, F, Fut>(&mut self, handler: F) -> Result<&mut Self, ContractError>
    where
        Req: Message + Send + 'static,
        Resp: Bridge + Send + 'static,
        F: Fn(Req) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Resp> + Send + 'static,
    {
        let message = bound::<Req>(&self.contract, Behavior::Request)?;
        let response = message.response.clone().expect("a request has a response");
        if !Resp::fits(&response) {
            return Err(ContractError::Mismatch(format!(
                "the response type does not fit {}'s response",
                Req::NAME
            )));
        }
        let handler = Arc::new(handler);
        self.request.insert(
            message.tag,
            Arc::new(move |value| {
                let (handler, response) = (handler.clone(), response.clone());
                Box::pin(async move {
                    let reply = handler(Req::from_value(value)?).await;
                    let mut bytes = Vec::new();
                    response.encode(&reply.to_value(), &mut bytes).ok()?;
                    Some(bytes)
                })
            }),
        );
        Ok(self)
    }

    /// Runs the handlers over `stream`, and returns the peer to send to. It must be called from
    /// within a tokio runtime.
    pub fn run(self, stream: impl Stream) -> Peer {
        let (outgoing, frames) = mpsc::channel(OUTGOING);
        let (closing, closed) = watch::channel(false);
        let (ended_sender, ended) = watch::channel(None);
        let (notified, mut notifications) = mpsc::channel::<Boxed<()>>(OUTGOING);
        tokio::spawn(async move {
            while let Some(handled) = notifications.recv().await {
                handled.await;
            }
        });
        let shared = Arc::new(Shared {
            pending: Mutex::new(Pending::default()),
            inflight: AtomicUsize::new(0),
            idle: Notify::new(),
        });
        tokio::spawn(drive(
            stream,
            Driver {
                contract: self.contract.clone(),
                notify: self.notify,
                request: self.request,
                shared: shared.clone(),
                outgoing: outgoing.clone(),
                notified,
            },
            frames,
            closed,
            ended_sender,
        ));
        Peer {
            contract: self.contract,
            outgoing,
            closing,
            ended,
            shared,
            next_id: AtomicU64::new(1),
        }
    }
}

/// The message `M` names, if it has `behavior` and `M` fits its body.
fn bound<M: Message>(
    contract: &Contract,
    behavior: Behavior,
) -> Result<&MessageType, ContractError> {
    let mismatch = |detail: String| ContractError::Mismatch(detail);
    let message = contract
        .message(M::NAME)
        .ok_or_else(|| mismatch(format!("the contract declares no message {}", M::NAME)))?;
    if message.behavior != behavior {
        return Err(mismatch(format!(
            "{} is a {:?}, not a {behavior:?}",
            M::NAME,
            message.behavior
        )));
    }
    if !M::fits(&message.body) {
        return Err(mismatch(format!(
            "the Rust type does not fit {}'s type",
            M::NAME
        )));
    }
    Ok(message)
}

#[derive(Default)]
struct Pending {
    /// Each open request's tag and the sender its answer goes to.
    open: HashMap<u64, (u16, oneshot::Sender<Answer>)>,
    /// The peer can no longer answer: its stream ended or the pipe broke.
    ended: bool,
}

struct Shared {
    pending: Mutex<Pending>,
    /// Requests being handled, whose responses are still to be queued.
    inflight: AtomicUsize,
    /// Told when `inflight` falls to zero.
    idle: Notify,
}

impl Shared {
    /// No open request can be answered from now.
    fn end(&self) {
        let mut pending = self.pending.lock().expect("pending lock");
        pending.ended = true;
        pending.open.clear();
    }
}

enum Answer {
    Response(Value),
    Unhandled,
}

/// The other side of a contract: what this side sends to.
pub struct Peer {
    contract: Arc<Contract>,
    outgoing: mpsc::Sender<Vec<u8>>,
    closing: watch::Sender<bool>,
    ended: watch::Receiver<Option<Result<(), Error>>>,
    shared: Arc<Shared>,
    next_id: AtomicU64,
}

impl Peer {
    pub fn contract(&self) -> &Contract {
        &self.contract
    }

    /// Notifies the peer of `message`.
    pub async fn notify<M: Message>(&self, message: &M) -> Result<(), Error> {
        let declared = self.declared::<M>(Behavior::Notify)?;
        let frame = frame(NOTIFY, declared.tag, 0, &declared.body, &message.to_value())?;
        self.send(frame).await
    }

    /// Requests `request` of the peer, and waits for its response.
    pub async fn request<Req: Message, Resp: Bridge>(&self, request: &Req) -> Result<Resp, Error> {
        let declared = self.declared::<Req>(Behavior::Request)?;
        let response = declared
            .response
            .as_ref()
            .expect("a request has a response");
        if !Resp::fits(response) {
            return Err(Error::Mismatch(format!(
                "the response type does not fit {}'s response",
                Req::NAME
            )));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = frame(
            REQUEST,
            declared.tag,
            id,
            &declared.body,
            &request.to_value(),
        )?;
        let (answer, answered) = oneshot::channel();
        {
            let mut pending = self.shared.pending.lock().expect("pending lock");
            if pending.ended {
                return Err(Error::Closed);
            }
            pending.open.insert(id, (declared.tag, answer));
        }
        if let Err(error) = self.send(frame).await {
            self.shared
                .pending
                .lock()
                .expect("pending lock")
                .open
                .remove(&id);
            return Err(error);
        }
        match answered.await.map_err(|_| Error::Closed)? {
            Answer::Response(value) => Resp::from_value(value)
                .ok_or_else(|| Error::Broken("a response decoded to another shape".into())),
            Answer::Unhandled => Err(Error::Unhandled),
        }
    }

    /// Ends this side's stream once every frame already sent, and every response being made,
    /// has been written. The peer's messages are still read and handled until its stream ends.
    pub fn close(&self) {
        self.closing.send_replace(true);
    }

    /// How the pipe ended: cleanly, once both sides closed, or with the error that broke it.
    pub async fn finished(&self) -> Result<(), Error> {
        let mut ended = self.ended.clone();
        let ended = ended.wait_for(Option::is_some).await;
        match ended {
            Ok(ended) => ended.clone().expect("waited for an outcome"),
            Err(_) => Err(Error::Closed),
        }
    }

    fn declared<M: Message>(&self, behavior: Behavior) -> Result<&MessageType, Error> {
        bound::<M>(&self.contract, behavior).map_err(|error| match error {
            ContractError::Mismatch(detail) => Error::Mismatch(detail),
            other => Error::Mismatch(other.to_string()),
        })
    }

    async fn send(&self, frame: Vec<u8>) -> Result<(), Error> {
        if *self.closing.borrow() {
            return Err(Error::Closed);
        }
        self.outgoing.send(frame).await.map_err(|_| Error::Closed)
    }
}

impl Drop for Peer {
    /// Dropping the peer closes this side, as `close` does.
    fn drop(&mut self) {
        self.close();
    }
}

/// A frame of `kind`, carrying `value` encoded as `ty`.
fn frame(kind: u8, tag: u16, id: u64, ty: &Type, value: &Value) -> Result<Vec<u8>, Error> {
    let mut body = vec![kind];
    body.extend_from_slice(&tag.to_be_bytes());
    body.extend_from_slice(&id.to_be_bytes());
    ty.encode(value, &mut body).map_err(Error::Codec)?;
    Ok(framed(body))
}

fn framed(body: Vec<u8>) -> Vec<u8> {
    let length = u32::try_from(body.len()).expect("a frame fits max_message_bytes");
    [&length.to_be_bytes()[..], &body].concat()
}

/// What the task that runs a contract holds.
struct Driver {
    contract: Arc<Contract>,
    notify: HashMap<u16, NotifyHandler>,
    request: HashMap<u16, RequestHandler>,
    shared: Arc<Shared>,
    outgoing: mpsc::Sender<Vec<u8>>,
    /// Notify handlers' work, run one after another by their own task, so a handler that
    /// awaits the peer never holds back the frames it waits for.
    notified: mpsc::Sender<Boxed<()>>,
}

async fn drive(
    mut stream: impl Stream,
    driver: Driver,
    frames: mpsc::Receiver<Vec<u8>>,
    closed: watch::Receiver<bool>,
    ended: watch::Sender<Option<Result<(), Error>>>,
) {
    let shared = driver.shared.clone();
    let preamble = *driver.contract.preamble();
    let outcome = {
        let (reader, writer) = tokio::io::split(&mut stream);
        let reading = read_frames(reader, driver);
        let writing = write_frames(writer, preamble, frames, closed, shared.clone());
        tokio::try_join!(reading, writing).map(|_| ())
    };
    match outcome {
        Ok(()) => stream.finish(),
        Err(_) => stream.abandon(),
    }
    shared.end();
    ended.send_replace(Some(outcome));
}

/// Writes the preamble, then each frame, until this side closes and nothing more is due.
async fn write_frames(
    mut writer: impl AsyncWrite + Unpin,
    preamble: [u8; 32],
    mut frames: mpsc::Receiver<Vec<u8>>,
    mut closed: watch::Receiver<bool>,
    shared: Arc<Shared>,
) -> Result<(), Error> {
    writer.write_all(&preamble).await.map_err(io_error)?;
    loop {
        let closing = *closed.borrow_and_update();
        if closing && shared.inflight.load(Ordering::SeqCst) == 0 && frames.is_empty() {
            break;
        }
        tokio::select! {
            biased;
            frame = frames.recv() => match frame {
                Some(frame) => writer.write_all(&frame).await.map_err(io_error)?,
                None => break,
            },
            _ = closed.changed(), if !closing => {}
            () = shared.idle.notified(), if closing => {}
        }
    }
    writer.shutdown().await.map_err(io_error)
}

/// Reads the peer's preamble, then each of its frames, until its stream ends.
async fn read_frames(mut reader: impl AsyncRead + Unpin, driver: Driver) -> Result<(), Error> {
    let mut preamble = [0; 32];
    reader
        .read_exact(&mut preamble)
        .await
        .map_err(|_| Error::Broken("the peer's stream ended before its preamble".into()))?;
    if &preamble != driver.contract.preamble() {
        return Err(Error::Broken("the peer speaks another contract".into()));
    }
    let max_body = u64::from(driver.contract.group.max_message_bytes) - 4;
    loop {
        let Some(length) = read_length(&mut reader).await? else {
            // The peer will send no response from now.
            driver.shared.end();
            return Ok(());
        };
        if u64::from(length) > max_body || u64::from(length) < FRAME_OVERHEAD - 4 {
            return Err(Error::Broken(format!("a frame of {length} bytes")));
        }
        let mut body = vec![0; length as usize];
        reader.read_exact(&mut body).await.map_err(io_error)?;
        driver.on_frame(&body).await?;
    }
}

/// The next frame's length, or `None` if the stream ends before it.
async fn read_length(reader: &mut (impl AsyncRead + Unpin)) -> Result<Option<u32>, Error> {
    let mut length = [0; 4];
    if reader.read(&mut length[..1]).await.map_err(io_error)? == 0 {
        return Ok(None);
    }
    reader
        .read_exact(&mut length[1..])
        .await
        .map_err(io_error)?;
    Ok(Some(u32::from_be_bytes(length)))
}

impl Driver {
    async fn on_frame(&self, body: &[u8]) -> Result<(), Error> {
        let broken = |detail: &str| Error::Broken(detail.to_owned());
        let kind = body[0];
        let tag = u16::from_be_bytes([body[1], body[2]]);
        let id = u64::from_be_bytes(body[3..11].try_into().expect("8 bytes"));
        let value = &body[11..];
        match kind {
            NOTIFY | REQUEST => {
                let message = self
                    .contract
                    .message_by_tag(tag)
                    .ok_or_else(|| broken("a frame of no message"))?;
                let decoded = message
                    .body
                    .decode(value)
                    .map_err(|_| broken("a value outside its type"))?;
                if kind == NOTIFY {
                    if message.behavior != Behavior::Notify || id != 0 {
                        return Err(broken("a notify outside its behavior"));
                    }
                    if let Some(handler) = self.notify.get(&tag) {
                        let _ = self.notified.send(handler(decoded)).await;
                    }
                    return Ok(());
                }
                if message.behavior != Behavior::Request || id == 0 {
                    return Err(broken("a request outside its behavior"));
                }
                let Some(handler) = self.request.get(&tag).cloned() else {
                    let _ = self.outgoing.send(framed(answer(UNHANDLED, tag, id))).await;
                    return Ok(());
                };
                let inflight = Inflight::new(self.shared.clone());
                let outgoing = self.outgoing.clone();
                tokio::spawn(async move {
                    // A response that does not fit its type, such as text past its bound, is
                    // answered as unhandled.
                    let frame = match handler(decoded).await {
                        Some(response) => [answer(RESPONSE, tag, id), response].concat(),
                        None => answer(UNHANDLED, tag, id),
                    };
                    let _ = outgoing.send(framed(frame)).await;
                    drop(inflight);
                });
                Ok(())
            }
            RESPONSE | UNHANDLED => {
                let open = self
                    .shared
                    .pending
                    .lock()
                    .expect("pending lock")
                    .open
                    .remove(&id);
                let Some((asked, answer)) = open.filter(|(asked, _)| *asked == tag) else {
                    return Err(broken("an answer to no open request"));
                };
                let reply = if kind == UNHANDLED {
                    if !value.is_empty() {
                        return Err(broken("an unhandled answer with a value"));
                    }
                    Answer::Unhandled
                } else {
                    let message = self
                        .contract
                        .message_by_tag(asked)
                        .expect("a request asked");
                    let response = message.response.as_ref().expect("a request has a response");
                    Answer::Response(
                        response
                            .decode(value)
                            .map_err(|_| broken("a response outside its type"))?,
                    )
                };
                // The asker may have stopped waiting.
                let _ = answer.send(reply);
                Ok(())
            }
            _ => Err(broken("a frame of an unknown kind")),
        }
    }
}

/// One request being handled, counted until it drops, even if its handler panics.
struct Inflight(Arc<Shared>);

impl Inflight {
    fn new(shared: Arc<Shared>) -> Self {
        shared.inflight.fetch_add(1, Ordering::SeqCst);
        Self(shared)
    }
}

impl Drop for Inflight {
    fn drop(&mut self) {
        if self.0.inflight.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.idle.notify_one();
        }
    }
}

/// An answer's body before its value.
fn answer(kind: u8, tag: u16, id: u64) -> Vec<u8> {
    let mut body = vec![kind];
    body.extend_from_slice(&tag.to_be_bytes());
    body.extend_from_slice(&id.to_be_bytes());
    body
}

fn io_error(error: io::Error) -> Error {
    Error::Io(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};

    use super::*;
    use crate::{CommunityContract, GroupContract, bridge};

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
body = { string = 64 }

[[messages]]
name = "echo"
tag = 3
behavior = "request"
request = { string = 8 }
response = { string = 8 }
"#;

    bridge! {
        #[message = "sum"]
        #[derive(Debug, Clone, PartialEq)]
        struct Sum {
            a: u64,
            b: u64,
        }
    }

    bridge! {
        #[message = "log"]
        #[derive(Debug, Clone, PartialEq)]
        struct Log {
            line: String,
        }
    }

    #[derive(Debug, Clone, PartialEq)]
    struct Line(String);

    impl Bridge for Line {
        fn fits(ty: &Type) -> bool {
            String::fits(ty)
        }

        fn to_value(&self) -> Value {
            self.0.to_value()
        }

        fn from_value(value: Value) -> Option<Self> {
            String::from_value(value).map(Self)
        }
    }

    impl Message for Line {
        const NAME: &'static str = "log";
    }

    #[derive(Debug, Clone, PartialEq)]
    struct Echo(String);

    impl Bridge for Echo {
        fn fits(ty: &Type) -> bool {
            String::fits(ty)
        }

        fn to_value(&self) -> Value {
            self.0.to_value()
        }

        fn from_value(value: Value) -> Option<Self> {
            String::from_value(value).map(Self)
        }
    }

    impl Message for Echo {
        const NAME: &'static str = "echo";
    }

    fn contract(preamble: u8) -> Contract {
        let group = GroupContract::parse(GROUP.as_bytes()).unwrap();
        Contract::new(CommunityContract::default(), group, [preamble; 32]).unwrap()
    }

    async fn within<T>(future: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(10), future)
            .await
            .expect("within the test's time")
    }

    #[tokio::test]
    async fn requests_and_notifies_flow_both_ways_and_close_cleanly() {
        let (left, right) = duplex(1024);
        let (lines, mut seen) = mpsc::unbounded_channel();
        let mut serving = contract(1).handlers();
        serving
            .on_request(|sum: Sum| async move { sum.a + sum.b })
            .unwrap()
            .on_notify(move |line: Line| {
                let lines = lines.clone();
                async move {
                    // Later lines wait for earlier ones however long these take.
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    lines.send(line.0).unwrap();
                }
            })
            .unwrap();
        let server = serving.run(left);
        let mut asking = contract(1).handlers();
        asking
            .on_request(|echo: Echo| async move { Echo(echo.0.to_uppercase()) })
            .unwrap();
        let client = asking.run(right);

        let (first, second) = tokio::join!(
            client.request::<Sum, u64>(&Sum { a: 2, b: 40 }),
            client.request::<Sum, u64>(&Sum { a: 1, b: 1 }),
        );
        assert_eq!((first, second), (Ok(42), Ok(2)));
        // Echo has no handler on the server; the client handles it.
        assert_eq!(
            client.request::<Echo, Echo>(&Echo("hi".into())).await,
            Err(Error::Unhandled)
        );
        assert_eq!(
            server.request::<Echo, Echo>(&Echo("hi".into())).await,
            Ok(Echo("HI".into()))
        );
        for line in ["one", "two", "three"] {
            client.notify(&Line(line.into())).await.unwrap();
        }
        for line in ["one", "two", "three"] {
            assert_eq!(within(seen.recv()).await.as_deref(), Some(line));
        }

        client.close();
        assert_eq!(
            client.notify(&Line("late".into())).await,
            Err(Error::Closed)
        );
        server.close();
        assert_eq!(within(client.finished()).await, Ok(()));
        assert_eq!(within(server.finished()).await, Ok(()));
    }

    #[tokio::test]
    async fn rust_types_that_do_not_fit_are_refused_before_any_byte_moves() {
        let mut handlers = contract(1).handlers();
        assert!(matches!(
            handlers.on_notify(|_: Sum| async {}),
            Err(ContractError::Mismatch(detail)) if detail.contains("sum is a Request")
        ));
        assert!(matches!(
            handlers.on_request(|_: Sum| async { String::new() }),
            Err(ContractError::Mismatch(detail)) if detail.contains("response")
        ));
        // Log names the contract's log, but its shape is a struct, and log's is text.
        assert!(matches!(
            handlers.on_notify(|_: Log| async {}),
            Err(ContractError::Mismatch(detail)) if detail.contains("does not fit log")
        ));

        let (left, _right) = duplex(64);
        let peer = handlers.run(left);
        assert!(matches!(
            peer.notify(&Log { line: "x".into() }).await,
            Err(Error::Mismatch(_))
        ));
        assert!(matches!(
            peer.request::<Sum, String>(&Sum { a: 1, b: 2 }).await,
            Err(Error::Mismatch(_))
        ));
        // A value past its bound does not encode.
        assert_eq!(
            peer.request::<Echo, Echo>(&Echo("too long!".into())).await,
            Err(Error::Codec(crate::CodecError::TooLong))
        );
    }

    #[tokio::test]
    async fn a_response_past_its_bound_is_answered_as_unhandled() {
        let (left, right) = duplex(1024);
        let mut serving = contract(1).handlers();
        serving
            .on_request(|_: Echo| async { Echo("far too long".into()) })
            .unwrap();
        let _server = serving.run(left);
        let client = contract(1).handlers().run(right);
        assert_eq!(
            within(client.request::<Echo, Echo>(&Echo("hi".into()))).await,
            Err(Error::Unhandled)
        );
    }

    #[tokio::test]
    async fn a_peer_speaking_another_contract_breaks_the_pipe() {
        let (left, right) = duplex(1024);
        let one = contract(1).handlers().run(left);
        let other = contract(2).handlers().run(right);
        assert!(matches!(
            within(one.finished()).await,
            Err(Error::Broken(_))
        ));
        assert!(matches!(
            within(other.finished()).await,
            Err(Error::Broken(_))
        ));
        assert_eq!(
            one.request::<Sum, u64>(&Sum { a: 1, b: 2 }).await,
            Err(Error::Closed)
        );
    }

    /// A peer by hand: it writes `contract(1)`'s preamble, then `bytes`.
    async fn raw_peer(bytes: Vec<u8>) -> (Peer, DuplexStream) {
        let (left, mut right) = duplex(8192);
        let peer = contract(1).handlers().run(left);
        right.write_all(&[1; 32]).await.unwrap();
        right.write_all(&bytes).await.unwrap();
        (peer, right)
    }

    #[tokio::test]
    async fn frames_outside_the_contract_break_the_pipe() {
        let sum = |a: u64| {
            let mut value = Vec::new();
            a.to_be_bytes()
                .iter()
                .chain(&2u64.to_be_bytes())
                .for_each(|byte| value.push(*byte));
            value
        };
        let body = |kind: u8, tag: u16, id: u64, value: &[u8]| {
            framed([&answer(kind, tag, id)[..], value].concat())
        };
        for (name, bytes) in [
            ("unknown kind", body(9, 1, 1, &sum(1))),
            ("unknown tag", body(REQUEST, 9, 1, &sum(1))),
            ("request as notify", body(NOTIFY, 1, 0, &sum(1))),
            ("notify with an id", body(NOTIFY, 2, 5, &[0, 0, 0, 1, b'x'])),
            ("request without an id", body(REQUEST, 1, 0, &sum(1))),
            (
                "trailing value bytes",
                body(REQUEST, 1, 1, &[&sum(1)[..], &[0]].concat()),
            ),
            (
                "answer to nothing",
                body(RESPONSE, 1, 7, &5u64.to_be_bytes()),
            ),
            ("too short", framed(vec![REQUEST, 0, 1])),
            ("too long", 5000u32.to_be_bytes().to_vec()),
        ] {
            let (peer, _raw) = raw_peer(bytes).await;
            assert!(
                matches!(within(peer.finished()).await, Err(Error::Broken(_))),
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn a_request_is_answered_by_frame_and_the_peers_end_fails_what_is_open() {
        let (peer, mut raw) = raw_peer(Vec::new()).await;
        let mut preamble = [0; 32];
        raw.read_exact(&mut preamble).await.unwrap();
        assert_eq!(preamble, [1; 32]);

        let asked = tokio::spawn(async move {
            let answered = peer.request::<Sum, u64>(&Sum { a: 3, b: 4 }).await;
            (peer, answered)
        });
        let mut length = [0; 4];
        raw.read_exact(&mut length).await.unwrap();
        let mut body = vec![0; u32::from_be_bytes(length) as usize];
        raw.read_exact(&mut body).await.unwrap();
        assert_eq!(&body[..11], &answer(REQUEST, 1, 1)[..]);
        assert_eq!(
            &body[11..],
            &[&3u64.to_be_bytes()[..], &4u64.to_be_bytes()].concat()[..]
        );
        // The peer ends its stream without answering.
        raw.shutdown().await.unwrap();
        let (peer, answered) = within(asked).await.unwrap();
        assert_eq!(answered, Err(Error::Closed));
        assert_eq!(
            peer.request::<Sum, u64>(&Sum { a: 1, b: 1 }).await,
            Err(Error::Closed)
        );
    }
}
