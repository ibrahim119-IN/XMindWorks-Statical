//! Single instance: a double-clicked drawing opens as a tab in the editor that
//! is already running, instead of starting a second one.
//!
//! The election *is* the `bind`. Every GUI launch tries to bind a deterministic
//! per-user loopback port; the OS grants it to exactly one process and releases
//! it on any death, `SIGKILL` included. That deletes the whole staleness
//! category a lock file would carry — no PID to probe for liveness, no PID
//! recycling, no inode to unlink, nothing to reap after a crash.
//!
//! Whoever binds keeps the listener and serves it from an iced subscription.
//! Whoever fails to bind connects, checks it is talking to a matching editor,
//! hands the path over, and exits. Every surprise — no answer, a stranger on
//! the port, a timeout — falls back to booting a normal window, which is the
//! behaviour from before this module existed. The feature can degrade, but it
//! cannot lose the file.
//!
//! This port speaks exactly two ops, `ping` and `open`. The automation server
//! in [`crate::app::automation`] is deliberately unreachable from here: it
//! dispatches arbitrary commands (`run`) and writes arbitrary paths (`save`),
//! and its own `open` replaces the active tab's document in place — which would
//! discard the user's unsaved drawing. We reuse that server's line-delimited
//! JSON framing and nothing else.
//!
//! Upgrade path, if the squatted-port stall or the local-RPC surface ever
//! proves real: an `AF_UNIX` socket under `$XDG_RUNTIME_DIR`. Everything above
//! the transport survives that swap — build one or the other, never both.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use crate::io::line_read::read_line_capped;
use serde_json::{json, Value};

/// Protocol tag. Bump the suffix on any wire-format change so a running older
/// editor is recognised as a stranger and both processes degrade cleanly
/// instead of misreading each other.
const MAGIC: &str = "OpenCADStudio/si/2";

/// Neither end blocks forever. Long enough to cover a busy primary's accept
/// backlog, short enough that a wedged peer costs a visible pause and not a
/// hang.
const IO_TIMEOUT: Duration = Duration::from_secs(2);

/// Longest request line the editor reads from a connection, newline included.
/// Room for a large multi-select (about four thousand paths); longer input is
/// not a handoff and is dropped without being buffered.
const MAX_REQUEST_BYTES: usize = 1024 * 1024;

/// The bound listener, parked between [`claim`] (which runs in `main`, before
/// iced exists) and [`subscribe`] (which runs inside the iced runtime).
/// A static is unavoidable: [`iced::Subscription::run`] takes a plain
/// `fn() -> S`, so the stream builder cannot capture anything.
static LISTENER: Mutex<Option<TcpListener>> = Mutex::new(None);

/// Who we turned out to be.
pub enum Claim {
    /// We own the port. Keep booting; [`subscribe`] will serve it.
    Primary,
    /// Someone else owns it — an editor, or a stranger. Connected stream.
    Existing(TcpStream),
}

/// Use the app bundle path on macOS so its launcher and GUI share a port.
/// Development builds and other platforms remain scoped by executable path.
fn rendezvous_anchor() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    #[cfg(target_os = "macos")]
    {
        // <bundle>.app/Contents/MacOS/<executable> -> .../MacOS -> .../Contents -> <bundle>.app
        if let Some(bundle) = exe
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
        {
            return bundle.to_path_buf();
        }
    }
    exe
}

/// What makes two launches "the same editor, for the same user, right here".
///
/// All three parts are load-bearing:
///   * user — loopback is shared across accounts on one machine, so without it
///     one user's drawing would surface on another user's screen;
///   * session — the same user on two seats (or an SSH-forwarded display) must
///     not have files delivered to the other display;
///   * rendezvous anchor — otherwise `cargo run` silently hands your test file
///     to an installed copy, which makes this feature hostile to maintain.
fn rendezvous_key() -> String {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_default();
    let session = std::env::var("XDG_SESSION_ID")
        .or_else(|_| std::env::var("WAYLAND_DISPLAY"))
        .or_else(|_| std::env::var("DISPLAY"))
        .unwrap_or_default();
    let anchor = rendezvous_anchor().to_string_lossy().into_owned();
    format!("{user}|{session}|{anchor}")
}

