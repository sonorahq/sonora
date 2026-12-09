//! Lets the listener's phone reach this Sonora over the local network. It speaks the same
//! one-line commands the command line sends, behind a code only the two of them know, and
//! stays shut until `sonora link` has made that code.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::process::ExitCode;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use cli::commands::{Request, Watch};
use cli::wire::{self, Failure, Reply};
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio::sync::oneshot;

use crate::single::Asked;

use state::phone::{self, PORT};
/// What a phone says first, followed by the code.
const HELLO: &str = "sonora-link 1 ";
/// What a phone broadcasts to find a Sonora, and what one answers with ahead of its name.
/// What a phone says in place of a command to be told when this computer pushes to it.
const WAIT: &str = "wait";
const ASK: &[u8] = b"sonora-link?";
const ANSWER: &str = "sonora-link ";
/// How long a connection has to say who it is and what it wants.
const PATIENCE: Duration = Duration::from_secs(5);
/// This many wrong codes in a row shut the door for a while, so the code cannot be guessed.
const TRIES: u32 = 5;
const SHUT: Duration = Duration::from_secs(60);

struct Door {
    wrong: u32,
    shut_until: Option<Instant>,
}

static DOOR: Mutex<Door> = Mutex::new(Door {
    wrong: 0,
    shut_until: None,
});

/// `sonora link`: prints what the phone is to be told, making the code on the first call.
pub fn show() -> ExitCode {
    let Some(code) = state::phone::code_or_new() else {
        eprintln!("sonora: cannot keep the link code");
        return ExitCode::FAILURE;
    };
    println!("code: {code}");
    if let Some(address) = state::phone::address() {
        println!("address: {address}");
    }
    println!("port: {PORT}");
    ExitCode::SUCCESS
}

/// Waits for a code to exist, then answers phones for as long as Sonora runs.
pub fn start(commands: UnboundedSender<Asked>) {
    thread::spawn(move || {
        let code = loop {
            if commands.is_closed() {
                return;
            }
            match state::phone::code() {
                Some(code) => break code,
                None => thread::sleep(Duration::from_secs(5)),
            }
        };
        let listener = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT)) {
            Ok(listener) => listener,
            Err(error) => {
                log::warn!("link: cannot listen on port {PORT}: {error}");
                return;
            }
        };
        log::info!("link: phones are answered on port {PORT}");
        thread::spawn(found);
        for connection in listener.incoming() {
            if commands.is_closed() {
                break;
            }
            let Ok(connection) = connection else {
                continue;
            };
            let (code, commands) = (code.clone(), commands.clone());
            thread::spawn(move || serve(&connection, &code, &commands));
        }
    });
}

/// Tells a phone that asks on the local network where this Sonora is. The answer holds only
/// the computer's name: the code is never sent.
fn found() {
    let socket = match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)) {
        Ok(socket) => socket,
        Err(error) => {
            log::debug!("link: cannot be found by phones: {error}");
            return;
        }
    };
    let name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Sonora".to_owned());
    let answer = format!("{ANSWER}{name}");
    let mut asked = [0u8; 64];
    loop {
        match socket.recv_from(&mut asked) {
            Ok((length, from)) if &asked[..length] == ASK => {
                socket.send_to(answer.as_bytes(), from).ok();
            }
            Ok(_) => {}
            Err(_) => thread::sleep(Duration::from_secs(1)),
        }
    }
}

fn shut() -> bool {
    let mut door = DOOR.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match door.shut_until {
        Some(until) if Instant::now() < until => true,
        Some(_) => {
            door.shut_until = None;
            door.wrong = 0;
            false
        }
        None => false,
    }
}

fn judged(right: bool) {
    let mut door = DOOR.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if right {
        door.wrong = 0;
        return;
    }
    door.wrong += 1;
    if door.wrong >= TRIES {
        door.shut_until = Some(Instant::now() + SHUT);
        log::warn!("link: too many wrong codes, phones are refused for a minute");
    }
}

/// Compares without stopping at the first difference, so timing tells nothing of the code.
fn same(offered: &[u8], code: &[u8]) -> bool {
    offered.len() == code.len()
        && offered
            .iter()
            .zip(code)
            .fold(0u8, |differing, (a, b)| differing | (a ^ b))
            == 0
}

/// Answers one phone: its code first, then one command as the instance socket takes it.
fn serve(connection: &TcpStream, code: &str, commands: &UnboundedSender<Asked>) {
    connection.set_read_timeout(Some(PATIENCE)).ok();
    connection.set_nodelay(true).ok();
    let mut reader = BufReader::new(connection);
    let mut hello = String::new();
    if (&mut reader).take(256).read_line(&mut hello).is_err() {
        return;
    }
    if shut() {
        (&*connection).write_all(b"locked\n").ok();
        return;
    }
    let offered = hello.trim().strip_prefix(HELLO).unwrap_or_default();
    let right = same(offered.as_bytes(), code.as_bytes());
    judged(right);
    if !right {
        thread::sleep(Duration::from_secs(1));
        (&*connection).write_all(b"refused\n").ok();
        return;
    }
    // The command is read as a line first: a phone that only waits to be pushed to says so in
    // a word and keeps the connection.
    let mut line = String::new();
    if (&mut reader).take(1 << 16).read_line(&mut line).is_err() {
        return;
    }
    if line.trim() == WAIT {
        return wait(connection);
    }
    let reply = match wire::receive::<Request>(&mut line.as_bytes()) {
        Ok(Request::Watch(watch)) => return follow(connection, watch, commands),
        Ok(request) => {
            let (reply, answered) = oneshot::channel();
            if commands.send(Asked::Once(request, reply)).is_err() {
                return;
            }
            match answered.blocking_recv() {
                Ok(reply) => reply,
                Err(_) => return,
            }
        }
        Err(wire::Error::Version(_)) => Reply::Failed(Failure::Version(wire::VERSION)),
        Err(error) => {
            log::debug!("link: cannot read a command: {error}");
            Reply::Failed(Failure::Malformed)
        }
    };
    if let Err(error) = wire::send(&mut &*connection, &reply) {
        log::debug!("link: cannot answer a phone: {error}");
    }
}

/// Keeps a phone that has the app open told of every push, with a word in between so a phone
/// that went away is noticed.
fn wait(connection: &TcpStream) {
    let _waiting = phone::Waiting::begin();
    let mut seen = phone::pushes();
    loop {
        let now = phone::pushed(seen, Duration::from_secs(10));
        let word: &[u8] = if now > seen { b"push\n" } else { b"ping\n" };
        seen = now;
        if (&*connection).write_all(word).is_err() {
            return;
        }
    }
}

fn follow(connection: &TcpStream, watch: Watch, commands: &UnboundedSender<Asked>) {
    let (sink, mut replies) = mpsc::unbounded_channel();
    if commands.send(Asked::Watch(watch, sink)).is_err() {
        return;
    }
    while let Some(reply) = replies.blocking_recv() {
        if wire::send(&mut &*connection, &reply).is_err() {
            return;
        }
    }
}
