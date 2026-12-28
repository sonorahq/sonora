use std::collections::HashSet;

use music::AccountChoice;
use serde::{Deserialize, Serialize};
use ytmusic::{Identity, YtMusic};

const LIMIT: usize = 8;

pub struct Account {
    pub index: usize,
    pub identity: Identity,
}

impl Account {
    pub fn channel(&self) -> Channel {
        Channel {
            authuser: self.index,
            page_id: self.identity.page_id.clone(),
            key: self.identity.key(),
            name: self.identity.profile.name.clone(),
            detail: self.identity.profile.email.clone(),
        }
    }
}

/// One account or channel the stored cookies can act as, kept beside them so settings can
/// offer a switch without asking Google first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub authuser: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    /// What tells the channel apart from every other one the cookies reach, whichever
    /// authuser lists it.
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Channel {
    /// The id a sign-in prompt and the settings switch pick the channel by.
    pub fn id(&self) -> String {
        match &self.page_id {
            Some(page) => format!("{}:{page}", self.authuser),
            None => self.authuser.to_string(),
        }
    }

    /// Whether this is the channel of `authuser` and `page_id`.
    pub fn is(&self, authuser: usize, page_id: Option<&str>) -> bool {
        self.authuser == authuser && self.page_id.as_deref() == page_id
    }

    pub fn choice(&self) -> AccountChoice {
        AccountChoice {
            id: self.id(),
            name: self.name.clone(),
            detail: self.detail.clone(),
        }
    }
}

pub async fn list(cookies: &str) -> Vec<Account> {
    let mut found: Vec<Account> = Vec::new();
    let mut seen = HashSet::new();
    for index in 0..LIMIT {
        let identities = match YtMusic::with_cookies(cookies)
            .as_user(index)
            .identities()
            .await
        {
            Ok(identities) => identities,
            Err(error) => {
                log::debug!("youtube: authuser {index} names no account: {error:#}");
                break;
            }
        };
        let known = found.len();
        for identity in identities {
            if seen.insert(identity.key()) {
                found.push(Account { index, identity });
            }
        }
        if found.len() == known {
            break;
        }
    }
    found
}

/// The kept channels brought up to date with `fresh`, what the account switcher of `authuser`
/// lists now. A channel another authuser already lists keeps its place, since every switcher can
/// name the channels of the other accounts too. A channel of `authuser` that `fresh` no longer
/// names is dropped only when `fresh` holds several, since a switcher that did not answer leaves
/// ytmusic naming the one profile in use.
pub fn refresh(kept: Vec<Channel>, authuser: usize, fresh: Vec<Channel>) -> Vec<Channel> {
    let answered = fresh.len() > 1;
    let mut channels: Vec<Channel> = kept
        .into_iter()
        .filter(|channel| {
            !answered
                || channel.authuser != authuser
                || fresh.iter().any(|new| new.key == channel.key)
        })
        .map(
            |channel| match fresh.iter().find(|new| new.key == channel.key) {
                Some(new) => Channel {
                    name: new.name.clone(),
                    detail: new.detail.clone(),
                    ..channel
                },
                None => channel,
            },
        )
        .collect();
    for new in fresh {
        let known = channels.iter().any(|channel| {
            channel.key == new.key || channel.is(new.authuser, new.page_id.as_deref())
        });
        if !known {
            channels.push(new);
        }
    }
    channels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(authuser: usize, page: Option<&str>, key: &str, name: &str) -> Channel {
        Channel {
            authuser,
            page_id: page.map(str::to_owned),
            key: key.to_owned(),
            name: name.to_owned(),
            detail: None,
        }
    }

    #[test]
    fn a_refresh_keeps_channels_another_authuser_lists() {
        let kept = vec![
            channel(0, None, "@me", "Me"),
            channel(0, Some("p1"), "p1", "Brand"),
            channel(1, None, "@work", "Work"),
        ];
        let fresh = vec![
            channel(0, None, "@me", "Me Renamed"),
            channel(0, None, "@work", "Work"),
            channel(0, Some("p2"), "p2", "New Brand"),
        ];
        let channels = refresh(kept, 0, fresh);
        let ids: Vec<(String, &str)> = channels
            .iter()
            .map(|channel| (channel.id(), channel.name.as_str()))
            .collect();
        assert_eq!(
            ids,
            [
                ("0".to_owned(), "Me Renamed"),
                ("1".to_owned(), "Work"),
                ("0:p2".to_owned(), "New Brand"),
            ]
        );
    }

    #[test]
    fn a_lone_fallback_profile_neither_prunes_nor_doubles_an_id() {
        let kept = vec![
            channel(0, None, "@me", "Me"),
            channel(0, Some("p1"), "p1", "Brand"),
        ];
        let fresh = vec![channel(0, None, "@brand", "Brand")];
        assert_eq!(refresh(kept.clone(), 0, fresh), kept);
    }
}