/// Deterministic port for this rendezvous key (FNV-1a, folded into a fixed
/// window).
///
/// 29000..31000 sits below every target's ephemeral range (Linux 32768+,
/// Windows/macOS 49152+), so the OS never hands our port to a transient socket
/// while the editor is down. A stranger squatting it is still possible; that
/// costs one [`IO_TIMEOUT`] pause and then a normal boot — a considered trade,
/// not a magic number.
fn port_for_user() -> u16 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in rendezvous_key().bytes().chain(MAGIC.bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    29000 + (h % 2000) as u16
}

fn addr() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port_for_user()))
}

/// Try to become the editor that serves this user's double-clicks.
///
/// Binds loopback only — never `0.0.0.0`, which would raise a firewall prompt
/// on Windows and expose the port to the network.
pub fn claim() -> Claim {
    match TcpListener::bind(addr()) {
        Ok(l) => {
            *LISTENER.lock().unwrap_or_else(|e| e.into_inner()) = Some(l);
            Claim::Primary
        }
        Err(_) => match try_connect_existing() {
            Some(s) => Claim::Existing(s),
            // Bound a moment ago, gone now: the holder exited between our bind
            // and our connect. We hold no listener, so this window cannot serve
            // — the next launch binds properly. Self-healing.
            None => Claim::Primary,
        },
    }
}

/// Reach an editor without claiming its port. Used by the macOS launcher.
pub fn try_connect_existing() -> Option<TcpStream> {
    TcpStream::connect_timeout(&addr(), IO_TIMEOUT).ok()
}

/// Hand `paths` to the editor on the other end. `true` once it has acknowledged.
///
/// Takes the whole selection in one message: `%F` in the desktop entry hands
/// every double-clicked drawing to a single launch, and forwarding them
/// together keeps them one unit rather than a race between connections.
///
/// Pings first and only discloses the paths to a peer that answers with our own
/// [`MAGIC`] and rendezvous key, so a stranger — or a hash collision — learns
/// nothing about what the user is opening.
pub fn handoff(stream: TcpStream, paths: &[PathBuf]) -> bool {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let Ok(write_half) = stream.try_clone() else {
        return false;
    };
    let mut w = write_half;
    let mut r = BufReader::new(stream);

    if writeln!(w, "{}", json!({ "op": "ping" })).is_err() || w.flush().is_err() {
        return false;
    }
    let mut line = String::new();
    if r.read_line(&mut line).is_err() {
        return false;
    }
    let ack: Value = match serde_json::from_str(&line) {
        Ok(v) => v,
        Err(_) => return false,
    };
    if ack["app"].as_str() != Some(MAGIC) || ack["key"].as_str() != Some(rendezvous_key().as_str())
    {
        return false;
    }

    // Absolute, not canonical: the editor's working directory differs from
    // ours, so a relative argument must be resolved here — but `canonicalize`
    // would demand the file exist (we want the editor's own error message, not
    // a silent boot) and on Windows yields a `\\?\` verbatim path that would
    // land verbatim in the recents list.
    let abs: Vec<String> = paths
        .iter()
        .map(|p| {
            std::path::absolute(p)
                .unwrap_or_else(|_| p.clone())
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let req = json!({ "op": "open", "paths": abs });
    if writeln!(w, "{req}").is_err() || w.flush().is_err() {
        return false;
    }
    line.clear();
    if r.read_line(&mut line).is_err() {
        return false;
    }
    let done: Value = match serde_json::from_str(&line) {
        Ok(v) => v,
        Err(_) => return false,
    };
    if done["ok"].as_bool() != Some(true) {
        return false;
    }

    // We are the foreground process — the file manager just launched us — so we
    // hold the right to hand that privilege to the editor, which does not.
    // Without this the drawing opens in a window that stays behind whatever the
    // user was looking at, and the double-click reads as "nothing happened".
    #[cfg(windows)]
    if let Some(pid) = ack["pid"].as_u64() {
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid as u32);
        }
    }
    true
}

