use std::collections::HashSet;
use std::time::Duration;

use anyhow::{Context as _, Result};
use gpui::{Context, SharedString, Task};
use serde::Deserialize;

use crate::updates::AGENT;
use crate::{Io, Network};

const REPOSITORY: &str = "https://api.github.com/repos/sonorahq/sonora";
/// The most GitHub hands back in one page of contributors or commits.
const PAGE: usize = 100;
/// How many pages of contributors a load reads at most, so a runaway list stays bounded.
const PAGES: usize = 10;
/// How long a request waits on GitHub before the load gives up.
const TIMEOUT: Duration = Duration::from_secs(20);
/// The size GitHub is asked to scale avatars to, which covers a small face on a dense screen.
const AVATAR_SIZE: u32 = 96;
/// Accounts that commit for an AI agent but are not marked as bots on GitHub, in lowercase.
const AGENTS: [&str; 9] = [
    "claude",
    "codex",
    "cursor",
    "cursoragent",
    "copilot",
    "copilot-swe-agent",
    "devin-ai-integration",
    "openhands-agent",
    "jules",
];

/// A person who contributed to Sonora, as GitHub knows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contributor {
    pub login: SharedString,
    pub avatar: SharedString,
}

/// Everyone who contributed to Sonora, loaded from GitHub once the first time it is asked for.
/// Bots and the accounts of AI agents are left out. Until the load succeeds it knows nobody, and
/// a failed load is not retried before the next launch.
#[derive(Default)]
pub struct Contributors {
    /// Every contributor, the most active first.
    people: Vec<Contributor>,
    /// The contributors behind the latest commits, the newest first and each once.
    recent: Vec<Contributor>,
    load: Option<Task<()>>,
}

impl Contributors {
    /// Starts the load unless one already ran in this launch.
    pub fn want(&mut self, cx: &mut Context<Self>) {
        if self.load.is_some() || Network::lost(cx) {
            return;
        }
        let http = reqwest::Client::new();
        self.load = Some(Io::global(cx).load(
            async move { fetch(&http).await },
            |this: &mut Self, loaded, cx| match loaded {
                Ok((people, recent)) => {
                    this.people = people;
                    this.recent = recent;
                    cx.notify();
                }
                Err(error) => log::warn!("contributors: cannot load: {error:#}"),
            },
            cx,
        ));
    }

    pub fn people(&self) -> &[Contributor] {
        &self.people
    }

    /// The contributors behind the latest commits, the newest first, followed by everyone else in
    /// order of activity, each once.
    pub fn latest(&self) -> impl Iterator<Item = &Contributor> {
        let mut seen = HashSet::new();
        self.recent
            .iter()
            .chain(&self.people)
            .filter(move |person| seen.insert(person.login.clone()))
    }
}

#[derive(Deserialize)]
struct Account {
    login: String,
    avatar_url: String,
    #[serde(rename = "type")]
    kind: String,
}

impl Account {
    fn human(&self) -> bool {
        let login = self.login.to_lowercase();
        self.kind == "User" && !login.ends_with("[bot]") && !AGENTS.contains(&login.as_str())
    }

    fn contributor(self) -> Contributor {
        let joint = match self.avatar_url.contains('?') {
            true => '&',
            false => '?',
        };
        Contributor {
            avatar: format!("{}{joint}s={AVATAR_SIZE}", self.avatar_url).into(),
            login: self.login.into(),
        }
    }
}

#[derive(Deserialize)]
struct Commit {
    author: Option<Account>,
}

/// Reads every contributor and the authors of the latest commits, both without bots or agents.
async fn fetch(http: &reqwest::Client) -> Result<(Vec<Contributor>, Vec<Contributor>)> {
    let mut people = Vec::new();
    for page in 1..=PAGES {
        let accounts: Vec<Account> = get(
            http,
            &format!("{REPOSITORY}/contributors?per_page={PAGE}&page={page}"),
        )
        .await?;
        let last = accounts.len() < PAGE;
        people.extend(
            accounts
                .into_iter()
                .filter(Account::human)
                .map(Account::contributor),
        );
        if last {
            break;
        }
    }

    let commits: Vec<Commit> = get(http, &format!("{REPOSITORY}/commits?per_page={PAGE}")).await?;
    let mut seen = HashSet::new();
    let recent = commits
        .into_iter()
        .filter_map(|commit| commit.author)
        .filter(Account::human)
        .filter(|account| seen.insert(account.login.clone()))
        .map(Account::contributor)
        .collect();
    Ok((people, recent))
}

async fn get<T: serde::de::DeserializeOwned>(http: &reqwest::Client, url: &str) -> Result<T> {
    http.get(url)
        .header("User-Agent", AGENT)
        .header("Accept", "application/vnd.github+json")
        .timeout(TIMEOUT)
        .send()
        .await
        .context("cannot reach github")?
        .error_for_status()
        .context("github refused the contributors request")?
        .json()
        .await
        .context("cannot read the contributors github sent")
}
