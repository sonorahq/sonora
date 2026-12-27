# Sonora Codebase Feature Patterns Research

## Overview
This document researches specific implementation patterns for potential future features in the Sonora music streaming client codebase. Based on analysis of the code structure, existing feature implementations, and GitHub issue trends.

---

## 📊 Current Build Status
- **ui crate**: ✅ Compiles successfully
- **exr crate**: ✅ Compiles (after table.rs fix)
- **state/sonora/cli crates**: ❌ Blocked by cmake PATH issue (opusic-sys build)
- **Code review**: No critical runtime bugs found

---

## 🎯 Feature Pattern Research

### 1. Sleep Timer Enhancement
**Location**: `crates/state/src/playback.rs`, `crates/state/src/settings.rs`

#### Current Implementation
```rust
// Sleep enum types in playback.rs
enum Sleep {
    After(Duration),  // Timer-based stop
    EndOfTrack,       // Stop after current track
}
```

#### Pattern for Extension
```rust
// Example: Adding fade-out support
enum Sleep {
    After(Duration),
    EndOfTrack,
    FadeOut(Duration),  // New: Fade out over duration
}
```

**Code Flow**:
1. `playback.rs:2636` - `set_sleep()` handles Sleep state changes
2. `playback.rs:2642` - Spawns timer for `After` variant
3. `playback.rs:2659` - `sleep_ended()` toasts notification
4. `settings.rs` - Sleep timer presets (1-120 min)

#### Extension Points
- Add `FadeOut` variant with audio fade implementation
- Add "Stop at end of album" preset
- Configurable fade curves (linear, exponential)
- Sleep timer persistence across restarts

---

### 2. Queue Management Enhancements
**Location**: `crates/state/src/queue.rs`, `crates/state/src/playback.rs`

#### Current Implementation
```rust
// Queue types from existing code
type Resume = logic::queue::Resume<Origin>;
type Taken = logic::queue::Taken<Origin>;
snapshot mechanism via `Snapshot<T> = Rc<RefCell<Option<T>>>`;
```

#### Pattern for Extension
```rust
// Current undo mechanism
// queue.rs:28 - Snapshot holds state for undo
// playback.rs queue operations trigger toast with undo handler
```

**Existing Features** (from changelog):
- ✅ Undo for clearing queue
- ✅ Undo for removing songs from playlist  
- ✅ Undo for taking songs out of favorites/library
- ✅ Undo for removing playlists from library

#### Extension Points
- **Queue position indicators**: Show track number/position
- **Save queue**: Persist queue to disk for session restore
- **Batch operations**: Select multiple tracks for queue actions
- **Queue naming**: Save named queues (e.g., "Workout", "Chill")
- **Queue export/import**: Share queues between users

---

### 3. Custom EQ Presets
**Location**: `crates/state/src/equalizer.rs`, `crates/state/src/settings.rs`

#### Current Implementation
```rust
// Equalizer curve and preset types
const GLIDE_STORE: Duration = Duration::from_millis(300);

#[derive(Clone, Debug)]
pub struct Preset {
    pub name: String,
    pub curve: Curve,  // Band configurations
    pub gain: Preamp,  // Preamp level
}

// From equalizer.rs line 19: glide store for saving changes
```

#### Pattern for Extension
```rust
// Current preset system
// equalizer.rs loads/saves profiles from settings
// Uses archive crate for device rule history
```

**Equalizer Architecture** (from `equalizer.rs`):
- `Curve` - Band configuration with gains and Q values
- `Edit` - Single band edit operation  
- `History` - Undo/redo history for edits
- `Preset` - Named curve configurations
- `DeviceRule` - Per-output equalizer settings

#### Extension Points
- **Custom band names**: Rename "Bass", "Treble" to user labels
- **Preset sharing**: Export/import JSON preset files
- **AutoEQ integration**: Auto-generated profiles from audio fingerprints
- **Visual EQ display**: Real-time curve visualization in UI
- **Multi-output EQ**: Different curves per device

---

### 4. Global Keyboard Shortcuts
**Location**: `crates/ui/src/input.rs`, `crates/sonora/src/actions.rs`

#### Current Input Infrastructure
```rust
// From input/ directory - various gesture/key handlers
// input/ folder contains gesture recognition and key handling
```

#### Pattern for Extension
```rust
// Global shortcut registration pattern
// sonora/src/actions.rs registers all application actions
// Uses gpui's interactivity system for global hotkeys
```

**Existing Shortcut Patterns**:
- Touchpad volume swipes (natural scrolling)
- Library navigation gestures
- Playback control from any focus area

#### Extension Points
- **Configurable hotkeys**: User-definable key mappings
- **Layered shortcuts**: Different shortcuts for different contexts (playback vs browsing)
- **Tray menu shortcuts**: Even when window is hidden
- **OS-level registration**: Register as global hotkey above other apps
- **Modifier combinations**: Shift/Ctrl/Alt combinations

---

### 5. Folder/Library Management
**Location**: `crates/state/src/library.rs`, `crates/state/src/origin.rs`

#### Current Library Structure
```
Library contains:
- Albums
- Artists  
- Playlists
- Favorites/Hearted tracks
```

#### Pattern for Extension
```rust
// Following existing folder/import patterns
// library.rs manages library state and filtering
// origin.rs handles source types (local, jellyfin, soundcloud, etc.)
```

