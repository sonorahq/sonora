//! How equalizer profiles and device rules are stored and edited through `AppSettings`. Each
//! named profile is a file in the `equalizer` folder beside the settings, the unnamed one presets
//! load into lives in `state.sqlite`, and the rules and the choice of profile in the settings.
//! Every reader here is lenient, so a hand-edited mistake drops one value instead of making the
//! whole file unreadable.

use archive::equalizer::{DeviceRule, Profile, RuleDevice, Sound};
use gpui::{Context, SharedString};
use music::equalizer::{Curve, Preset, Tone};

use super::{AppSettings, SAVE_DELAY};

/// What reading the profiles again changed.
#[derive(Default)]
pub(super) struct ProfilesReload {
    pub changed: bool,
    /// Whether another profile or another curve plays now.
    pub playing: bool,
    pub retry: bool,
}

impl AppSettings {
    pub fn equalizer(&self) -> bool {
        self.values.equalizer.enabled
    }

    /// The curve of the profile that plays, with any filter out of range dropped. Flat when
    /// there is no profile.
    pub fn equalizer_curve(&self) -> Curve {
        self.profiles
            .get(self.equalizer_profile())
            .map_or_else(|| Preset::Flat.curve(), Profile::curve)
    }

    /// The curve profile `index` holds, with any filter out of range dropped.
    pub fn equalizer_profile_curve(&self, index: usize) -> Option<Curve> {
        self.profiles.get(index).map(Profile::curve)
    }

    pub fn set_equalizer(&mut self, on: bool, cx: &mut Context<Self>) {
        self.values.equalizer.enabled = on;
        self.schedule_save(cx);
    }

    /// Whether the output is limited under full scale while the equalizer is on.
    pub fn equalizer_limiter(&self) -> bool {
        self.values.equalizer.limiter
    }

    pub fn set_equalizer_limiter(&mut self, on: bool, cx: &mut Context<Self>) {
        self.values.equalizer.limiter = on;
        self.schedule_save(cx);
    }

    pub fn set_equalizer_advanced(&mut self, advanced: bool, cx: &mut Context<Self>) {
        self.state.equalizer_advanced = advanced;
        self.schedule_state_save(cx);
    }

    /// The names of the equalizer profiles in order, empty for the one Sonora made.
    pub fn equalizer_profiles(&self) -> impl Iterator<Item = &str> {
        self.profiles.iter().map(|profile| profile.name.as_str())
    }

    /// Which of `equalizer_profiles` plays: the one the settings name, else the first.
    pub fn equalizer_profile(&self) -> usize {
        self.profiles
            .iter()
            .position(|profile| profile.name == self.values.equalizer.profile)
            .unwrap_or(0)
    }

    pub fn equalizer_advanced(&self) -> bool {
        self.state.equalizer_advanced
    }

    /// The bass and treble laid over whichever sound plays.
    pub fn equalizer_tone(&self) -> Tone {
        Tone::new(self.values.equalizer.bass, self.values.equalizer.treble)
    }

    pub fn set_equalizer_tone(&mut self, tone: Tone, cx: &mut Context<Self>) {
        self.values.equalizer.bass = tone.bass();
        self.values.equalizer.treble = tone.treble();
        self.schedule_save(cx);
    }

    /// The name of the profile that plays, empty for the one Sonora made.
    pub fn equalizer_profile_name(&self) -> &str {
        self.profiles
            .get(self.equalizer_profile())
            .map_or("", |profile| profile.name.as_str())
    }

    /// Makes profile `index` the one that plays. An index past the end is ignored.
    pub fn select_equalizer_profile(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(profile) = self.profiles.get(index) {
            self.values.equalizer.profile = profile.name.clone();
            self.schedule_save(cx);
        }
    }

    /// Where the profile with no name sits, the one presets load into, if there is one.
    pub fn equalizer_scratch(&self) -> Option<usize> {
        self.profiles
            .iter()
            .position(|profile| profile.name.is_empty())
    }

