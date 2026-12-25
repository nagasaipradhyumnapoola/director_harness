//! A live connection between a phone and a computer of the project, for
//! what cannot wait for the next push: terminals, chats, the working copy.
//!
//! Both connect to the relay, which passes frames between them ([`Rooms`])
//! and can read none of them. A computer is found by the name of its relay
//! token, so a phone cannot pass for one.
//!
//! What the frames carry is sealed between the two ([`answer`]). The key
//! comes from a secret that only this phone and this computer have, and from
//! keys made for this one connection: the project key, which every device
//! has, does not open it, and neither does the phone's secret afterwards.
//! Each frame is sealed with its number, so one that is lost, repeated or
//! moved ends the connection.
//!
//! Between relay and computer a frame begins with the number of the phone's
//! connection and with what it is ([`OPENED`], [`DATA`], [`CLOSED`]).

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    body::Bytes,
    extract::ws::{CloseFrame, Message, WebSocket},
};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    agreement::{ECDH_P384, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral},
    hkdf,
    rand::SystemRandom,
};
use tokio::{
    sync::mpsc,
    time::{Instant, timeout},
};

use crate::store::StoreError;

/// The WebSocket protocol, and the one a browser hands its token in with:
/// it cannot set a header.
pub const PROTOCOL: &str = "director-live.v1";
pub const TOKEN: &str = "director-token.";

/// A phone's connection begins (its name follows), says something, or ends.
pub const OPENED: u8 = 0;
pub const DATA: u8 = 1;
pub const CLOSED: u8 = 2;

/// The largest frame, sealed.
pub const MAX_FRAME: usize = 1024 * 1024 + 64;
/// What may wait for one side before it is taken for gone.
const MAX_WAITING: usize = 4 * 1024 * 1024;
const MAX_PHONES: usize = 16;
const PING: Duration = Duration::from_secs(30);
const SILENT: Duration = Duration::from_secs(90);

/// Why the relay closes a connection.
pub const AWAY: u16 = 4404;
pub const REVOKED: u16 = 4401;
pub const REPLACED: u16 = 4409;
const FULL: u16 = 4429;

enum Out {
    Frame(Bytes),
    End(u16),
}

/// The way to one side of a connection.
#[derive(Clone)]
struct Line {
    to: mpsc::UnboundedSender<Out>,
    waiting: Arc<AtomicUsize>,
}

impl Line {
    fn new() -> (Self, mpsc::UnboundedReceiver<Out>) {
        let (to, from) = mpsc::unbounded_channel();
        let waiting = Arc::default();
        (Self { to, waiting }, from)
    }

    /// False when the other side does not keep up, or is gone.
    fn send(&self, b: Bytes) -> bool {
        let n = b.len();
        self.waiting.fetch_add(n, Ordering::Relaxed) + n <= MAX_WAITING
            && self.to.send(Out::Frame(b)).is_ok()
    }

    fn end(&self, why: u16) {
        let _ = self.to.send(Out::End(why));
    }
}

struct Phone {
    name: String,
    line: Line,
}

struct Computer {
    id: u32,
    line: Line,
    phones: HashMap<u32, Phone>,
}

impl Computer {
    fn end(self, why: u16) {
        self.line.end(why);
        for p in self.phones.values() {
            p.line.end(AWAY);
        }
    }
}

#[derive(Default)]
struct Inner {
    next: u32,
    /// By project and the name of the computer's token.
    computers: HashMap<(String, String), Computer>,
}

/// Who is connected to this relay now. Nothing of it is written down.
#[derive(Default)]
pub(crate) struct Rooms(Mutex<Inner>);

fn framed(id: u32, kind: u8, what: &[u8]) -> Bytes {
    let mut b = Vec::with_capacity(5 + what.len());
    b.extend_from_slice(&id.to_be_bytes());
    b.push(kind);
    b.extend_from_slice(what);
    b.into()
}

