//! What ends a session by time, on tokio's paused clock: the server is a task on the same runtime,
//! at the other end of a pipe, so no test sleeps.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use preman_http::invoke::Upgraded;
use preman_websocket::content::Payload;
use preman_websocket::session::{End, EndedBy, Event, Limits, Session, max_payload_bytes};
use tokio::io::{
    AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf, duplex,
};
use tokio::time::{Instant, sleep, timeout};

const IDLE: Duration = Duration::from_secs(2);
const TOTAL: Duration = Duration::from_secs(30);
const CLOSE_WAIT: Duration = Duration::from_secs(1);
const LIMITS: Limits = Limits {
    messages: None,
    idle: Some(IDLE),
    total: Some(TOTAL),
    payload: 1024,
    outgoing: PIPE * 4,
};
/// Smaller than the message a test wants stuck.
const PIPE: usize = 1024;
const TEXT_FRAME: [u8; 4] = [0x81, 2, b'h', b'i'];
const PING_FRAME: [u8; 2] = [0x89, 0];
const CLOSE_FRAME: [u8; 4] = [0x88, 2, 0x03, 0xe8];

async fn open(limits: Limits) -> (Session, DuplexStream) {
    let (ours, theirs) = duplex(PIPE);
    let connection = Upgraded {
        io: Box::new(ours),
        leftover: Vec::new(),
    };
    (Session::open(connection, limits, None).await, theirs)
}

