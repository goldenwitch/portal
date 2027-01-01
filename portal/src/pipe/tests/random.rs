// SPDX-License-Identifier: BUSL-1.1
//! Two pipes joined by tunnels, on which random things happen: streams are opened, written, read,
//! ended, reset and dropped, frames travel on any tunnel in any order between requests, and tunnels
//! come and go. Whatever waits goes on only when its waker says so, so one that isn't woken shows
//! as a session that doesn't end.

use std::pin::Pin;

use super::*;

const STREAM_TOTAL: u64 = 30;

type Waiting<T> = Pin<Box<dyn Future<Output = T>>>;

struct Random(u64);

impl Random {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn below(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % most
    }

    fn one_in(&mut self, of: usize) -> bool {
        self.below(of) == 0
    }

    /// Every index where `all` are to be gone through, and some otherwise.
    fn some(&mut self, all: bool, of: usize) -> Vec<usize> {
        match of {
            _ if all => (0..of).collect(),
            0 => Vec::new(),
            _ => (0..2).map(|_| self.below(of)).collect(),
        }
    }
}

/// What was told that it can go on, as it was at first.
struct Told(Arc<Flag>);

struct Flag(AtomicBool);

impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Told {
    fn new() -> Self {
        Self(Arc::new(Flag(AtomicBool::new(true))))
    }

    /// Polls once if it was told since the last time.
    fn poll<T>(&self, poll: impl FnOnce(&mut Context<'_>) -> Poll<T>) -> Option<T> {
        if !self.0.0.swap(false, Ordering::Relaxed) {
            return None;
        }
        match poll(&mut Context::from_waker(&Waker::from(self.0.clone()))) {
            Poll::Ready(value) => {
                self.0.0.store(true, Ordering::Relaxed);
                Some(value)
            }
            Poll::Pending => None,
        }
    }
}

/// A future that its waker alone has polled again.
struct Task<T>(Waiting<T>, Told);

impl<T> Task<T> {
    fn new(future: impl Future<Output = T> + 'static) -> Self {
        Self(Box::pin(future), Told::new())
    }

    fn poll(&mut self) -> Option<T> {
        self.1.poll(|context| self.0.as_mut().poll(context))
    }
}

/// A stream as its application has it.
struct Held {
    id: StreamId,
    /// `None` once it was dropped.
    stream: Option<PortalStream>,
    reader: Told,
    writer: Told,
    done: Task<Ending>,
    ending: Option<Ending>,
    wrote: Vec<u8>,
    read: Vec<u8>,
    read_all: bool,
    ended: bool,
    failed: bool,
}

impl Held {
    fn new(stream: PortalStream) -> Self {
        Self {
            id: stream.id(),
            done: Task::new(stream.done()),
            stream: Some(stream),
            reader: Told::new(),
            writer: Told::new(),
            ending: None,
            wrote: Vec::new(),
            read: Vec::new(),
            read_all: false,
            ended: false,
            failed: false,
        }
    }

    /// Does what can be done, or, unless `all` comes to its end, some of it. Whether it did any.
    fn go(&mut self, random: &mut Random, all: bool) -> bool {
        let mut did = false;
        if self.ending.is_none() {
            self.ending = self.done.poll();
            did |= self.ending.is_some();
        }
        if !all && random.one_in(60) {
            self.stream = None;
        }
        let Some(stream) = &mut self.stream else {
            return did;
        };
        if !all && random.one_in(60) {
            stream.reset(9);
            self.failed = true;
        }
        let mut stream = Pin::new(stream);
        if !self.read_all && !self.failed && (all || random.one_in(2)) {
            let mut room = [0; 13];
            let mut out = tokio::io::ReadBuf::new(&mut room);
            let read = |context: &mut Context<'_>| stream.as_mut().poll_read(context, &mut out);
            if let Some(read) = self.reader.poll(read) {
                did = true;
                self.failed = read.is_err();
                self.read_all = read.is_ok() && out.filled().is_empty();
                self.read.extend_from_slice(out.filled());
            }
        }
        if !self.ended && !self.failed {
            if all || random.one_in(20) {
                did = true;
                let end = |context: &mut Context<'_>| stream.as_mut().poll_shutdown(context);
                self.ended = matches!(Told::new().poll(end), Some(Ok(())));
                self.failed = !self.ended;
            } else {
                let from = self.wrote.len();
                let bytes: Vec<u8> = (0..=random.below(30)).map(|n| (from + n) as u8).collect();
                let write = |context: &mut Context<'_>| stream.as_mut().poll_write(context, &bytes);
                match self.writer.poll(write) {
                    Some(Ok(wrote)) => self.wrote.extend_from_slice(&bytes[..wrote]),
                    Some(Err(_)) => self.failed = true,
                    None => {}
                }
            }
        }
        if all && (self.failed || (self.read_all && self.ended)) {
            self.stream = None;
            did = true;
        }
        did
    }
}

/// One side: its pipe, whose task runs when it is told, and its application.
struct Side {
    pipe: Pipe,
    notified: Task<()>,
    opening: Option<Task<io::Result<PortalStream>>>,
    accepting: Option<Task<Option<PortalStream>>>,
    held: Vec<Held>,
}

impl Side {
    fn new(limits: Session) -> Self {
        let state = Arc::new(Cell::new(PortalState::default(), None));
        let streams = Streams::new(limits);
        let notified = Self::notified(&streams);
        let pipe = Pipe::new(
            key(),
            Zeroizing::new(GROUP_KEY),
            (Adverts::default(), Keys::group()),
            Lifecycle::from_ordered([0; 5]),
            (state, streams),
        );
        Self {
            pipe,
            notified,
            opening: None,
            accepting: None,
            held: Vec::new(),
        }
    }

    fn notified(streams: &Arc<Streams>) -> Task<()> {
        let streams = streams.clone();
        Task::new(async move { streams.notify.notified().await })
    }

    fn event(&mut self, event: Event) {
        self.pipe.on_event(event);
        self.pipe.pump();
    }

    /// Runs the pipe if it was told to, and opens and takes streams.
    fn go(&mut self, all: bool) -> bool {
        let streams = self.pipe.streams.clone();
        let mut did = false;
        if self.notified.poll().is_some() {
            did = true;
            self.notified = Self::notified(&streams);
            self.pipe.pump();
        }
        let (closed, opened) = {
            let book = streams.lock();
            (book.closed(), book.opened)
        };
        if self.opening.is_none() && !all && !closed && opened < STREAM_TOTAL {
            let streams = streams.clone();
            self.opening = Some(Task::new(async move { streams.open().await }));
        }
        if self.accepting.is_none() && !closed {
            self.accepting = Some(Task::new(async move { streams.accept().await }));
        }
        if let Some(opened) = self.opening.as_mut().and_then(Task::poll) {
            did = true;
            self.opening = None;
            self.held.extend(opened.ok().map(Held::new));
        }
        if let Some(accepted) = self.accepting.as_mut().and_then(Task::poll) {
            did |= accepted.is_some();
            self.accepting = None;
            self.held.extend(accepted.map(Held::new));
        }
        did
    }
}

/// A stream's request on a tunnel.
struct Asked {
    wire: Wire,
    /// Where the pitcher's frames go, until it has heard of the request.
    out: Option<mpsc::UnboundedSender<Frame>>,
    to_pitcher: mpsc::UnboundedReceiver<Frame>,
    to_catcher: mpsc::UnboundedReceiver<Frame>,
}

struct Joined {
    id: u64,
    pitcher: usize,
    /// What each side sent on its control body.
    control: [mpsc::UnboundedReceiver<Frame>; 2],
    opens: mpsc::UnboundedReceiver<Opening>,
    requests: Vec<Asked>,
    cut: bool,
    /// Whether each side has noticed that it is cut.
    down: [bool; 2],
}

impl Joined {
    fn new(id: u64, pitcher: usize, sides: &mut [Side; 2]) -> Self {
        let far = later(Instant::now(), Duration::from_secs(3_600));
        let (opens, opening) = mpsc::unbounded_channel();
        let control = [0, 1].map(|side| {
            let (out, control) = mpsc::unbounded_channel();
            let pitched = side == pitcher;
            let opens = (!pitched).then(|| opens.clone());
            let link = Link::new(pins(id), pitched, far, out, opens);
            link.send(hello(&sides[side].pipe.key, id));
            sides[side].pipe.links.insert(id, link);
            control
        });
        Self {
            id,
            pitcher,
            control,
            opens: opening,
            requests: Vec::new(),
            cut: false,
            down: [false; 2],
        }
    }

    fn give(&self, side: usize, event: Event, sides: &mut [Side; 2]) {
        if !self.down[side] {
            sides[side].event(event);
            let kept = sides[side].pipe.links.contains_key(&self.id);
            assert!(kept, "a tunnel between honest sides was closed");
        }
    }

    /// Carries some of what was sent, one frame of a body at a time.
    fn carry(&mut self, random: &mut Random, all: bool, sides: &mut [Side; 2]) -> bool {
        let mut did = false;
        for side in [0, 1] {
            if (all || random.one_in(2))
                && let Ok(frame) = self.control[1 - side].try_recv()
            {
                did = true;
                self.give(side, Event::Frame(self.id, None, frame), sides);
            }
        }
        while let Ok((wire, to_pitcher)) = self.opens.try_recv() {
            did = true;
            let (out, to_catcher) = mpsc::unbounded_channel();
            self.requests.push(Asked {
                wire,
                out: Some(out),
                to_pitcher,
                to_catcher,
            });
        }
        for which in random.some(all, self.requests.len()) {
            let request = &mut self.requests[which];
            let wire = request.wire;
            if let Some(out) = request.out.take() {
                did = true;
                self.give(self.pitcher, Event::Request(self.id, wire, out), sides);
                continue;
            }
            let mut frames = Vec::new();
            if all || random.one_in(2) {
                let frame = request.to_pitcher.try_recv();
                frames.extend(frame.map(|frame| (self.pitcher, frame)));
            }
            if all || random.one_in(2) {
                let frame = request.to_catcher.try_recv();
                frames.extend(frame.map(|frame| (1 - self.pitcher, frame)));
            }
            for (side, frame) in frames {
                did = true;
                self.give(side, Event::Frame(self.id, Some(wire), frame), sides);
            }
        }
        did
    }

    fn notice(&mut self, side: usize, sides: &mut [Side; 2]) -> bool {
        let news = self.cut && !std::mem::replace(&mut self.down[side], self.cut);
        if news {
            sides[side].event(Event::Down(self.id));
        }
        news
    }
}

/// Random things happen, and then everything that can goes on until nothing does.
fn session(seed: u64) {
    let mut random = Random::new(seed);
    let limits = Session {
        stream_limit: 1 + random.below(4) as u64,
        stream_total: STREAM_TOTAL,
        stream_window_bytes: 8 + random.below(60) as u64,
        session_window_bytes: 80,
    };
    let mut sides = [Side::new(limits), Side::new(limits)];
    let mut tunnels: Vec<Joined> = Vec::new();
    let steps = 100 + random.below(900);
    let (mut step, mut idle) = (0, 0);
    while idle < 30 {
        step += 1;
        assert!(step < steps + 5_000, "it goes on without end");
        let all = step > steps;
        let mut did = false;
        let whole = tunnels.iter().filter(|tunnel| !tunnel.cut).count();
        if whole == 0 || (!all && whole < 3 && random.one_in(100)) {
            did = true;
            let pitcher = random.below(2);
            tunnels.push(Joined::new(tunnels.len() as u64, pitcher, &mut sides));
        }
        if !all && random.one_in(120) {
            let which = random.below(tunnels.len());
            tunnels[which].cut = true;
        }
        for which in random.some(all, tunnels.len()) {
            let tunnel = &mut tunnels[which];
            for side in random.some(all, 2) {
                did |= tunnel.notice(side, &mut sides);
            }
            // Some of what was on its way still arrives.
            if !tunnel.cut || random.one_in(3) {
                did |= tunnel.carry(&mut random, all, &mut sides);
            }
        }
        for side in random.some(all, 2) {
            let side = &mut sides[side];
            did |= side.go(all);
            for which in random.some(all, side.held.len()) {
                did |= side.held[which].go(&mut random, all);
            }
            let closes = if all { idle > 2 } else { random.one_in(1_500) };
            if closes && !side.pipe.streams.lock().closed() {
                did = true;
                side.pipe.streams.close();
            }
        }
        idle = if all && !did { idle + 1 } else { 0 };
    }
    for (side, other) in [(0, 1), (1, 0)] {
        let (side, other) = (&sides[side], &sides[other]);
        assert!(side.pipe.finished, "it does not finish");
        assert_eq!(side.pipe.streams.lock().waiting(), 0);
        for held in &side.held {
            assert!(held.ending.is_some(), "{:?} is not done", held.id);
            let theirs = |theirs: &&Held| {
                theirs.id.number == held.id.number && theirs.id.opener != held.id.opener
            };
            if let Some(theirs) = other.held.iter().find(theirs) {
                assert!(theirs.wrote.starts_with(&held.read), "{:?}", held.id);
                let whole = held.read_all && !held.failed;
                assert!(!whole || held.read == theirs.wrote, "{:?}", held.id);
            }
        }
    }
}

#[test]
fn whatever_happens_the_session_ends_and_what_was_read_was_written() {
    for seed in 0..40 {
        let run = std::panic::catch_unwind(|| session(seed));
        assert!(run.is_ok(), "seed {seed}");
    }
}
