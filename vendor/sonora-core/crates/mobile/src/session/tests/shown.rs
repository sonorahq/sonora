//! Which account is on show, and what counts as a switch.

use super::*;

/// A service with one account and nothing else, for tests that need several.
struct Named(&'static str, AtomicBool);

#[async_trait]
impl MusicProvider for Named {
    fn name(&self) -> &'static str {
        self.0
    }
    fn slug(&self) -> &'static str {
        self.0
    }
    fn sign_in_options(&self) -> Vec<SignIn> {
        vec![SignIn::Default]
    }
    fn stored(&self) -> bool {
        self.1.load(Ordering::Relaxed)
    }
    async fn restore(&self) -> Result<Option<ProviderSession>> {
        anyhow::bail!("error sending request")
    }
    async fn sign_in(
        &self,
        _: SignIn,
        _: music::PromptSink,
        _: music::InputSource,
    ) -> Result<ProviderSession> {
        anyhow::bail!("not in this test")
    }
    fn sign_out(&self) {
        self.1.store(false, Ordering::Relaxed);
    }
}

fn signed(slug: &str, profile: &str) -> Signed {
    Signed {
        api: Arc::new(NoCatalogue::default()),
        playback: Arc::new(Mute),
        shape: Shape::Saved,
        features: Features::default(),
        account: Account {
            slug: slug.into(),
            kind: slug.into(),
            service: slug.into(),
            name: profile.into(),
            avatar: None,
            profile: Some(profile.into()),
            page: None,
            authenticated: true,
            away: false,
            opening: false,
            catalog: false,
            downloads: false,
        },
        person: "Ada".into(),
    }
}

/// Three services, with somebody signed in to each of `there`.
fn accounts(there: &[&str]) -> Accounts {
    let services = ["one", "two", "three"]
        .map(|slug| Arc::new(Named(slug, true.into())) as Arc<dyn MusicProvider>);
    let accounts = Accounts::of(services.into());
    for slug in there {
        accounts.put(slug, signed(slug, "ada"));
    }
    accounts
}

/// Signs `profile` in to `slug` and says whether that was a switch.
fn sign_in(accounts: &Accounts, slug: &str, profile: &str) -> bool {
    let before = accounts.before(slug);
    accounts.put(slug, signed(slug, profile));
    accounts.arrive(slug, before)
}

fn show(accounts: &Accounts, slug: &str) -> bool {
    accounts.show(Some(slug.into()))
}

#[test]
fn only_another_account_is_a_switch() {
    let accounts = accounts(&["one", "two"]);
    assert!(!show(&accounts, "one"), "the first choice of a launch");
    assert!(!show(&accounts, "one"));
    assert!(show(&accounts, "two"));
    assert!(show(&accounts, "one"));
}

#[test]
fn the_account_shown_in_place_of_a_lost_one_is_on_show_already() {
    let accounts = accounts(&["two", "three"]);
    show(&accounts, "one");
    assert!(!show(&accounts, "two"));
    assert!(show(&accounts, "three"));
}

#[test]
fn a_sign_in_to_another_account_is_a_switch() {
    let accounts = accounts(&[]);
    assert!(!sign_in(&accounts, "one", "ada"), "nobody was signed in");
    assert!(!sign_in(&accounts, "one", "ada"), "the same listener again");
    assert!(sign_in(&accounts, "one", "bob"));
    assert!(sign_in(&accounts, "two", "ada"));
    assert!(!show(&accounts, "two"), "the sign-in put it on show");
    // The chosen account that lapsed and is signed in to again, with another shown meanwhile.
    held(&accounts.signed).remove("two");
    assert!(!sign_in(&accounts, "two", "ada"));
    // The only account lapsed, and another one takes over.
    held(&accounts.signed).clear();
    assert!(sign_in(&accounts, "three", "ada"));
}

#[test]
fn signing_out_of_the_account_on_show_leaves_it() {
    let accounts = accounts(&["one", "two", "three"]);
    show(&accounts, "one");
    assert!(!accounts.part("two"));
    assert!(accounts.part("one"));
    accounts.sign_out("one");
    assert!(
        !show(&accounts, "two"),
        "the music stopped with the sign-out"
    );
    assert!(show(&accounts, "three"));
}

#[tokio::test]
async fn an_account_that_comes_back_is_no_switch() {
    let service = Scripted::new([Reply::Offline, Reply::Session]);
    let (accounts, _) = watched(&service);
    accounts.expect_kept();
    assert!(!show(&accounts, "scripted"));
    accounts.restore("scripted").await.unwrap();
    accounts.renew("scripted").await;
    assert!(!show(&accounts, "scripted"));
    assert_eq!(accounts.shown().as_deref(), Some("scripted"));
}

/// An account of `slug` with a service that can do what `features` holds.
fn able(slug: &str, features: Features) -> Signed {
    Signed {
        features,
        ..signed(slug, "ada")
    }
}

#[test]
fn the_settings_are_those_of_the_account_on_show() {
    use music::features::{Keeps, Qualities, Transcodes};
    use music::{Encoding, Offer, Quality};
    const LEVELS: [Offer; 2] = [
        Offer {
            quality: Quality::High,
            encoding: Encoding::Aac { kbps: 256 },
            up_to: false,
        },
        Offer {
            quality: Quality::Low,
            encoding: Encoding::Aac { kbps: 96 },
            up_to: false,
        },
    ];
    let services = ["tidal", "subsonic", "apple", "deezer"];
    let services =
        services.map(|slug| Arc::new(Named(slug, true.into())) as Arc<dyn MusicProvider>);
    let accounts = Accounts::of(services.into());
    accounts.put(
        "tidal",
        able(
            "tidal",
            Features::default().fact(Qualities(&LEVELS)).fact(Keeps),
        ),
    );
    accounts.put(
        "subsonic",
        able("subsonic", Features::default().fact(Transcodes).fact(Keeps)),
    );
    accounts.put(
        "apple",
        able(
            "apple",
            Features::default().fact(Qualities(&LEVELS)).fact(Keeps),
        ),
    );
    accounts.put(
        "deezer",
        able("deezer", Features::default().fact(Qualities(&LEVELS[..1]))),
    );
    let of = |slug: &str| {
        show(&accounts, slug);
        crate::settings::preferences(&accounts)
    };

    let tidal = of("tidal");
    let stream = tidal.stream.expect("levels to choose from");
    assert_eq!(
        (&*stream.kind, stream.offers.len(), stream.converts),
        ("tidal", 2, false)
    );
    assert!(tidal.normalisation.is_some() && tidal.gapless.is_some() && tidal.equalizer.is_some());
    assert!(tidal.keeps_played && tidal.sponsorblock.is_none() && tidal.block_ai.is_none());
    assert_eq!(
        (tidal.service.as_deref(), tidal.scrobbles),
        (Some("tidal"), Some(true))
    );

    let subsonic = of("subsonic").stream.expect("formats to choose from");
    assert!(subsonic.kind == "subsonic" && subsonic.converts && subsonic.offers.is_empty());

    let apple = of("apple");
    assert!(apple.normalisation.is_none() && apple.gapless.is_none() && apple.equalizer.is_none());
    assert!(
        apple.stream.is_none() && !apple.keeps_played,
        "Apple's players decide all of that"
    );

    let deezer = of("deezer");
    assert_eq!(
        deezer.stream.expect("the one level there is").offers.len(),
        1
    );
    assert!(!deezer.keeps_played);
}