    /// Makes the profile with no name the one that plays, adding it holding `curve` when there
    /// is none, so a preset never lands on a profile someone named.
    pub fn select_equalizer_scratch(&mut self, curve: &Curve, cx: &mut Context<Self>) {
        if self.equalizer_scratch().is_none() {
            self.profiles.push(Profile::of(curve));
        }
        self.values.equalizer.profile = String::new();
        self.store_profiles(cx);
    }

    /// Adds a profile after the others and makes it the one that plays. Its name is `name`
    /// trimmed, numbered when another profile shows it already. An empty name stays empty so
    /// the label is read at render, unless a profile with no name exists, which keeps that one
    /// the only one presets load into.
    pub fn add_equalizer_profile(&mut self, name: &str, curve: &Curve, cx: &mut Context<Self>) {
        let name = match (name.trim(), self.equalizer_scratch()) {
            ("", None) => String::new(),
            ("", Some(_)) => self.free_profile_name(&equalizer_profile_label(""), None),
            (name, _) => self.free_profile_name(name, None),
        };
        self.values.equalizer.profile = name.clone();
        self.profiles.push(Profile {
            name,
            ..Profile::of(curve)
        });
        self.store_profiles(cx);
    }

    /// Renames profile `index` to `name` trimmed, numbered when another profile shows it
    /// already, while it is still the profile named `from`. Returns false for an empty name.
    pub fn rename_equalizer_profile(
        &mut self,
        index: usize,
        from: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let Some(profile) = self.profiles.get(index) else {
            return true;
        };
        if profile.name != from || equalizer_profile_label(&profile.name) == name {
            return true;
        }
        let name = self.free_profile_name(name, Some(index));
        let old = std::mem::replace(&mut self.profiles[index].name, name.clone());
        let values = &mut self.values;
        if values.equalizer.profile == old {
            values.equalizer.profile = name.clone();
        }
        for rule in &mut values.equalizer.rules {
            if rule.sound == Sound::Profile(old.clone()) {
                rule.sound = Sound::Profile(name.clone());
            }
        }
        self.store_profiles(cx);
        true
    }

    /// Removes profile `index` and the rules that play it, unless it is the only one or no
    /// longer the profile named `name`. When it was the one playing, its neighbour plays.
    pub fn remove_equalizer_profile(&mut self, index: usize, name: &str, cx: &mut Context<Self>) {
        let named = self
            .profiles
            .get(index)
            .is_some_and(|profile| profile.name == name);
        if !named || self.profiles.len() < 2 {
            return;
        }
        let mut playing = self.equalizer_profile();
        self.profiles.remove(index);
        if index < playing {
            playing -= 1;
        }
        let playing = playing.min(self.profiles.len() - 1);
        self.values.equalizer.profile = self.profiles[playing].name.clone();
        if !name.is_empty() {
            let gone = Sound::Profile(name.to_owned());
            self.values
                .equalizer
                .rules
                .retain(|rule| rule.sound != gone);
        }
        self.store_profiles(cx);
    }

    /// `name`, or `name` with the lowest number after it that leaves it unlike every profile's
    /// shown name, profile `except` left out.
    fn free_profile_name(&self, name: &str, except: Option<usize>) -> String {
        let taken = |candidate: &str| {
            self.profiles.iter().enumerate().any(|(index, profile)| {
                Some(index) != except && equalizer_profile_label(&profile.name) == candidate
            })
        };
        (1..)
            .map(|number| match number {
                1 => name.to_owned(),
                number => format!("{name} {number}"),
            })
            .find(|candidate| !taken(candidate))
            .unwrap_or_else(|| name.to_owned())
    }

    /// Where the stored profile named `name` sits. An empty name finds nothing, since presets
    /// load into the unnamed profile rather than play it.
    pub fn equalizer_profile_named(&self, name: &str) -> Option<usize> {
        self.profiles
            .iter()
            .position(|profile| !name.is_empty() && profile.name == name)
    }