/// The connection's number, what it is, and the rest.
pub fn unframed(b: &[u8]) -> Option<(u32, u8, &[u8])> {
    let (id, rest) = b.split_first_chunk::<4>()?;
    let (kind, rest) = rest.split_first()?;
    Some((u32::from_be_bytes(*id), *kind, rest))
}

/// A frame for the relay, from a computer.
pub fn frame(id: u32, kind: u8, what: &[u8]) -> Vec<u8> {
    framed(id, kind, what).to_vec()
}

impl Rooms {
    fn with<T>(&self, f: impl FnOnce(&mut Inner) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Ends the connections of a device whose token stopped working.
    pub fn end(&self, name: &str) {
        self.with(|i| {
            let of = |k: &(String, String)| k.1 == name;
            let gone: Vec<_> = i.computers.keys().filter(|k| of(k)).cloned().collect();
            for k in gone {
                if let Some(c) = i.computers.remove(&k) {
                    c.end(REVOKED);
                }
            }
            for c in i.computers.values() {
                for p in c.phones.values().filter(|p| p.name == name) {
                    p.line.end(REVOKED);
                }
            }
        });
    }

    /// A computer waits for phones here until it goes. Another one with the
    /// same name takes its place.
    pub async fn computer(&self, ws: WebSocket, project: String, name: String) {
        let (line, from) = Line::new();
        let key = (project, name);
        let id = self.with(|i| {
            i.next = i.next.wrapping_add(1);
            let c = Computer {
                id: i.next,
                line: line.clone(),
                phones: HashMap::new(),
            };
            if let Some(old) = i.computers.insert(key.clone(), c) {
                old.end(REPLACED);
            }
            i.next
        });
        let mine = |i: &mut Inner, f: &mut dyn FnMut(&mut Computer)| {
            if let Some(c) = i.computers.get_mut(&key).filter(|c| c.id == id) {
                f(c);
            }
        };
        carry(ws, &line, from, |b| {
            let Some((phone, kind, what)) = unframed(&b) else {
                return false;
            };
            self.with(|i| {
                mine(i, &mut |c| {
                    let slow = match c.phones.get(&phone) {
                        Some(p) if kind == DATA => !p.line.send(Bytes::copy_from_slice(what)),
                        _ => kind == CLOSED,
                    };
                    if slow && let Some(p) = c.phones.remove(&phone) {
                        p.line.end(AWAY);
                    }
                });
            });
            true
        })
        .await;
        self.with(|i| {
            if i.computers.get(&key).is_some_and(|c| c.id == id)
                && let Some(c) = i.computers.remove(&key)
            {
                c.end(AWAY);
            }
        });
    }

    /// A phone's connection to the computer `to`, until either goes.
    pub async fn phone(&self, ws: WebSocket, project: String, to: String, name: String) {
        let (line, from) = Line::new();
        let key = (project, to);
        let made = self.with(|i| {
            i.next = i.next.wrapping_add(1);
            let id = i.next;
            let c = i.computers.get_mut(&key).ok_or(AWAY)?;
            if c.phones.len() >= MAX_PHONES {
                return Err(FULL);
            }
            let line = line.clone();
            let hello = framed(id, OPENED, name.as_bytes());
            c.phones.insert(id, Phone { name, line });
            c.line.send(hello);
            Ok(id)
        });
        let id = match made {
            Ok(id) => id,
            Err(why) => {
                line.end(why);
                carry(ws, &line, from, |_| true).await;
                return;
            }
        };
        carry(ws, &line, from, |b| {
            self.with(|i| match i.computers.get(&key) {
                Some(c) if c.phones.contains_key(&id) => c.line.send(framed(id, DATA, &b)),
                _ => false,
            })
        })
        .await;
        self.with(|i| {
            if let Some(c) = i.computers.get_mut(&key)
                && c.phones.remove(&id).is_some()
            {
                c.line.send(framed(id, CLOSED, b""));
            }
        });
    }
}

/// Sends what comes `from` the other side, and gives `take` what arrives,
/// until one of them ends it or nothing was heard for a while.
async fn carry(
    mut ws: WebSocket,
    line: &Line,
    mut from: mpsc::UnboundedReceiver<Out>,
    mut take: impl FnMut(Bytes) -> bool,
) {
    let mut ping = tokio::time::interval(PING);
    let mut heard = Instant::now();
    let mut why = AWAY;
    loop {
        let m = tokio::select! {
            out = from.recv() => match out {
                Some(Out::Frame(b)) => {
                    line.waiting.fetch_sub(b.len(), Ordering::Relaxed);
                    Message::Binary(b)
                }
                Some(Out::End(code)) => {
                    why = code;
                    break;
                }
                None => break,
            },
            got = ws.recv() => match got {
                Some(Ok(m)) => {
                    heard = Instant::now();
                    match m {
                        Message::Binary(b) => {
                            if take(b) {
                                continue;
                            }
                            break;
                        }
                        Message::Close(_) => return,
                        _ => continue,
                    }
                }
                _ => return,
            },
            _ = ping.tick() => {
                if heard.elapsed() > SILENT {
                    return;
                }
                Message::Ping(Bytes::new())
            }
        };
        if !matches!(timeout(SILENT, ws.send(m)).await, Ok(Ok(()))) {
            return;
        }
    }
    let end = Message::Close(Some(CloseFrame {
        code: why,
        reason: "".into(),
    }));
    let _ = timeout(PING, ws.send(end)).await;
}

const HELLO: &[u8; 4] = b"DLV1";
/// An uncompressed point of P-384.
const POINT: usize = 97;

/// Seals frames in one direction.
pub struct Sealing {
    key: LessSafeKey,
    next: u64,
}

/// Opens those of the other.
pub struct Opening {
    key: LessSafeKey,
    next: u64,
}

/// A number is used once: a frame more than there are numbers fails.
fn number(next: &mut u64) -> Result<Nonce, StoreError> {
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&next.to_be_bytes());
    *next = next.checked_add(1).ok_or_else(broken)?;
    Ok(Nonce::assume_unique_for_key(n))
}