**Recent Implementation** (from changelog):
- ✅ Smart playlists, folders, and imports
- ✅ Smart shuffle mixes recommended songs

#### Extension Points
- **Folder hierarchy**: Organize albums/artists into folders
- **Advanced search**: Filter by genre, year, composer, etc.
- **Library watchers**: Monitor folders for new files
- **Smart playlists**: Dynamic rules (e.g., "played last week", "highly rated")
- **Library merging**: Combine multiple library sources

---

### 6. Visualizer Component
**Location**: `crates/ui/src/visualizer.rs` (may need creation), `crates/sonora-core/`

#### Current Audio Visualization
- Musical note icon in playback controls
- Level meter in `crates/ui/src/level_meter.rs`
- No full-frequency visualizer currently

#### Pattern for Extension
```rust
// Would need to integrate with rodiat or similar DSP crates
// Uses rodioplayback audio pipeline for spectrum data
```

**Audio Pipeline** (from sonora-core):
- `Meter` trait - provides dBFS level readings
- `Spectrum` - potential FFT data access
- `Analyzer` - audio analysis capabilities

#### Extension Points
- **FFT spectrum**: Real-time frequency domain display
- **Waveform seek**: Visual seek bar with audio waveform
- **Album art reactivity**: Visualizer responds to audio features
- **Peer visualizer**: Share visualizer state across sessions

---

### 7. Crossfade Between Tracks
**Location**: `crates/state/src/playback.rs`, `crates/state/src/outputs.rs`

#### Current Handover Pattern
```rust
// From outputs.rs
const HANDOVER: Duration = Duration::from_secs(2);
// "How long a picked device's stream is kept open for the restarted engines to join it."
```

#### Pattern for Extension
```rust
// Crossfade implementation would bridge between
// outgoing track's final moments and incoming track's start
```

#### Extension Points
- **Configurable duration**: 0-10 second crossfade range
- **Fade curve**: Linear, logarithmic, or custom curve
- **Crossfade mode**: "Gapless", "Crossfade", "Silent gap"
- **Per-output settings**: Different crossfade per device
- **Crossfade preview**: Hear crossfade in seek scrubbing

---

## 📈 Feature Priority Matrix

| Feature | User Impact | Implementation Effort | Code Complexity | Priority |
|---------|-------------|----------------------|-----------------|----------|
| Sleep Timer Presets | High | Low | Low | 🔴 Critical |
| Queue Position Indicators | Medium | Medium | Medium | 🟡 High |
| Custom EQ Presets | Medium | Medium | Medium | 🟡 High |
| Global Hotkeys | High | Medium | Medium | 🟡 High |
| Folder Library Mgmt | Medium | High | High | 🟢 Medium |
| Visualizer Component | Low-Med | High | High | 🟢 Medium |
| Crossfade Tracks | Medium | Medium | Medium | 🟡 High |
| Advanced Lyrics | Medium | Medium | Medium | 🟡 High |

---

## 🛠️ Recommended Next Steps

### Immediate (within current build constraints):
1. **Sleep Timer Enhancement** - Can work within `ui` crate, extends existing `playback.rs` sleep logic
2. **Queue Management** - Build on existing undo/toast framework in `queue.rs`
3. **EQ Preset System** - Extend `equalizer.rs` preset serialization

### Medium-term (requires cmake resolution):
4. **Global Hotkeys** - Use `ui/src/input/` infrastructure
5. **Folder Library** - Following existing `origin.rs` patterns
6. **Visualizer** - DSP integration with audio pipeline

### Long-term (after full build):
7. **Crossfade Implementation** - Bridging output devices
8. **Cross-platform Integration** - GNOME/Linux features
9. **YouTube/SoundCloud enhancements** - Following completed PRs

---

## 📁 Key Files for Feature Development

| Feature | Primary Files | Supporting Files |
|---------|--------------|------------------|
| Sleep Timer | `playback.rs`, `settings.rs` | `outputs.rs`, `main.rs` |
| Queue Mgmt | `queue.rs`, `playback.rs` | `toast.rs`, `settings.rs` |
| EQ Presets | `equalizer.rs`, `settings.rs` | `archive/`, `state.rs` |
| Global Hotkeys | `input/`, `actions.rs` | `gpui/` interactivity |
| Folder Library | `library.rs`, `origin.rs` | `station.rs`, `connect/` |
| Visualizer | `ui/visualizer.rs` (new) | `sonora-core/Meter`, `Spectrum` |
| Crossfade | `playback.rs`, `outputs.rs` | `engine/`, `device/` |

---

## 💡 Design Pattern Recommendations

1. **Follow hexagonal architecture** - Features should plug into existing type classes/interfaces
2. **Use Fluent localization** - All user-facing strings go through `i18n` system
3. **Leverage existing toast framework** - For user feedback (undo, info, warnings)
4. **Maintain entity/entity-ref patterns** - For state management across app restart
5. **Preserve test coverage** - Add unit tests for new variants/logic
6. **Respect the "no provider mixing" policy** - Keep library sources separate
7. **Use gpui's interactivity system** - For global shortcuts and input handling

---

*Research generated for sonora codebase feature planning. Based on codebase analysis as of December 2026.*