/// Serve the claimed port: every accepted `open` yields its path.
///
/// Inert unless [`claim`] returned [`Claim::Primary`] in this process, so a
/// window that lost the election simply never produces items.
pub fn subscribe() -> iced::Subscription<PathBuf> {
    // `worker` must stay a plain `fn` — `Subscription::run` keys the
    // subscription's identity off the function pointer, so turning this into a
    // closure would silently stop the listener with no error.
    iced::Subscription::run(worker)
}

type PathSender = iced::futures::channel::mpsc::Sender<PathBuf>;

/// Most paths waiting for the editor at once. A local peer cannot grow the
/// queue past this, and a handoff that would exceed it is refused whole.
const MAX_QUEUED_PATHS: usize = 4096;

/// The listener's side of the queue to the editor. Every path a handoff brings
/// is counted until the editor takes it.
#[derive(Clone)]
struct PathQueue {
    tx: iced::futures::channel::mpsc::UnboundedSender<PathBuf>,
    queued: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

fn worker() -> impl iced::futures::Stream<Item = PathBuf> {
    iced::stream::channel(8, serve_claimed_port)
}

async fn serve_claimed_port(mut out: PathSender) {
    use iced::futures::{SinkExt, StreamExt};
    let listener = LISTENER.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(listener) = listener else {
        // Not the primary: park forever rather than end the stream, so iced
        // does not re-run the recipe.
        std::future::pending::<()>().await;
        return;
    };
    // `accept` blocks, so it lives on its own OS thread. A handoff is queued
    // whole there; the editor's bounded channel is fed from the queue here, so
    // a busy editor delays drawings but never splits a handoff.
    let (tx, mut pending) = iced::futures::channel::mpsc::unbounded::<PathBuf>();
    let queue = PathQueue {
        tx,
        queued: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    };
    let counter = std::sync::Arc::clone(&queue.queued);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            serve_one(&queue, stream);
        }
    });
    while let Some(path) = pending.next().await {
        counter.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        if out.send(path).await.is_err() {
            break;
        }
    }
    std::future::pending::<()>().await;
}

/// Queue every path of one handoff, or none of them: a batch that would take
/// the queue past [`MAX_QUEUED_PATHS`] is refused as a whole.
fn queue_batch(queue: &PathQueue, paths: Vec<PathBuf>) -> bool {
    use std::sync::atomic::Ordering::SeqCst;
    let n = paths.len();
    if queue.queued.fetch_add(n, SeqCst).saturating_add(n) > MAX_QUEUED_PATHS {
        queue.queued.fetch_sub(n, SeqCst);
        return false;
    }
    let mut ok = true;
    for path in paths {
        if queue.tx.unbounded_send(path).is_err() {
            queue.queued.fetch_sub(1, SeqCst);
            ok = false;
        }
    }
    ok
}