fn broken() -> StoreError {
    StoreError::Protocol("the live connection was tampered with or is not this phone's".into())
}

impl Sealing {
    pub fn seal(&mut self, mut plain: Vec<u8>) -> Result<Vec<u8>, StoreError> {
        let n = number(&mut self.next)?;
        self.key
            .seal_in_place_append_tag(n, Aad::empty(), &mut plain)
            .map_err(|_| broken())?;
        Ok(plain)
    }
}

impl Opening {
    pub fn open(&mut self, mut sealed: Vec<u8>) -> Result<Vec<u8>, StoreError> {
        let n = number(&mut self.next)?;
        let len = self
            .key
            .open_in_place(n, Aad::empty(), &mut sealed)
            .map_err(|_| broken())?
            .len();
        sealed.truncate(len);
        Ok(sealed)
    }
}

/// One side's key for one connection, and the first thing it says.
pub struct Hello {
    private: EphemeralPrivateKey,
    pub said: Vec<u8>,
}

impl Hello {
    pub fn new() -> Result<Self, StoreError> {
        let private = EphemeralPrivateKey::generate(&ECDH_P384, &SystemRandom::new())
            .map_err(|_| broken())?;
        let public = private.compute_public_key().map_err(|_| broken())?;
        let said = [HELLO, public.as_ref()].concat();
        Ok(Self { private, said })
    }

    /// The keys to and from the phone `device`, whose first words were
    /// `phone` and the computer's `computer`; one of them is this side's.
    fn keys(
        self,
        secret: &[u8; 32],
        device: &str,
        phone: &[u8],
        computer: &[u8],
        theirs: &[u8],
    ) -> Result<[LessSafeKey; 2], StoreError> {
        let point = theirs
            .strip_prefix(HELLO)
            .filter(|p| p.len() == POINT)
            .ok_or_else(broken)?;
        let point = UnparsedPublicKey::new(&ECDH_P384, point);
        agree_ephemeral(self.private, &point, |shared| {
            let prk = hkdf::Salt::new(hkdf::HKDF_SHA384, secret).extract(shared);
            let key = |to: &str| -> Result<LessSafeKey, StoreError> {
                let info = [to.as_bytes(), phone, computer, device.as_bytes()];
                let okm = prk.expand(&info, &AES_256_GCM).map_err(|_| broken())?;
                Ok(LessSafeKey::new(UnboundKey::from(okm)))
            };
            Ok([
                key("director live to the phone")?,
                key("director live to the computer")?,
            ])
        })
        .map_err(|_| broken())?
    }

