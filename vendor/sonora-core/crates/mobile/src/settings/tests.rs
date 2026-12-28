//! What the settings answer, and that they are still there after a launch.

use super::*;

fn file(name: &str) -> PathBuf {
    let file = std::env::temp_dir().join(format!(
        "sonora-settings-{name}-{}.json",
        std::process::id()
    ));
    std::fs::remove_file(&file).ok();
    file
}

/// The same settings as a launch after this one reads them.
fn again(settings: &Settings, file: &std::path::Path) -> Settings {
    settings.settle();
    Settings::open(file.to_owned())
}

#[test]
fn a_first_launch_has_the_desktops_defaults() {
    let settings = Settings::open(file("defaults"));
    let tuning = settings.tuning("tidal");
    assert!(!tuning.normalisation);
    assert_eq!(tuning.ask, Ask::default());
    assert!(!settings.sound().on && !settings.sound().limiter);
    assert_eq!(settings.sound().preset, Some(EqualizerPreset::Flat));
    let lyrics = settings.lyrics();
    assert!(lyrics.on && lyrics.karaoke && lyrics.worded_first);
    let read = WritingSystem::ALL.map(|system| lyrics.reading.scripts.contains(system.into()));
    assert_eq!(read, [true, true, true, false, false, false, false]);
    settings.read(|Values { lyrics, .. }| {
        assert!(lyrics.blur && lyrics.scroll_plain && lyrics.scale == 100)
    });
    assert!(tuning.gapless);
    assert_eq!(
        lyrics.sources,
        [
            "Subsonic",
            "Jellyfin",
            "Plex",
            "Unison",
            "Apple Music",
            "Spotify",
            "YouTube Music",
            "LrcLib"
        ]
    );
    assert!(settings.scrobbles("tidal") && settings.scrobbling_on("lastfm"));
}

#[test]
fn a_damaged_file_gives_the_defaults() {
    let file = file("damaged");
    std::fs::write(&file, "{\"playback\": 3").unwrap();
    assert_eq!(Settings::open(file).read(Values::clone), Values::default());
}

#[test]
fn a_file_of_the_first_version_is_still_read_and_a_bad_part_leaves_the_rest() {
    let first = r#"{
        "playback":{"normalisation":true,"sponsorblock":true,"skip_ai_music":true},
        "streams":{"tidal":{"wifi":{"quality":"low","format":null,"bitrate":null},
            "mobile":{"quality":"hires","format":"opus","bitrate":128}}},
        "equalizer":{"enabled":true,"limiter":true,"gains":[1,0,0,0,0,0,0,0,0,0],"drawn":null,"bass":2,"treble":-1},
        "lyrics":{"sources":["LrcLib"],"priority":["LrcLib"],"prefer_word_synced":false},
        "scrobbling":{"off":["lastfm"],"skip_providers":["tidal"]}}"#;
    let check = |settings: &Settings| {
        assert!(
            settings.skips_sections()
                && settings.blocks_ai()
                && settings.tuning("tidal").normalisation
        );
        settings.meter(true);
        let transcode = Transcode {
            codec: Some(Codec::Opus),
            bitrate: Some(128),
        };
        assert_eq!(
            settings.tuning("tidal").ask,
            Ask {
                quality: Quality::HiRes,
                transcode
            }
        );
        assert_eq!(settings.lasting("tidal").quality, Quality::Low);
        let lyrics = settings.lyrics();
        assert_eq!(
            (lyrics.sources, lyrics.worded_first),
            (vec!["LrcLib".to_owned()], false)
        );
        assert!(
            lyrics.on && lyrics.karaoke && lyrics.reading.scripts != Scripts::NONE,
            "what came later has its default"
        );
        assert!(settings.tuning("tidal").gapless);
        assert!(!settings.scrobbles("tidal") && !settings.scrobbling_on("lastfm"));
    };
    let file = file("first");
    std::fs::write(&file, first).unwrap();
    let settings = Settings::open(file.clone());
    check(&settings);
    let sound = settings.sound();
    assert_eq!(
        (
            sound.on,
            sound.limiter,
            sound.gains[0],
            sound.bass,
            sound.treble
        ),
        (true, true, 1., 2., -1.)
    );

    std::fs::write(&file, first.replace("[1,0,", "[1,")).unwrap();
    let settings = Settings::open(file);
    check(&settings);
    assert!(!settings.sound().on);
}

#[test]
fn each_network_streams_as_it_was_set() {
    let file = file("networks");
    let settings = Settings::open(file.clone());
    let low = Ask {
        quality: Quality::Low,
        transcode: Transcode::default(),
    };
    let opus = Ask {
        quality: Quality::HiRes,
        transcode: Transcode {
            codec: Some(Codec::Opus),
            bitrate: Some(128),
        },
    };
    settings.set_stream("tidal", StreamNetwork::Mobile, low);
    settings.set_stream("subsonic", StreamNetwork::Mobile, opus);
    let settings = again(&settings, &file);
    assert_eq!(settings.tuning("tidal").ask, Ask::default());
    assert!(settings.meter(true) && !settings.meter(true));
    assert_eq!(settings.tuning("tidal").ask, low);
    assert_eq!(settings.tuning("subsonic-19a3f2b1c4d").ask, opus);
    assert_eq!(settings.tuning("deezer").ask.quality, Quality::High);
}

