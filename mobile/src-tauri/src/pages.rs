//! The web pages the core needs beside the one on screen: the page that mints YouTube's tokens, the
//! checks a service puts in the way of a call, and Apple's web player.

use std::sync::Arc;
use std::time::{Duration, Instant};

use sonora_core::minting::{MintAnswer, MintAsk};
use sonora_core::{AppleOutput, Sonora, WebPlayer, WebPlayerPage};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::time::{sleep, timeout};

use crate::phone::{Page, Phone};

const MINT: &str = "mint";
pub(crate) const APPLE: &str = "apple";
/// How often the minting page's cookies are read while it works.
const LOOK: Duration = Duration::from_millis(300);
/// How long a fresh minting page may take, how long an open one may, and how long it stays open for
/// another ask. They are those of `logic::potoken`, which the desktop follows.
const FRESH: Duration = Duration::from_secs(45);
const ANSWER: Duration = Duration::from_secs(10);
const LINGER: Duration = Duration::from_secs(20);

/// Serves the core's pages for as long as the app runs.
pub(crate) fn serve(core: Arc<Sonora>, phone: Phone) {
    core.attach_web_player(Arc::new(Player::new(phone.clone())));
    tauri::async_runtime::spawn(mint(core.clone(), phone.clone()));
    tauri::async_runtime::spawn(check(core, phone));
}

/// Mints every token the YouTube client asks for, in a page it keeps for a moment after each.
async fn mint(core: Arc<Sonora>, phone: Phone) {
    let mut open = false;
    loop {
        if timeout(LINGER, core.mint_asked()).await.is_err() {
            if open {
                phone.close_page(MINT).await;
                core.mint_closed(false, None);
                open = false;
            }
            core.mint_asked().await;
        }
        let Some(ask) = core.mint_wanted() else {
            continue;
        };
        match minted(&core, &phone, &ask, open).await {
            Ok(()) => open = true,
            Err(why) => {
                phone.close_page(MINT).await;
                core.mint_closed(true, Some(why.to_owned()));
                open = false;
            }
        }
    }
}

async fn minted(
    core: &Sonora,
    phone: &Phone,
    ask: &MintAsk,
    open: bool,
) -> Result<(), &'static str> {
    let patience = match open {
        true => {
            phone.run_script(MINT, ask.call.clone()).await;
            ANSWER
        }
        false => {
            let page = Page {
                id: MINT,
                url: ask.url.clone(),
                script: core.mint_script(),
                cookie: None,
                cookie_domain: None,
            };
            phone.open_page(page).await;
            FRESH
        }
    };
    let started = Instant::now();
    while started.elapsed() < patience {
        sleep(LOOK).await;
        let cookies = phone.cookies(&ask.url).await;
        match core.mint_answer(ask.binding.clone(), cookies) {
            MintAnswer::Waiting => {}
            MintAnswer::Minted => return Ok(()),
            MintAnswer::NotReady => phone.run_script(MINT, ask.again.clone()).await,
            MintAnswer::Failed => return Err("the page refused"),
        }
    }
    Err("the page did not answer")
}

/// Shows each check a service asks for and hands over the cookies it leaves.
async fn check(core: Arc<Sonora>, phone: Phone) {
    loop {
        core.check_asked().await;
        let Some(check) = core.check_wanted() else {
            continue;
        };
        // The check is about the session there is, so that one stays.
        let cookies = phone.sign_in(check.web, check.script, false).await;
        core.check_answer(cookies);
    }
}

/// What Apple's player asks of its page, done in order on a task of its own so the core never waits.
enum Ask {
    Open(WebPlayerPage),
    Run(String),
    Output(&'static str),
    Close,
}

struct Player(UnboundedSender<Ask>);

impl Player {
    fn new(phone: Phone) -> Self {
        let (sender, mut asks) = unbounded_channel();
        tauri::async_runtime::spawn(async move {
            while let Some(ask) = asks.recv().await {
                match ask {
                    Ask::Open(page) => {
                        let page = Page {
                            id: APPLE,
                            url: page.url,
                            script: page.script,
                            cookie: Some(format!("{}={}", page.cookie, page.token)),
                            cookie_domain: Some(page.cookie_domain),
                        };
                        phone.open_page(page).await;
                    }
                    Ask::Run(script) => phone.run_script(APPLE, script).await,
                    Ask::Output(needed) => phone.output(needed).await,
                    Ask::Close => phone.close_page(APPLE).await,
                }
            }
        });
        Self(sender)
    }
}

impl WebPlayer for Player {
    fn open_page(&self, page: WebPlayerPage) {
        self.0.send(Ask::Open(page)).ok();
    }

    fn run(&self, script: String) {
        self.0.send(Ask::Run(script)).ok();
    }

    fn output(&self, needed: AppleOutput) {
        let needed = match needed {
            AppleOutput::Sounding => "sounding",
            AppleOutput::Paused => "paused",
            AppleOutput::Released => "released",
        };
        self.0.send(Ask::Output(needed)).ok();
    }

    fn close_page(&self) {
        self.0.send(Ask::Close).ok();
    }
}