    /// For the side that spoke first, the phone.
    pub fn finish(
        self,
        secret: &[u8; 32],
        device: &str,
        answer: &[u8],
    ) -> Result<(Sealing, Opening), StoreError> {
        let said = self.said.clone();
        let [to_phone, to_computer] = self.keys(secret, device, &said, answer, answer)?;
        Ok((
            Sealing {
                key: to_computer,
                next: 0,
            },
            Opening {
                key: to_phone,
                next: 0,
            },
        ))
    }
}

/// What a computer answers a phone's first words with, and the seals of
/// this connection. That it is the phone is known when its first frame
/// opens: until then nothing may be done for it.
pub fn answer(
    secret: &[u8; 32],
    device: &str,
    hello: &[u8],
) -> Result<(Vec<u8>, Sealing, Opening), StoreError> {
    let mine = Hello::new()?;
    let said = mine.said.clone();
    let [to_phone, to_computer] = mine.keys(secret, device, hello, &said, hello)?;
    Ok((
        said,
        Sealing {
            key: to_phone,
            next: 0,
        },
        Opening {
            key: to_computer,
            next: 0,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(a: [u8; 32], b: [u8; 32], as_named: &str) -> [(Sealing, Opening); 2] {
        let phone = Hello::new().expect("hello");
        let (said, seal, open) = answer(&b, "phone", &phone.said).expect("answer");
        [
            phone.finish(&a, as_named, &said).expect("finish"),
            (seal, open),
        ]
    }

    #[test]
    fn both_sides_read_each_other_and_frames_keep_their_order() {
        let [mut phone, mut computer] = pair([7; 32], [7; 32], "phone");
        let a = phone.0.seal(b"ls\n".to_vec()).expect("seal");
        let b = phone.0.seal(b"ls\n".to_vec()).expect("seal");
        assert_ne!(a, b);
        assert_eq!(computer.1.open(a.clone()).expect("first"), b"ls\n");
        assert!(computer.1.open(a).is_err(), "a repeated frame");
        let back = computer.0.seal(b"files".to_vec()).expect("seal");
        assert_eq!(phone.1.open(back).expect("back"), b"files");

        let [mut phone, mut computer] = pair([7; 32], [7; 32], "phone");
        phone.0.seal(b"one".to_vec()).expect("lost");
        let two = phone.0.seal(b"two".to_vec()).expect("seal");
        assert!(computer.1.open(two).is_err(), "the first one is missing");
        // What the computer says cannot be sent back to it as the phone's.
        let own = computer.0.seal(b"x".to_vec()).expect("seal");
        let [_, mut other] = pair([7; 32], [7; 32], "phone");
        assert!(computer.1.open(own.clone()).is_err() && other.1.open(own).is_err());
    }

    #[test]
    fn another_secret_or_another_name_opens_nothing() {
        for (secret, name) in [([8; 32], "phone"), ([7; 32], "tablet")] {
            let [mut phone, mut computer] = pair(secret, [7; 32], name);
            let f = phone.0.seal(b"x".to_vec()).expect("seal");
            assert!(computer.1.open(f).is_err());
        }
        for bad in [&b""[..], b"DLV1", b"DLV2aaaa", &[0; 4 + POINT]] {
            assert!(answer(&[7; 32], "phone", bad).is_err());
        }
    }

    #[test]
    fn a_frame_says_whose_it_is() {
        assert_eq!(
            unframed(&frame(77, DATA, b"x")),
            Some((77, DATA, &b"x"[..]))
        );
        assert_eq!(unframed(b"abcd"), None);
    }
}