    /// The device rules in the order they show, the rule for every other device last.
    pub fn equalizer_rules(&self) -> &[DeviceRule] {
        &self.values.equalizer.rules
    }

    /// The rule output `id` goes by: its own, else the one for every other device. `None` when
    /// there is neither, so what plays stays.
    pub fn equalizer_rule_for_output(&self, id: &str) -> Option<&DeviceRule> {
        let rules = &self.values.equalizer.rules;
        rules
            .iter()
            .find(|rule| rule.device.id() == Some(id))
            .or_else(|| rules.iter().find(|rule| rule.device == RuleDevice::Other))
    }

    /// Adds `rule` in place of the rule its device had, else before the rule for every other
    /// device, which stays last.
    pub fn set_equalizer_rule(&mut self, rule: DeviceRule, cx: &mut Context<Self>) {
        let rules = &mut self.values.equalizer.rules;
        match rules
            .iter_mut()
            .find(|held| held.device.id() == rule.device.id())
        {
            Some(held) => *held = rule,
            None => {
                let at = rules
                    .iter()
                    .position(|held| held.device == RuleDevice::Other)
                    .unwrap_or(rules.len());
                rules.insert(at, rule);
            }
        }
        self.schedule_save(cx);
    }

    /// Removes the rule for `device`, if it has one.
    pub fn remove_equalizer_rule(&mut self, device: &RuleDevice, cx: &mut Context<Self>) {
        let rules = &mut self.values.equalizer.rules;
        let before = rules.len();
        rules.retain(|rule| rule.device.id() != device.id());
        if rules.len() < before {
            self.schedule_save(cx);
        }
    }

    /// Stores `curve` as the profile that plays, keeping its name.
    pub fn set_equalizer_curve(&mut self, curve: &Curve, cx: &mut Context<Self>) {
        let playing = self.equalizer_profile();
        match self.profiles.get_mut(playing) {
            Some(profile) => profile.store(curve),
            None => {
                self.values.equalizer.profile = String::new();
                self.profiles.push(Profile::of(curve));
            }
        }
        self.store_profiles(cx);
    }

    /// Saves the profiles after a change: the unnamed one with the runtime state, the named ones
    /// as files once the edits pause, and the settings for the choice and the rules.
    fn store_profiles(&mut self, cx: &mut Context<Self>) {
        self.state.equalizer_scratch = self.equalizer_scratch().map(|at| self.profiles[at].clone());
        self.schedule_state_save(cx);
        self.schedule_save(cx);
        self.save_profiles = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            this.update(cx, |this, _| this.sync_profiles()).ok();
        }));
    }

    /// Takes in what another program changed in the profiles folder. A device rule keeps a profile
    /// that is gone, so it works again when a file only moved aside for a moment.
    pub(super) fn reload_profiles(&mut self) -> ProfilesReload {
        let playing = self.equalizer_profile_name().to_owned();
        let curve = self.equalizer_curve();
        let directory = super::profiles_path(&self.path);
        let reload = self.profile_files.reload(&directory, &mut self.profiles);
        if self.profiles.is_empty() {
            self.profiles.push(Profile::flat());
        }
        ProfilesReload {
            changed: reload.changed,
            playing: playing != self.equalizer_profile_name() || curve != self.equalizer_curve(),
            retry: reload.retry,
        }
    }

    /// Writes the named profiles that changed and removes the files of those that are gone.
    pub(super) fn sync_profiles(&mut self) {
        let directory = super::profiles_path(&self.path);
        if let Err(error) = self.profile_files.sync(&directory, &self.profiles) {
            log::error!("settings: cannot save equalizer profiles: {error:#}");
        }
    }
}

/// The name a profile shows: its stored name, or the interface's label for the empty one
/// Sonora made.
pub fn equalizer_profile_label(stored: &str) -> SharedString {
    match stored.is_empty() {
        true => i18n::t!("equalizer-profile-default"),
        false => SharedString::from(stored.to_owned()),
    }
}
