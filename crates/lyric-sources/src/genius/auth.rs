//! Genius's authorization code flow. The browser brings a one-use code back to the
//! loopback listener. Only the resulting user token survives linking.

use std::time::Duration;

use anyhow::{Context as _, Result};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use music::AnnotationAccount;
use reqwest::Url;
use ring::rand::{SecureRandom as _, SystemRandom};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpListener;
use tokio::time::timeout;

use super::{Genius, WAIT};

pub(super) const REDIRECT: &str = "http://127.0.0.1:43821/genius";
const AUTHORIZE: &str = "https://api.genius.com/oauth/authorize";
const TOKEN: &str = "https://api.genius.com/oauth/token";
const SIGN_IN: Duration = Duration::from_secs(300);

#[derive(Deserialize)]
struct Token {
    access_token: String,
}

#[derive(Deserialize)]
struct Account {
    user: User,
}

#[derive(Deserialize)]
struct User {
    login: String,
}

impl Genius {
    /// Ask only for the scope needed to display the linked account's name.
    pub(super) async fn sign_in(
        &self,
        client_id: &str,
        secret: &str,
        return_message: &str,
    ) -> Result<AnnotationAccount> {
        let mut bytes = [0; 32];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| anyhow::anyhow!("cannot generate OAuth state"))?;
        let state = URL_SAFE_NO_PAD.encode(bytes);
        let redirect = Url::parse(REDIRECT)?;
        let listener = TcpListener::bind(redirect.socket_addrs(|| None)?.as_slice())
            .await
            .context("cannot listen for the Genius callback")?;
        let url = Url::parse_with_params(
            AUTHORIZE,
            [
                ("client_id", client_id),
                ("redirect_uri", REDIRECT),
                ("response_type", "code"),
                ("scope", "me"),
                ("state", &state),
            ],
        )?;
        open::that_in_background(url.as_str());
        let code = timeout(SIGN_IN, callback(listener, &state, return_message))
            .await
            .context("timed out waiting for Genius")??;
        let token = self
            .http
            .post(TOKEN)
            .timeout(WAIT)
            .form(&[
                ("client_id", client_id),
                ("client_secret", secret),
                ("redirect_uri", REDIRECT),
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("response_type", "code"),
            ])
            .send()
            .await?
            .error_for_status()?
            .json::<Token>()
            .await?
            .access_token;
        let account: Account = self.get("account", &token, &[]).await?;
        Ok(AnnotationAccount {
            name: account.user.login,
            token,
        })
    }
}

/// Ignore unrelated requests, including browser preconnects. No request text is logged.
async fn callback(listener: TcpListener, state: &str, message: &str) -> Result<String> {
    loop {
        let (mut socket, _) = listener.accept().await?;
        let mut line = String::new();
        let mut reader = BufReader::new((&mut socket).take(8192));
        if !matches!(
            timeout(Duration::from_secs(2), reader.read_line(&mut line)).await,
            Ok(Ok(_))
        ) {
            continue;
        }
        let Some(result) = callback_code(&line, state) else {
            continue;
        };
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{message}",
            message.len()
        );
        socket.write_all(response.as_bytes()).await.ok();
        return result;
    }
}

/// Only a response to this sign-in may finish it, including a refusal.
fn callback_code(line: &str, state: &str) -> Option<Result<String>> {
    let path = line.strip_prefix("GET ")?.split_ascii_whitespace().next()?;
    let redirect = Url::parse(REDIRECT).ok()?;
    let query = path.strip_prefix(redirect.path())?.strip_prefix('?')?;
    let mut callback = redirect;
    callback.set_query(Some(query));
    let value = |key| {
        callback
            .query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    if value("state").as_deref() != Some(state) {
        return None;
    }
    Some(match value("code") {
        Some(code) if !code.is_empty() && value("error").is_none() => Ok(code),
        _ => Err(anyhow::anyhow!("Genius authorization declined")),
    })
}

#[cfg(test)]
mod tests {
    use super::callback_code;

    #[test]
    fn only_a_matching_callback_can_end_sign_in() {
        let read = |line| callback_code(line, "fresh");
        assert!(read("GET /genius?code=old&state=old HTTP/1.1").is_none());
        assert!(read("GET /genius?code=injected HTTP/1.1").is_none());
        assert!(read("GET /other?state=fresh&code=ok HTTP/1.1").is_none());
        assert!(
            read("GET /genius?error=denied&state=fresh HTTP/1.1")
                .unwrap()
                .is_err()
        );
        assert_eq!(
            read("GET /genius?state=fresh&code=a%2Bb HTTP/1.1")
                .unwrap()
                .unwrap(),
            "a+b"
        );
    }
}