/// One connection: a ping, then at most one open.
fn serve_one(queue: &PathQueue, stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let Ok(write_half) = stream.try_clone() else {
        return;
    };
    let mut w = write_half;
    let mut r = BufReader::new(stream);
    let mut line = String::new();
    loop {
        // A line past the cap is not a request: the connection is dropped
        // rather than buffering whatever a local peer keeps sending.
        if !read_line_capped(&mut r, &mut line, MAX_REQUEST_BYTES)
            .map(|n| n > 0)
            .unwrap_or(false)
        {
            return;
        }
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            return;
        };
        match req["op"].as_str() {
            Some("ping") => {
                let ack = json!({
                    "ok": true,
                    "app": MAGIC,
                    "key": rendezvous_key(),
                    "pid": std::process::id(),
                });
                if writeln!(w, "{ack}").is_err() || w.flush().is_err() {
                    return;
                }
            }
            Some("open") => {
                // All-or-nothing: a partial hand-over would open some of the
                // drawings the user selected here and all of them again in a
                // second window, which is the failure this path exists to avoid.
                let ok = match req["paths"].as_array() {
                    Some(a) => {
                        let paths: Vec<PathBuf> = a
                            .iter()
                            .filter_map(|p| p.as_str())
                            .map(PathBuf::from)
                            .collect();
                        queue_batch(queue, paths)
                    }
                    None => false,
                };
                let _ = writeln!(w, "{}", json!({ "ok": ok }));
                let _ = w.flush();
                return;
            }
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_is_deterministic_and_in_the_reserved_window() {
        let a = port_for_user();
        let b = port_for_user();
        assert_eq!(a, b, "same process must always compute the same port");
        assert!(
            (29000..31000).contains(&a),
            "port {a} escaped the reserved window"
        );
    }

    #[test]
    fn rendezvous_key_carries_user_session_and_anchor() {
        // All three parts must be present, or the isolation the key exists for
        // is silently gone.
        let k = rendezvous_key();
        assert_eq!(k.matches('|').count(), 2, "key shape changed: {k:?}");
        let anchor = rendezvous_anchor();
        assert!(
            k.ends_with(&*anchor.to_string_lossy()),
            "key must pin the rendezvous anchor: {k:?}"
        );
    }

    #[test]
    fn claim_elects_exactly_one_owner() {
        // Hold the port the way a primary would, then prove a second claim in
        // this process does not also think it is primary.
        let held = match TcpListener::bind(addr()) {
            Ok(l) => l,
            // Another OCS (or a stray test binary) already owns it — the very
            // condition under test cannot be set up, so skip rather than lie.
            Err(_) => return,
        };
        match claim() {
            Claim::Existing(_) => {}
            Claim::Primary => {
                panic!("bind was already held; claim() must not elect a second owner")
            }
        }
        drop(held);
    }

    #[test]
    fn handoff_refuses_a_stranger_on_the_port() {
        // A squatter that answers something other than our ack must never be
        // told which file the user is opening.
        let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) {
            Ok(l) => l,
            Err(_) => return,
        };
        let port = listener.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            if let Ok((s, _)) = listener.accept() {
                let mut w = s.try_clone().unwrap();
                let mut r = BufReader::new(s);
                let mut line = String::new();
                let _ = r.read_line(&mut line);
                // Wrong app tag — a different program that happens to be here.
                let _ = writeln!(w, "{}", json!({ "ok": true, "app": "something-else" }));
                let _ = w.flush();
                // Read anything more: if handoff leaked the path, this sees it.
                line.clear();
                let _ = r.read_line(&mut line);
                line
            } else {
                String::new()
            }
        });
        let s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        assert!(
            !handoff(s, &[PathBuf::from("/tmp/secret.dwg")]),
            "handoff must reject a peer that fails the identity check"
        );
        let leaked = t.join().unwrap();
        assert!(
            !leaked.contains("secret.dwg"),
            "path disclosed to a stranger: {leaked:?}"
        );
    }

    #[test]
    fn every_one_of_three_concurrent_handoffs_arrives() {
        // Selecting three drawings launches three processes at once (measured:
        // `%f` + 3 files = 3 spawns, one file each). All three must land.
        let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) {
            Ok(l) => l,
            Err(_) => return,
        };
        let port = listener.local_addr().unwrap().port();
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<PathBuf>();
        let queue = PathQueue {
            tx,
            queued: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        };
        // The real accept loop.
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                serve_one(&queue, stream);
            }
        });

        let senders: Vec<_> = (0..3)
            .map(|i| {
                std::thread::spawn(move || {
                    let s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
                    handoff(s, &[PathBuf::from(format!("/tmp/ocs_concurrent_{i}.dwg"))])
                })
            })
            .collect();
        for (i, t) in senders.into_iter().enumerate() {
            assert!(t.join().unwrap(), "handoff {i} reported failure");
        }

        let mut got = Vec::new();
        while let Ok(p) = rx.try_recv() {
            got.push(p.to_string_lossy().into_owned());
        }
        got.sort();
        assert_eq!(got.len(), 3, "expected all three paths, got {got:?}");
    }

    #[test]
    fn handoff_gives_up_on_a_peer_that_never_answers() {
        // A wedged peer must cost a timeout, not a hang.
        let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) {
            Ok(l) => l,
            Err(_) => return,
        };
        let port = listener.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let _held = listener.accept();
            std::thread::sleep(IO_TIMEOUT * 3);
        });
        let s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let start = iced::time::Instant::now();
        assert!(!handoff(s, &[PathBuf::from("/tmp/a.dwg")]));
        assert!(
            start.elapsed() < IO_TIMEOUT * 2,
            "handoff blocked for {:?} — the read timeout is not applied",
            start.elapsed()
        );
        drop(t);
    }

    fn test_queue() -> (PathQueue, iced::futures::channel::mpsc::UnboundedReceiver<PathBuf>) {
        let (tx, rx) = iced::futures::channel::mpsc::unbounded::<PathBuf>();
        let queue = PathQueue {
            tx,
            queued: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        };
        (queue, rx)
    }

    fn drained(rx: &mut iced::futures::channel::mpsc::UnboundedReceiver<PathBuf>) -> Vec<PathBuf> {
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    /// One request through the real connection handler; the reply, if any.
    fn serve_request(queue: &PathQueue, request: &Value) -> Option<Value> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server_queue = queue.clone();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            serve_one(&server_queue, stream);
        });
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        writeln!(client, "{request}").unwrap();
        let mut reply = String::new();
        let read = BufReader::new(client).read_line(&mut reply).unwrap_or(0);
        server.join().unwrap();
        (read > 0).then(|| serde_json::from_str(&reply).unwrap())
    }

    /// A handoff longer than the editor's bounded channel used to queue its
    /// first eight paths and then refuse the rest: the editor opened part of
    /// the selection and the second window opened all of it. It now arrives whole.
    #[test]
    fn a_handoff_longer_than_the_editor_channel_arrives_whole() {
        let (queue, mut rx) = test_queue();
        let paths: Vec<String> = (0..20).map(|i| format!("/tmp/ocs_batch_{i}.dwg")).collect();

        let reply = serve_request(&queue, &json!({ "op": "open", "paths": paths }));

        assert_eq!(reply.as_ref().map(|r| r["ok"].clone()), Some(json!(true)));
        assert_eq!(drained(&mut rx).len(), 20);
    }

    /// Past the queue limit the whole handoff is refused: nothing arrives, and
    /// the handing-over process reports failure and opens its own window.
    #[test]
    fn a_handoff_past_the_queue_limit_is_refused_whole() {
        let (queue, mut rx) = test_queue();
        let paths: Vec<String> = (0..=MAX_QUEUED_PATHS)
            .map(|i| format!("/tmp/ocs_flood_{i}.dwg"))
            .collect();

        let reply = serve_request(&queue, &json!({ "op": "open", "paths": paths }));

        assert_eq!(reply.as_ref().map(|r| r["ok"].clone()), Some(json!(false)));
        assert!(drained(&mut rx).is_empty(), "a refused handoff delivers nothing");
    }

    /// A request line with no newline past the cap closes the connection; the
    /// listener never answers it and buffers no more than the cap.
    #[test]
    fn an_over_long_request_line_closes_the_connection() {
        let (queue, mut rx) = test_queue();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server_queue = queue.clone();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            serve_one(&server_queue, stream);
        });
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let junk = vec![b'x'; 2 * MAX_REQUEST_BYTES];
        let _ = client.write_all(&junk);
        let mut reply = String::new();
        let read = BufReader::new(client).read_line(&mut reply).unwrap_or(0);
        server.join().unwrap();

        assert_eq!(read, 0, "an over-long line gets no reply: {reply:?}");
        assert!(drained(&mut rx).is_empty());
    }
}
