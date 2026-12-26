//! A fake SMTP server on 127.0.0.1 for the mail tests: it speaks just
//! enough of RFC 5321 for lettre (EHLO, AUTH PLAIN, MAIL, RCPT, DATA,
//! QUIT), keeps every mail it accepts, and answers DATA with the next code
//! of a script (250 once the script is used up). Nothing leaves the host.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use platform::config::Smtp;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

/// One accepted or refused mail.
#[derive(Debug, Clone, Default)]
pub struct Got {
    /// The `MAIL FROM` address.
    pub from: String,
    /// The `RCPT TO` addresses.
    pub to: Vec<String>,
    /// The message as sent, dot-unstuffed.
    pub data: String,
    /// Whether the client logged in.
    pub authed: bool,
}

/// A running fake.
#[derive(Clone)]
pub struct Fake {
    /// Its port.
    pub port: u16,
    got: Arc<Mutex<Vec<Got>>>,
    script: Arc<Mutex<Vec<u16>>>,
    ehlos: Arc<AtomicUsize>,
}

impl Fake {
    /// Starts one whose DATA answers are `script` in order, then 250.
    pub async fn start(script: &[u16]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let script = Arc::new(Mutex::new(script.iter().rev().copied().collect()));
        let fake = Self { port, got: Arc::default(), script, ehlos: Arc::default() };
        let server = fake.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let server = server.clone();
                tokio::spawn(async move { server.session(socket).await });
            }
        });
        fake
    }

    /// The mails accepted with 250.
    pub fn accepted(&self) -> Vec<Got> {
        self.got.lock().unwrap().clone()
    }

    /// The EHLO lines received: a client speaking TLS from the first byte
    /// sends none.
    pub fn ehlos(&self) -> usize {
        self.ehlos.load(Ordering::SeqCst)
    }

    /// Settings pointing at this fake, without TLS, from `noreply@mulearn.test`.
    pub fn settings(&self) -> Smtp {
        Smtp {
            host: "127.0.0.1".into(),
            port: self.port,
            starttls: false,
            ssl: false,
            login: None,
            from: "noreply@mulearn.test".into(),
        }
    }

    async fn session(&self, socket: tokio::net::TcpStream) {
        let (read, mut write) = socket.into_split();
        let mut lines = BufReader::new(read).lines();
        let mut got = Got::default();
        let _ = write.write_all(b"220 fake ESMTP\r\n").await;
        while let Ok(Some(line)) = lines.next_line().await {
            let verb = line.split([' ', ':']).next().unwrap_or("").to_ascii_uppercase();
            let reply: String = match verb.as_str() {
                "EHLO" => {
                    self.ehlos.fetch_add(1, Ordering::SeqCst);
                    "250-fake\r\n250-AUTH PLAIN\r\n250 8BITMIME".into()
                }
                "AUTH" => {
                    got.authed = true;
                    "235 ok".into()
                }
                "MAIL" => {
                    got.from = angle(&line);
                    "250 ok".into()
                }
                "RCPT" => {
                    got.to.push(angle(&line));
                    "250 ok".into()
                }
                "DATA" => {
                    let _ = write.write_all(b"354 go on\r\n").await;
                    let mut data = String::new();
                    while let Ok(Some(l)) = lines.next_line().await {
                        if l == "." {
                            break;
                        }
                        data.push_str(l.strip_prefix('.').unwrap_or(&l));
                        data.push('\n');
                    }
                    got.data = data;
                    let code = self.script.lock().unwrap().pop().unwrap_or(250);
                    if code == 250 {
                        self.got.lock().unwrap().push(std::mem::take(&mut got));
                    }
                    format!("{code} done")
                }
                "QUIT" => {
                    let _ = write.write_all(b"221 bye\r\n").await;
                    return;
                }
                _ => "250 ok".into(),
            };
            if write.write_all(format!("{reply}\r\n").as_bytes()).await.is_err() {
                return;
            }
        }
    }
}

/// The address between `<` and `>`.
fn angle(line: &str) -> String {
    line.split_once('<').and_then(|(_, rest)| rest.split_once('>')).map(|(a, _)| a.to_owned()).unwrap_or_default()
}
