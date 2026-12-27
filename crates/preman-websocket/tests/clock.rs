//! What ends a session by time, on tokio's paused clock: the server is a task on the same runtime,
//! at the other end of a pipe, so no test sleeps.

use std::time::Duration;

use preman_http::invoke::Upgraded;
use preman_websocket::content::Payload;
use preman_websocket::session::{EndedBy, Event, Limits, Session};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
use tokio::time::{Instant, sleep};

const IDLE: Duration = Duration::from_secs(2);
const TOTAL: Duration = Duration::from_secs(30);
const CLOSE_WAIT: Duration = Duration::from_secs(1);
const LIMITS: Limits = Limits {
    messages: None,
    idle: Some(IDLE),
    total: Some(TOTAL),
    payload: 1024,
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
    session.send(Payload::Text("x".repeat(PIPE * 4)));
    session.send(Payload::Text("second".to_owned()));
    let started = Instant::now();

    // Silence is for a server that was asked: it does not run while a message is on its way.
    assert_eq!(finish(&mut session).await, (0, EndedBy::Time));
    assert_eq!(session.unsent(), 2);
    assert_took(started, TOTAL + CLOSE_WAIT);
}