/// Writes each frame after its pause, then answers the client's close.
fn speak(mut server: DuplexStream, frames: Vec<(Duration, &'static [u8])>) {
    tokio::spawn(async move {
        for (pause, frame) in frames {
            sleep(pause).await;
            server.write_all(frame).await.expect("the client is there");
        }
        let mut read = [0; 64];
        while read[0] != CLOSE_FRAME[0] {
            if server.read(&mut read).await.is_ok_and(|read| read == 0) {
                return;
            }
        }
        let _ = server.write_all(&CLOSE_FRAME).await;
    });
}

async fn finish(session: &mut Session) -> (usize, EndedBy) {
    let mut received = 0;
    loop {
        match session.next().await.expect("an end comes") {
            Event::Sent => {}
            Event::Received(_) => received += 1,
            Event::Ended(end) => return (received, end.by),
        }
    }
}

fn seconds(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// Within the timer's own step of a few milliseconds.
fn assert_took(started: Instant, expected: Duration) {
    let took = started.elapsed();
    assert!(
        took >= expected && took < expected + Duration::from_millis(50),
        "took {took:?}, expected {expected:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn given_silence_when_reading_then_it_ends_after_the_last_message_and_not_the_last_ping() {
    let (mut session, server) = open(LIMITS).await;
    speak(
        server,
        vec![
            (Duration::from_millis(1500), &TEXT_FRAME),
            (Duration::from_millis(1500), &TEXT_FRAME),
            (Duration::from_millis(1500), &PING_FRAME),
        ],
    );
    let started = Instant::now();

    assert_eq!(finish(&mut session).await, (2, EndedBy::Idle));
    assert_took(started, seconds(5));
}

#[tokio::test(start_paused = true)]
async fn given_a_server_that_never_stops_when_the_total_time_is_up_then_the_session_ends() {
    let (mut session, server) = open(LIMITS).await;
    let every_second = (seconds(1), TEXT_FRAME.as_slice());
    tokio::spawn(async move {
        let mut server = server;
        loop {
            sleep(every_second.0).await;
            if server.write_all(every_second.1).await.is_err() {
                return;
            }
        }
    });
    let started = Instant::now();

    let (received, by) = finish(&mut session).await;

    assert_eq!(by, EndedBy::Time);
    assert!((29..=30).contains(&received), "{received}");
    // It never answers the close either.
    assert_took(started, TOTAL + CLOSE_WAIT);
}

#[tokio::test(start_paused = true)]
async fn given_a_slow_script_between_two_messages_when_reading_then_its_time_is_not_silence() {
    let (mut session, server) = open(LIMITS).await;
    speak(
        server,
        vec![(Duration::ZERO, &TEXT_FRAME), (seconds(11), &TEXT_FRAME)],
    );

    assert!(matches!(session.next().await, Some(Event::Received(_))));
    sleep(seconds(10)).await;

    assert_eq!(finish(&mut session).await, (1, EndedBy::Idle));
}

#[tokio::test(start_paused = true)]
async fn given_a_server_that_never_answers_the_close_when_ending_then_preman_waits_a_second() {
    let (mut session, _server) = open(LIMITS).await;
    let started = Instant::now();

    assert_eq!(finish(&mut session).await, (0, EndedBy::Idle));
    assert_took(started, IDLE + CLOSE_WAIT);
}

#[tokio::test(start_paused = true)]
async fn given_a_server_that_does_not_read_when_the_time_is_up_then_the_message_counts_as_unsent() {
    let (mut session, _server) = open(LIMITS).await;
    for text in ["x".repeat(PIPE * 4), "second".to_owned()] {
        session.send(Payload::Text(text)).expect("it fits");
    }
    let started = Instant::now();

    // Silence is for a server that was asked: it does not run while a message is on its way.
    assert_eq!(finish(&mut session).await, (0, EndedBy::Time));
    assert_eq!(session.unsent(), 2);
    assert_took(started, TOTAL + CLOSE_WAIT);
}

#[tokio::test(start_paused = true)]
async fn given_a_dropped_future_when_waiting_again_then_the_silence_is_counted_from_its_start() {
    let (mut session, _server) = open(LIMITS).await;
    let started = Instant::now();

    // What a window does: it waits for the next message and for a click at once.
    let mut dropped = 0;
    let event = loop {
        match timeout(Duration::from_millis(300), session.next()).await {
            Ok(event) => break event,
            Err(_) => dropped += 1,
        }
        assert!(dropped < 20, "the silence never ends");
    };

    assert!(matches!(
        event,
        Some(Event::Ended(End {
            by: EndedBy::Idle,
            ..
        }))
    ));
    assert!(dropped > 0);
    assert_took(started, IDLE + CLOSE_WAIT);
}

#[tokio::test(start_paused = true)]
async fn given_a_server_that_never_reads_its_pongs_when_it_pings_then_they_take_bounded_memory() {
    const PINGS: usize = 60_000;
    const PONG_SIZE: usize = 2 + 4 + 125;
    let (mut session, mut server) = open(LIMITS).await;
    let answers = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&answers);
    tokio::spawn(async move {
        let ping = [vec![0x89, 125], vec![b'p'; 125]].concat();
        for _ in 0..PINGS {
            server.write_all(&ping).await.expect("the client is there");
        }
        let mut read = vec![0; PIPE];
        while let Ok(size @ 1..) = server.read(&mut read).await {
            counted.fetch_add(size, Ordering::Relaxed);
        }
    });

    assert_eq!(finish(&mut session).await, (0, EndedBy::Idle));
    drop(session);
    tokio::task::yield_now().await;

    let answers = answers.load(Ordering::Relaxed);
    assert!(answers > PONG_SIZE, "{answers}");
    assert!(answers < 2 * 1024 * 1024, "{answers} bytes were kept");
}

#[tokio::test(start_paused = true)]
async fn given_the_largest_message_when_the_pongs_fill_the_buffer_then_it_still_goes_out() {
    let largest = 3 * 1024 * 1024;
    let limits = Limits {
        outgoing: largest,
        ..LIMITS
    };
    let (mut session, mut server) = open(limits).await;
    let ping = [vec![0x89, 125], vec![b'p'; 125]].concat();
    tokio::spawn(async move {
        for _ in 0..60_000 {
            server.write_all(&ping).await.expect("the client is there");
        }
        let mut read = vec![0; PIPE];
        while let Ok(1..) = server.read(&mut read).await {}
    });
    let _ = timeout(seconds(1), session.next()).await;

    session
        .send(Payload::Binary(vec![0; largest]))
        .expect("it fits");
    let over = session
        .send(Payload::Binary(vec![0; largest + 1]))
        .expect_err("it does not fit");

    assert_eq!(
        over.message,
        "a message of 3145729 bytes is over this connection's limit of 3145728"
    );
    assert_eq!(session.next().await, Some(Event::Sent));
    assert_eq!(session.unsent(), 0);
}

/// A connection the server left: what it said is there to read, and no write works.
struct Left(&'static [u8]);

impl AsyncRead for Left {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_read(cx, buffer)
    }
}

impl AsyncWrite for Left {
    fn poll_write(self: Pin<&mut Self>, _: &mut Context<'_>, _: &[u8]) -> Poll<io::Result<usize>> {
        Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()))
    }
}