#[test]
fn apples_player_is_never_told_anything() {
    let settings = Settings::open(file("apple"));
    settings.change(|values| values.playback.normalisation = true);
    settings.meter(true);
    assert_eq!(settings.tuning("apple"), Tuning::default());
    assert!(settings.tuning("tidal").normalisation);
}

#[test]
fn a_drawn_curve_outlives_a_preset_and_a_launch() {
    let file = file("curve");
    let settings = Settings::open(file.clone());
    let drawn: Bands = std::array::from_fn(|band| band as f64 - 4.);
    settings.equalize(true, |equalizer| {
        (equalizer.gains, equalizer.drawn) = (drawn, Some(drawn))
    });
    assert_eq!(settings.sound().preset, None);
    settings.equalize(true, |equalizer| {
        equalizer.gains = gains(Preset::Rock);
        equalizer.enabled = true;
    });
    let settings = again(&settings, &file);
    let sound = settings.sound();
    assert_eq!(
        (sound.preset, sound.on, sound.drawn),
        (Some(EqualizerPreset::Rock), true, true)
    );
    assert_eq!(settings.held().values.equalizer.drawn, Some(drawn));
}

#[test]
fn every_preset_is_recognized_after_it_is_picked() {
    let settings = Settings::open(file("presets"));
    for preset in Preset::ALL {
        settings.equalize(true, |equalizer| equalizer.gains = gains(preset));
        assert_eq!(settings.sound().preset, Some(preset.into()));
    }
}

#[test]
fn the_engines_hear_a_curve_before_it_is_kept() {
    let file = file("glide");
    let settings = Settings::open(file.clone());
    let heard = settings.sound().response;
    settings.equalize(false, |equalizer| {
        equalizer.gains[5] = 9.;
        equalizer.enabled = true;
    });
    assert_ne!(settings.sound().response, heard);
    assert_eq!(again(&settings, &file).sound().gains[5], 0.);
}

#[test]
fn a_lyrics_source_moves_among_those_that_are_on() {
    let file = file("lyrics");
    let settings = Settings::open(file.clone());
    for name in ["Subsonic", "Jellyfin", "Plex"] {
        settings.change(|values| mark(&mut values.lyrics.sources, name, false));
    }
    // Spotify stays out of sight, so the gaps are counted without it.
    settings.place_lyrics("LrcLib", 1, |name| name != "Spotify");
    let settings = again(&settings, &file);
    assert_eq!(
        settings.lyrics().sources,
        [
            "Unison",
            "LrcLib",
            "Spotify",
            "Apple Music",
            "YouTube Music"
        ]
    );
    settings.place_lyrics("Unison", 4, |name| name != "Spotify");
    assert_eq!(
        settings.lyrics().sources,
        [
            "LrcLib",
            "Apple Music",
            "Spotify",
            "YouTube Music",
            "Unison"
        ]
    );
}

#[test]
fn a_kept_order_takes_in_the_sources_it_does_not_know() {
    let kept = ["LrcLib", "Gone", "Unison", "LrcLib"].map(str::to_owned);
    let order = ranked(&kept);
    assert_eq!(order.len(), LYRICS_SOURCES.len());
    assert!(!order.contains(&"Gone".to_owned()));
    let at = |name: &str| order.iter().position(|held| held == name).unwrap();
    assert!(at("LrcLib") < at("Unison") && at("Unison") < at("Apple Music"));
}

#[test]
fn the_lyrics_grow_and_shrink_within_the_desktops_limits() {
    let file = file("scale");
    let settings = Settings::open(file.clone());
    let scale = |settings: &Settings| settings.read(|values| values.lyrics.scale);
    settings.step_lyrics(true);
    assert_eq!(scale(&again(&settings, &file)), 110);
    (0..20).for_each(|_| settings.step_lyrics(true));
    assert_eq!(scale(&settings), 200);
    (0..20).for_each(|_| settings.step_lyrics(false));
    assert_eq!(scale(&settings), 60);
}

#[test]
fn a_choice_of_writing_systems_outlives_a_launch_and_the_switch_over_it() {
    let file = file("systems");
    let settings = Settings::open(file.clone());
    settings.change(|values| *values.lyrics.romanization.of(WritingSystem::Greek) = true);
    settings.change(|values| values.lyrics.romanized = false);
    let settings = again(&settings, &file);
    assert_eq!(settings.lyrics().reading.scripts, Scripts::NONE);
    settings.change(|values| values.lyrics.romanized = true);
    let scripts = settings.lyrics().reading.scripts;
    assert!(
        scripts.contains(music::WritingSystem::Greek)
            && !scripts.contains(music::WritingSystem::Cyrillic)
    );
}