async fn left(said: &'static [u8]) -> Session {
    let connection = Upgraded {
        io: Box::new(Left(said)),
        leftover: Vec::new(),
    };
    Session::open(connection, LIMITS, None).await
}

#[tokio::test(start_paused = true)]
async fn given_a_ping_before_the_close_when_no_answer_goes_out_then_the_close_is_still_reported() {
    // A ping, "hi", a ping, and a close with 1008 "no".
    let mut session = left(&[
        0x89, 0, 0x81, 2, b'h', b'i', 0x89, 0, 0x88, 4, 0x03, 0xf0, b'n', b'o',
    ])
    .await;

    assert_eq!(
        session.next().await,
        Some(Event::Received(Payload::Text("hi".to_owned())))
    );
    assert_eq!(
        session.next().await,
        Some(Event::Ended(End {
            by: EndedBy::Server,
            code: 1008,
            reason: "no".to_owned(),
            fault: None,
        }))
    );
}

#[tokio::test(start_paused = true)]
async fn given_a_write_that_fails_when_the_server_said_no_close_then_the_end_says_why() {
    let mut session = left(&TEXT_FRAME).await;
    session
        .send(Payload::Text("lost".to_owned()))
        .expect("it fits");

    assert_eq!(
        session.next().await,
        Some(Event::Received(Payload::Text("hi".to_owned())))
    );
    let Some(Event::Ended(end)) = session.next().await else {
        panic!("it goes on");
    };
    assert_eq!((end.by, end.code), (EndedBy::Server, 1006));
    assert_eq!(
        end.fault.as_deref(),
        Some("the connection ended without a close frame: broken pipe")
    );
    assert_eq!(session.unsent(), 1);
}

#[tokio::test(start_paused = true)]
async fn given_bytes_after_a_code_tungstenite_refuses_when_read_then_the_end_says_it_is_unsure() {
    // 1014, then a byte that hides where the frame ended.
    let mut session = left(&[0x88, 2, 0x03, 0xf6, 0]).await;

    let Some(Event::Ended(end)) = session.next().await else {
        panic!("it goes on");
    };
    assert_eq!((end.by, end.code), (EndedBy::Server, 1002));
    assert!(
        end.fault
            .is_some_and(|fault| fault.contains("a code preman cannot report"))
    );
}

#[test]
fn given_max_payload_when_read_then_it_is_megabytes_with_a_default_and_a_most_for_zero() {
    const MEGABYTE: usize = 1024 * 1024;
    assert_eq!(max_payload_bytes(None), 10 * MEGABYTE);
    assert_eq!(max_payload_bytes(Some(0)), 256 * MEGABYTE);
    assert_eq!(max_payload_bytes(Some(300)), 300 * MEGABYTE);
    assert_eq!(max_payload_bytes(Some(usize::MAX)), usize::MAX);
}

#[tokio::test(start_paused = true)]
async fn given_a_person_who_disconnects_when_the_server_reads_then_what_is_queued_goes_first() {
    /// A client's frames carry a mask of four bytes.
    const LAST: usize = 2 + 4 + 4;
    const CLOSE: usize = 2 + 4 + 2;
    let (mut session, mut server) = open(LIMITS).await;
    tokio::spawn(async move {
        let mut read = [0; LAST + CLOSE];
        server.read_exact(&mut read).await.expect("both come");
        assert_eq!((read[0], read[LAST]), (TEXT_FRAME[0], CLOSE_FRAME[0]));
        let _ = server.write_all(&CLOSE_FRAME).await;
    });
    session
        .send(Payload::Text("last".to_owned()))
        .expect("it fits");
    session.finish();
    let started = Instant::now();

    assert_eq!(finish(&mut session).await, (0, EndedBy::User));
    assert_eq!(session.unsent(), 0);
    assert_took(started, Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn given_a_server_that_reads_nothing_when_a_person_disconnects_then_it_ends_and_counts_the_rest()
 {
    let (mut session, _server) = open(LIMITS).await;
    session
        .send(Payload::Text("x".repeat(PIPE * 2)))
        .expect("it fits");
    session
        .send(Payload::Text("last".to_owned()))
        .expect("it fits");
    session.finish();
    let started = Instant::now();

    assert_eq!(finish(&mut session).await, (0, EndedBy::User));
    assert_eq!(session.unsent(), 2);
    assert_took(started, CLOSE_WAIT * 2);
}
