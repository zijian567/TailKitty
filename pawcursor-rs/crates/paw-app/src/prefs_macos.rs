//! macOS Native U2 Preferences Window (RFC v2.1 Clause F4):
//! - Pure AppKit controls (`NSWindow`, `NSSlider`, `NSButton`, `NSTextField`, `NSImageView`)
//!   giving native macOS CJK typography, IME, Dark/Light mode, VoiceOver, and Retina HiDPI.
//! - Local `tiny-skia` live pet preview & accessible coat/eye swatch preset buttons.
//! - Strict zero-leak teardown on close: detaches delegate, disconnects every target/action, clears
//!   `NSImageView` images, removes subviews, closes window, and drops `Retained<NSWindow>`.

use crate::prefs_shared::{
    apply_prefs_delta, coat_swatches, compute_workarea_window_fit, render_prefs_pet_preview, render_swatch_tile,
    sound_group_titles, PrefsDelta, PrefsEvent, SoundLabel, SoundPreview, SoundSample, StampedPrefsEvent,
    WorkAreaFit, COAT_SWATCHES, PREVIEW_SIZE_LOGICAL, SWATCH_SIZE_LOGICAL,
};
use crate::tray::sound_menu::SoundMenu;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBackingStoreType, NSBezelStyle, NSButton, NSButtonType,
    NSColor, NSControl, NSControlSize, NSControlStateValueOff, NSControlStateValueOn, NSFont,
    NSImage, NSImageScaling,
    NSImageView, NSScreen, NSSegmentDistribution, NSSegmentedControl, NSSlider, NSTextField, NSWindow,
    NSWindowAnimationBehavior, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider,
    CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
};
use objc2_foundation::{
    NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
};
use paw_core::controller::SoundGroup;
use paw_core::species::SPECIES;
use paw_core::types::PetSettings;
use paw_render::sticker::StickerRenderer;
use paw_render::CpuFrameBuffer;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Tracks live `PawPrefsHandler` Objective-C instances (incremented in `new`, decremented inside
/// `TargetIvars::drop` when Objective-C `-[PawPrefsHandler dealloc]` runs) so the U2 leak benchmark
/// can directly prove zero Objective-C retain cycles.
static LIVE_PREFS_HANDLERS: AtomicUsize = AtomicUsize::new(0);

pub fn live_prefs_handler_count() -> usize {
    LIVE_PREFS_HANDLERS.load(Ordering::Acquire)
}

const TAG_SIZE: isize = 101;
const TAG_SOUND_ENABLED: isize = 102;
const TAG_VOLUME: isize = 103;
const TAG_PAUSED: isize = 104;
const TAG_FOLLOW_SPEED: isize = 105;
const TAG_FOLLOW_DIST: isize = 106;
const TAG_SLEEP_SEC: isize = 107;
const TAG_POINTER_DOT: isize = 108;
const TAG_LANG_ZH: isize = 109;
const TAG_RESET_DEFAULTS: isize = 111;
const TAG_INTERACTION_SOUND: isize = 112;
const TAG_CHARACTER_SOUND: isize = 113;
const TAG_LANG_EN: isize = 114;
const TAG_INTERACTION_VOLUME: isize = 115;
const TAG_CHARACTER_VOLUME: isize = 116;
const TAG_SPECIES: isize = 117;
const TAG_MASTER_VOLUME_LABEL: isize = 118;
const TAG_SAMPLE_BASE: isize = 120;
const TAG_ITEM_SWITCH_BASE: isize = 130;
const TAG_ITEM_VOLUME_BASE: isize = 140;
const TAG_SWATCH_BASE: isize = 200;

fn sample_index(sample: SoundSample) -> usize {
    SoundSample::ALL
        .iter()
        .position(|item| *item == sample)
        .expect("SoundSample::ALL covers every sound")
}

fn item_title(settings: &PetSettings, sample: SoundSample) -> String {
    let label = sample.label(settings.language == "zh");
    let percent = (settings.sound(sample).volume * 100.0).round() as u32;
    format!("{label} {percent}%")
}

enum VolumeTarget {
    Master,
    Group(SoundGroup),
    Item(SoundSample),
}

impl VolumeTarget {
    fn level(&self, settings: &PetSettings) -> f64 {
        match *self {
            Self::Master => settings.volume,
            Self::Group(SoundGroup::Interaction) => settings.interaction_volume,
            Self::Group(SoundGroup::Character) => settings.character_volume,
            Self::Item(sample) => settings.sound(sample).volume,
        }
    }

    fn preview(self, settings: &PetSettings, preview: &mut SoundPreview) -> (isize, String) {
        match self {
            Self::Master => {
                preview.play(settings, None);
                (TAG_MASTER_VOLUME_LABEL, master_volume_title(settings))
            }
            Self::Group(group) => {
                preview.play(settings, Some(group));
                let [interaction, character] = sound_group_titles(settings);
                match group {
                    SoundGroup::Interaction => (TAG_INTERACTION_SOUND, interaction),
                    SoundGroup::Character => (TAG_CHARACTER_SOUND, character),
                }
            }
            Self::Item(sample) => {
                preview.play_item(settings, sample);
                let tag = TAG_ITEM_SWITCH_BASE + sample_index(sample) as isize;
                (tag, item_title(settings, sample))
            }
        }
    }
}

struct PrefsStateInner {
    settings: PetSettings,
    preview: SoundPreview,
    sound_menu: Option<SoundMenu>,
    events: VecDeque<StampedPrefsEvent>,
    closed: bool,
    needs_label_refresh: bool,
    needs_preview_refresh: bool,
}

struct TargetIvars {
    state: Rc<RefCell<PrefsStateInner>>,
}

impl Drop for TargetIvars {
    fn drop(&mut self) {
        LIVE_PREFS_HANDLERS.fetch_sub(1, Ordering::AcqRel);
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = TargetIvars]
    struct PawPrefsHandler;

    unsafe impl NSObjectProtocol for PawPrefsHandler {}

    unsafe impl NSWindowDelegate for PawPrefsHandler {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            let mut st = self.ivars().state.borrow_mut();
            st.closed = true;
            st.events.push_back(StampedPrefsEvent::now(PrefsEvent::Closed));
        }
    }

    impl PawPrefsHandler {
        #[unsafe(method(onControlAction:))]
        fn on_control_action(&self, sender: &AnyObject) {
            let tag: isize = unsafe { msg_send![sender, tag] };
            let mut delta: Option<PrefsDelta> = None;

            match tag {
                TAG_SPECIES => {
                    let Some(picker) = sender.downcast_ref::<NSSegmentedControl>() else { return };
                    let Some(profile) = SPECIES.get(picker.selectedSegment() as usize) else { return };
                    if self.ivars().state.borrow().settings.species_id != profile.id {
                        delta = Some(PrefsDelta::SetSpecies(profile.id));
                    }
                }
                TAG_SIZE => {
                    let v: f64 = unsafe { msg_send![sender, doubleValue] };
                    delta = Some(PrefsDelta::SetSize((v * 20.0).round() / 20.0));
                }
                TAG_SOUND_ENABLED => {
                    let v: isize = unsafe { msg_send![sender, state] };
                    delta = Some(PrefsDelta::SetSoundEnabled(v == NSControlStateValueOn));
                }
                TAG_INTERACTION_SOUND => {
                    let v: isize = unsafe { msg_send![sender, state] };
                    delta = Some(PrefsDelta::SetInteractionSoundEnabled(v == NSControlStateValueOn));
                }
                TAG_CHARACTER_SOUND => {
                    let v: isize = unsafe { msg_send![sender, state] };
                    delta = Some(PrefsDelta::SetCharacterSoundEnabled(v == NSControlStateValueOn));
                }
                TAG_VOLUME | TAG_INTERACTION_VOLUME | TAG_CHARACTER_VOLUME => {
                    let v: f64 = unsafe { msg_send![sender, doubleValue] };
                    let level = (v * 100.0).round() / 100.0;
                    delta = Some(match tag {
                        TAG_INTERACTION_VOLUME => PrefsDelta::SetInteractionVolume(level),
                        TAG_CHARACTER_VOLUME => PrefsDelta::SetCharacterVolume(level),
                        _ => PrefsDelta::SetVolume(level),
                    });
                }
                TAG_PAUSED => {
                    let v: isize = unsafe { msg_send![sender, state] };
                    delta = Some(PrefsDelta::SetPaused(v == NSControlStateValueOn));
                }
                TAG_FOLLOW_SPEED => {
                    let v: f64 = unsafe { msg_send![sender, doubleValue] };
                    delta = Some(PrefsDelta::SetFollowSpeed((v * 20.0).round() / 20.0));
                }
                TAG_FOLLOW_DIST => {
                    let v: f64 = unsafe { msg_send![sender, doubleValue] };
                    delta = Some(PrefsDelta::SetFollowDistance(v.round()));
                }
                TAG_SLEEP_SEC => {
                    let v: f64 = unsafe { msg_send![sender, doubleValue] };
                    delta = Some(PrefsDelta::SetIdleSleepSeconds((v * 2.0).round() / 2.0));
                }
                TAG_POINTER_DOT => {
                    let v: isize = unsafe { msg_send![sender, state] };
                    delta = Some(PrefsDelta::SetShowPointerDot(v == NSControlStateValueOn));
                }
                TAG_LANG_ZH => delta = Some(PrefsDelta::SetLanguage("zh".to_owned())),
                TAG_LANG_EN => delta = Some(PrefsDelta::SetLanguage("en".to_owned())),
                t if (TAG_SAMPLE_BASE..TAG_SAMPLE_BASE + SoundSample::ALL.len() as isize).contains(&t) => {
                    let sample = SoundSample::ALL[(t - TAG_SAMPLE_BASE) as usize];
                    let mut st = self.ivars().state.borrow_mut();
                    let PrefsStateInner { settings, preview, .. } = &mut *st;
                    preview.press(settings, sample);
                }
                t if (TAG_ITEM_SWITCH_BASE..TAG_ITEM_SWITCH_BASE + SoundSample::ALL.len() as isize)
                    .contains(&t) =>
                {
                    let sample = SoundSample::ALL[(t - TAG_ITEM_SWITCH_BASE) as usize];
                    let state: isize = unsafe { msg_send![sender, state] };
                    delta = Some(PrefsDelta::SetSoundItemEnabled(sample, state == NSControlStateValueOn));
                }
                t if (TAG_ITEM_VOLUME_BASE..TAG_ITEM_VOLUME_BASE + SoundSample::ALL.len() as isize)
                    .contains(&t) =>
                {
                    let sample = SoundSample::ALL[(t - TAG_ITEM_VOLUME_BASE) as usize];
                    let value: f64 = unsafe { msg_send![sender, doubleValue] };
                    delta = Some(PrefsDelta::SetSoundItemVolume(sample, (value * 100.0).round() / 100.0));
                }
                TAG_RESET_DEFAULTS => {
                    delta = Some(PrefsDelta::ResetDefaults);
                }
                t if (TAG_SWATCH_BASE..TAG_SWATCH_BASE + COAT_SWATCHES.len() as isize).contains(&t) => {
                    let idx = (t - TAG_SWATCH_BASE) as usize;
                    delta = Some(PrefsDelta::ApplySwatch(idx));
                }
                _ => {}
            }

            if let Some(d) = delta {
                let mut st = self.ivars().state.borrow_mut();
                let volume = match d {
                    PrefsDelta::SetVolume(_) => Some(VolumeTarget::Master),
                    PrefsDelta::SetInteractionVolume(_) => Some(VolumeTarget::Group(SoundGroup::Interaction)),
                    PrefsDelta::SetCharacterVolume(_) => Some(VolumeTarget::Group(SoundGroup::Character)),
                    PrefsDelta::SetSoundItemVolume(sample, _) => Some(VolumeTarget::Item(sample)),
                    _ => None,
                }
                .map(|target| (target.level(&st.settings), target));
                let before = sample_availability(&st.settings);
                apply_prefs_delta(&mut st.settings, d.clone());
                if matches!(d, PrefsDelta::SetSpecies(_)) {
                    let PrefsStateInner { settings, preview, .. } = &mut *st;
                    preview.update_switches(settings);
                }
                let after = sample_availability(&st.settings);
                st.needs_label_refresh = true;
                st.needs_preview_refresh = true;
                // P1-R8-02: Emit field-specific PrefsDelta so unrelated U2 edits never clobber
                // a same-pump Hotkey/Tray Pause state!
                st.events
                    .push_back(StampedPrefsEvent::now(PrefsEvent::Delta(d)));

                // Keep every settings event, including the final position. Only the
                // preview is conditional on a change in the rounded slider level.
                let readout = volume.and_then(|(previous, target)| {
                    let PrefsStateInner { settings, preview, .. } = &mut *st;
                    (target.level(settings) != previous).then(|| target.preview(settings, preview))
                });
                // A zero crossing can change whether a preview is playable before
                // the main loop polls events. Avoid holding state across AppKit calls.
                let mirror = st.sound_menu.clone().map(|menu| (menu, st.settings.clone()));
                drop(st);
                if let Some((menu, settings)) = mirror {
                    menu.sync(&settings);
                }
                if before != after {
                    update_sample_availability(sender, after);
                }
                if let Some((tag, title)) = readout {
                    update_volume_readout(sender, tag, &title);
                }
            }
        }
    }
);

fn sample_availability(settings: &PetSettings) -> [bool; SoundSample::ALL.len()] {
    SoundSample::ALL.map(|sample| SoundPreview::can_preview(settings, sample))
}

fn update_sample_availability(sender: &AnyObject, enabled: [bool; SoundSample::ALL.len()]) {
    let Some(content) = sender
        .downcast_ref::<NSControl>()
        .and_then(|control| control.window())
        .and_then(|window| window.contentView())
    else {
        return;
    };
    for (index, available) in enabled.into_iter().enumerate() {
        if let Some(view) = content.viewWithTag(TAG_SAMPLE_BASE + index as isize) {
            if let Some(button) = view.downcast_ref::<NSButton>() {
                button.setEnabled(available);
            }
        }
    }
}

fn master_volume_title(settings: &PetSettings) -> String {
    let percent = (settings.volume * 100.0).round() as u32;
    if settings.language == "zh" {
        format!("总音量：{percent}%")
    } else {
        format!("Master volume: {percent}%")
    }
}

// AppKit can stay in a nested tracking loop for the entire drag. Refresh only
// the active readout while tracking, without retaining views or holding state.
fn update_volume_readout(sender: &AnyObject, tag: isize, title: &str) {
    let Some(slider) = sender.downcast_ref::<NSSlider>() else { return };
    let Some(view) = slider
        .window()
        .and_then(|window| window.contentView())
        .and_then(|content| content.viewWithTag(tag))
    else {
        return;
    };
    let title = NSString::from_str(title);
    if let Some(button) = view.downcast_ref::<NSButton>() {
        button.setTitle(&title);
    } else if let Some(label) = view.downcast_ref::<NSTextField>() {
        label.setStringValue(&title);
    }
    slider.setAccessibilityLabel(Some(&title));
    view.displayIfNeeded();
}

impl PawPrefsHandler {
    fn new(mtm: MainThreadMarker, state: Rc<RefCell<PrefsStateInner>>) -> Retained<Self> {
        LIVE_PREFS_HANDLERS.fetch_add(1, Ordering::AcqRel);
        let this = mtm.alloc::<Self>().set_ivars(TargetIvars { state });
        unsafe { msg_send![super(this), init] }
    }
}

fn cpu_buffer_to_nsimage(buf: &mut CpuFrameBuffer) -> Option<Retained<NSImage>> {
    let w = buf.physical_width() as usize;
    let h = buf.physical_height() as usize;
    let lw = buf.logical_width() as f64;
    let lh = buf.logical_height() as f64;
    let row_bytes = w * 4;
    let rgba = buf.pixmap_mut().data();
    let cf_data = unsafe {
        objc2_core_foundation::CFData::new(None, rgba.as_ptr(), rgba.len() as isize)
    }?;
    let provider = CGDataProvider::with_cf_data(Some(&cf_data))?;
    let color_space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let bitmap_info = CGImageByteOrderInfo::Order32Big.0 | CGImageAlphaInfo::PremultipliedLast.0;
    let cg_img = unsafe {
        CGImage::new(
            w,
            h,
            8,
            32,
            row_bytes,
            Some(&color_space),
            CGBitmapInfo(bitmap_info),
            Some(&provider),
            std::ptr::null(),
            true,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }?;
    let alloc = NSImage::alloc();
    let size = NSSize::new(lw, lh);
    Some(NSImage::initWithCGImage_size(alloc, &cg_img, size))
}

fn query_macos_workarea_fit(mtm: MainThreadMarker, style: NSWindowStyleMask) -> WorkAreaFit {
    let sys_sz = NSFont::systemFontSize();
    let requested = if sys_sz.is_finite() && sys_sz >= 10.0 && sys_sz <= 32.0 {
        (sys_sz / 13.0).clamp(1.0, 1.8)
    } else {
        1.0
    };
    let sample_content = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(400.0, 400.0));
    let sample_outer = NSWindow::frameRectForContentRect_styleMask(sample_content, style, mtm);
    let chrome_w = (sample_outer.size.width - 400.0).max(0.0);
    let chrome_h = (sample_outer.size.height - 400.0).max(0.0);

    // P2-R2-03: Query active screen (`mainScreen` fallback `screens[0]`) and clamp BOTH vertical
    // and horizontal scaling + centered placement strictly inside its visibleFrame!
    let active_screen = NSScreen::mainScreen(mtm).or_else(|| {
        let screens = NSScreen::screens(mtm);
        if screens.count() > 0 {
            Some(screens.objectAtIndex(0))
        } else {
            None
        }
    });
    if let Some(sc) = active_screen {
        let vis = sc.visibleFrame();
        return compute_workarea_window_fit(
            requested,
            1.0,
            vis.origin.x,
            vis.origin.y,
            vis.size.width,
            vis.size.height,
            chrome_w,
            chrome_h,
        );
    }
    compute_workarea_window_fit(requested, 1.0, 0.0, 0.0, 1280.0, 720.0, chrome_w, chrome_h)
}

fn make_label(
    mtm: MainThreadMarker,
    text: &str,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    bold: bool,
    text_scale: f64,
    horiz_scale: f64,
) -> Retained<NSTextField> {
    let lbl = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    lbl.setFrame(NSRect::new(
        NSPoint::new(x * horiz_scale, y * text_scale),
        NSSize::new(w * horiz_scale, h * text_scale),
    ));
    let scale = text_scale.min(horiz_scale);
    if bold {
        lbl.setFont(Some(&NSFont::boldSystemFontOfSize((13.0 * scale).max(9.0))));
    } else {
        lbl.setFont(Some(&NSFont::systemFontOfSize((12.0 * scale).max(9.0))));
    }
    lbl
}

fn make_slider(
    mtm: MainThreadMarker,
    handler: &PawPrefsHandler,
    tag: isize,
    x: f64,
    y: f64,
    w: f64,
    text_scale: f64,
    min: f64,
    max: f64,
    val: f64,
) -> Retained<NSSlider> {
    let h = (22.0 * text_scale).min(26.0);
    let slider = NSSlider::initWithFrame(
        mtm.alloc::<NSSlider>(),
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)),
    );
    if text_scale < 0.9 {
        slider.setControlSize(compact_control_size(text_scale));
    }
    slider.setMinValue(min);
    slider.setMaxValue(max);
    slider.setDoubleValue(val);
    slider.setContinuous(true);
    slider.setTag(tag);
    unsafe {
        slider.setTarget(Some(handler));
        slider.setAction(Some(sel!(onControlAction:)));
    }
    slider
}

fn compact_control_size(scale: f64) -> NSControlSize {
    if scale < 0.72 { NSControlSize::Mini } else { NSControlSize::Small }
}

fn make_choice(
    mtm: MainThreadMarker,
    handler: &PawPrefsHandler,
    kind: NSButtonType,
    tag: isize,
    title: &str,
    x: f64,
    y: f64,
    w: f64,
    text_scale: f64,
    checked: bool,
) -> Retained<NSButton> {
    let h = (22.0 * text_scale).min(26.0);
    let btn = NSButton::initWithFrame(
        mtm.alloc::<NSButton>(),
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)),
    );
    btn.setButtonType(kind);
    if text_scale < 0.9 {
        btn.setControlSize(compact_control_size(text_scale));
        btn.setFont(Some(&NSFont::systemFontOfSize(11.0)));
    }
    btn.setTitle(&NSString::from_str(title));
    btn.setState(if checked {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
    btn.setTag(tag);
    unsafe {
        btn.setTarget(Some(handler));
        btn.setAction(Some(sel!(onControlAction:)));
    }
    btn
}

fn make_push_button(
    mtm: MainThreadMarker,
    handler: &PawPrefsHandler,
    tag: isize,
    title: &str,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
) -> Retained<NSButton> {
    let btn = NSButton::initWithFrame(
        mtm.alloc::<NSButton>(),
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)),
    );
    btn.setButtonType(NSButtonType::MomentaryPushIn);
    btn.setBezelStyle(NSBezelStyle::Push);
    if h < 24.0 {
        btn.setControlSize(compact_control_size(h / 28.0));
        btn.setFont(Some(&NSFont::systemFontOfSize(11.0)));
    }
    btn.setTitle(&NSString::from_str(title));
    btn.setTag(tag);
    unsafe {
        btn.setTarget(Some(handler));
        btn.setAction(Some(sel!(onControlAction:)));
    }
    btn
}

struct SoundItemRow {
    enabled: Retained<NSButton>,
    volume: Retained<NSSlider>,
    preview: Retained<NSButton>,
}

impl SoundItemRow {
    fn sync(&self, settings: &PetSettings, sample: SoundSample) {
        let zh = settings.language == "zh";
        let label = sample.label(zh);
        let item = settings.sound(sample);
        let title = NSString::from_str(&item_title(settings, sample));
        self.enabled.setTitle(&title);
        self.enabled.setState(if item.enabled { NSControlStateValueOn } else { NSControlStateValueOff });
        self.enabled.setAccessibilityLabel(Some(&NSString::from_str(label)));
        self.volume.setDoubleValue(item.volume);
        self.volume.setAccessibilityLabel(Some(&title));
        self.preview.setTitle(&NSString::from_str(if zh { "试听" } else { "Play" }));
        let action = if zh { format!("试听{label}") } else { format!("Play {label}") };
        self.preview.setAccessibilityLabel(Some(&NSString::from_str(&action)));
        self.preview.setEnabled(SoundPreview::can_preview(settings, sample));
    }

    fn disconnect(&self) {
        let controls: [&NSControl; 3] = [&self.enabled, &self.volume, &self.preview];
        for control in controls {
            unsafe {
                control.setTarget(None);
                control.setAction(None);
            }
        }
    }
}

// Inputs used by render_prefs_pet_preview. Audio and language changes do not
// need a second copy of the same Retina image in the current animation frame.
#[derive(PartialEq)]
struct PreviewFrame {
    species_id: &'static str,
    phase: f64,
    size: f64,
    coat: Option<String>,
    eyes: Option<String>,
}

/// Lazy-created, zero-leak macOS native AppKit U2 Preferences Window.
pub struct MacPrefsWindow {
    window: Retained<NSWindow>,
    handler: Retained<PawPrefsHandler>,
    state: Rc<RefCell<PrefsStateInner>>,
    preview_view: Retained<NSImageView>,
    preview_buf: CpuFrameBuffer,
    swatch_buf: CpuFrameBuffer,
    renderer: StickerRenderer,
    preview_phase: f64,
    rendered_preview: Option<PreviewFrame>,
    rendered_swatches: [Option<bool>; COAT_SWATCHES.len()],
    tooltip_zh: Option<bool>,
    palette_id: Option<&'static str>,
    species_picker: Retained<NSSegmentedControl>,

    // Interactive controls (kept so we can update labels/values & disconnect target/action on Drop!)
    swatch_buttons: Vec<Retained<NSButton>>,
    size_slider: Retained<NSSlider>,
    volume_slider: Retained<NSSlider>,
    interaction_volume_slider: Retained<NSSlider>,
    character_volume_slider: Retained<NSSlider>,
    speed_slider: Retained<NSSlider>,
    dist_slider: Retained<NSSlider>,
    sleep_slider: Retained<NSSlider>,
    sound_check: Retained<NSButton>,
    interaction_sound_check: Retained<NSButton>,
    character_sound_check: Retained<NSButton>,
    paused_check: Retained<NSButton>,
    dot_check: Retained<NSButton>,
    lang_zh: Retained<NSButton>,
    lang_en: Retained<NSButton>,
    item_rows: Rc<[SoundItemRow; SoundSample::ALL.len()]>,
    reset_btn: Retained<NSButton>,

    // Labels updated dynamically on ZH/EN switch & slider drag
    swatch_lbl: Retained<NSTextField>,
    size_lbl: Retained<NSTextField>,
    preview_hint: Retained<NSTextField>,
    volume_lbl: Retained<NSTextField>,
    behavior_hdr: Retained<NSTextField>,
    speed_lbl: Retained<NSTextField>,
    dist_lbl: Retained<NSTextField>,
    sleep_lbl: Retained<NSTextField>,
    torn_down: bool,
}

impl MacPrefsWindow {
    pub fn open(mtm: MainThreadMarker, initial: &PetSettings, activate_app: bool) -> Result<Self, String> {
        let state = Rc::new(RefCell::new(PrefsStateInner {
            settings: initial.clone(),
            preview: SoundPreview::default(),
            sound_menu: None,
            events: VecDeque::new(),
            closed: false,
            needs_label_refresh: false,
            needs_preview_refresh: true,
        }));
        let handler = PawPrefsHandler::new(mtm, state.clone());

        // P2-R2-03: Query active macOS screen visibleFrame and clamp BOTH vertical & horizontal
        // scaling + centered outer frame placement strictly inside visibleFrame!
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable;
        let fit = query_macos_workarea_fit(mtm, style);
        let ts = fit.text_scale;
        let hs = fit.horiz_scale;
        let frame = NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(fit.client_w, fit.client_h),
        );
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc::<NSWindow>(),
                frame,
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe {
            window.setReleasedWhenClosed(false);
        }
        // Public AppKit API (macOS 10.7+): disable CoreAnimation open/close transform animations
        // so rapidly opening/closing Preferences never orphans `_NSWindowTransformAnimation` /
        // `CA::Display::DisplayLink` / `CGSWindow` backing stores on unlocked desktops.
        window.setAnimationBehavior(NSWindowAnimationBehavior::None);
        window.setMinSize(NSSize::new(fit.client_w, fit.client_h));
        window.setDelegate(Some(ProtocolObject::from_ref(&*handler)));
        window.setFrameOrigin(NSPoint::new(fit.origin_x, fit.origin_y));

        let content = window
            .contentView()
            .ok_or_else(|| "NSWindow missing contentView".to_string())?;

        // The window title already carries the product name. Both languages
        // remain visible here, including the current selection.
        let lang_zh = make_choice(
            mtm, &handler, NSButtonType::Radio, TAG_LANG_ZH, "中文",
            18.0 * hs, 506.0 * ts, 64.0 * hs, ts, initial.language == "zh",
        );
        let lang_en = make_choice(
            mtm, &handler, NSButtonType::Radio, TAG_LANG_EN, "English",
            84.0 * hs, 506.0 * ts, 86.0 * hs, ts, initial.language == "en",
        );
        let species_picker = NSSegmentedControl::initWithFrame(
            mtm.alloc(),
            NSRect::new(NSPoint::new(176.0 * hs, 626.0 * ts), NSSize::new(284.0 * hs, 26.0 * ts)),
        );
        species_picker.setSegmentCount(SPECIES.len() as isize);
        species_picker.setSegmentDistribution(NSSegmentDistribution::FillEqually);
        species_picker.setControlSize(NSControlSize::Small);
        species_picker.setFont(Some(&NSFont::systemFontOfSize((12.0 * hs.min(ts)).clamp(9.0, 13.0))));
        species_picker.setTag(TAG_SPECIES);
        unsafe {
            species_picker.setTarget(Some(&*handler));
            species_picker.setAction(Some(sel!(onControlAction:)));
        }
        let prev_sz = (112.0 * ts.min(hs)).round();
        let preview_view = NSImageView::initWithFrame(
            mtm.alloc::<NSImageView>(),
            NSRect::new(
                NSPoint::new(88.0 * hs - prev_sz * 0.5, 536.0 * ts),
                NSSize::new(prev_sz, prev_sz),
            ),
        );
        preview_view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);

        // 1. Coat & Eye Color Swatches (tiny-skia rendered, accessible labels + keyboard focus;
        // button size scales with `hs.min(ts)` so tight work areas like 640x440 never overlap!)
        let swatch_lbl = make_label(mtm, "Coat & Eye Palette", 176.0, 602.0, 284.0, 18.0, false, ts, hs);
        let swatch_btn_sz = (32.0 * hs.min(ts)).floor().clamp(16.0, 32.0);
        let mut swatch_buttons = Vec::with_capacity(COAT_SWATCHES.len());
        for i in 0..COAT_SWATCHES.len() {
            let bx = (176.0 + (i as f64) * 60.0) * hs;
            let btn = NSButton::initWithFrame(
                mtm.alloc::<NSButton>(),
                NSRect::new(NSPoint::new(bx, 566.0 * ts), NSSize::new(swatch_btn_sz, swatch_btn_sz)),
            );
            btn.setButtonType(NSButtonType::MomentaryChange);
            btn.setBordered(false);
            btn.setTitle(&NSString::from_str(""));
            btn.setTag(TAG_SWATCH_BASE + i as isize);
            btn.setRefusesFirstResponder(false);
            unsafe {
                btn.setTarget(Some(&*handler));
                btn.setAction(Some(sel!(onControlAction:)));
            }
            content.addSubview(&btn);
            swatch_buttons.push(btn);
        }

        // 2. Pet Size
        let size_lbl = make_label(mtm, "Pet Size: 1.00x", 176.0, 540.0, 284.0, 18.0, false, ts, hs);
        let size_slider = make_slider(mtm, &handler, TAG_SIZE, 176.0 * hs, 514.0 * ts, 284.0 * hs, ts, 0.5, 2.5, initial.size);

        // 3. Master settings above two parallel groups. Item rows are inset
        // beneath their group slider and keep the play button beside its name.
        let audio_scale = ts.min(hs).min(1.2);
        let sound_check = make_choice(
            mtm, &handler, NSButtonType::Switch, TAG_SOUND_ENABLED, "Enable sounds",
            20.0 * hs, 476.0 * ts, 210.0 * hs, ts, initial.sound_enabled,
        );
        sound_check.setFont(Some(&NSFont::boldSystemFontOfSize((13.0 * audio_scale).max(10.0))));
        let preview_hint = make_label(mtm, "", 250.0, 478.0, 210.0, 18.0, false, ts, hs);
        preview_hint.setTextColor(Some(&NSColor::secondaryLabelColor()));
        preview_hint.setFont(Some(&NSFont::systemFontOfSize((11.0 * audio_scale).max(9.0))));
        let volume_lbl = make_label(mtm, "", 20.0, 448.0, 190.0, 18.0, false, ts, hs);
        volume_lbl.setTag(TAG_MASTER_VOLUME_LABEL);
        let volume_slider = make_slider(
            mtm, &handler, TAG_VOLUME, 214.0 * hs, 446.0 * ts, 246.0 * hs, ts,
            0.0, 1.0, initial.volume,
        );
        let interaction_sound_check = make_choice(
            mtm, &handler, NSButtonType::Switch, TAG_INTERACTION_SOUND, "Interaction sounds",
            20.0 * hs, 412.0 * ts, 210.0 * hs, ts, initial.interaction_sound_enabled,
        );
        let character_sound_check = make_choice(
            mtm, &handler, NSButtonType::Switch, TAG_CHARACTER_SOUND, "Cat sounds",
            250.0 * hs, 412.0 * ts, 210.0 * hs, ts, initial.character_sound_enabled,
        );
        let group_font = NSFont::boldSystemFontOfSize((12.0 * audio_scale).max(10.0));
        interaction_sound_check.setFont(Some(&group_font));
        character_sound_check.setFont(Some(&group_font));
        let interaction_volume_slider = make_slider(
            mtm, &handler, TAG_INTERACTION_VOLUME,
            20.0 * hs, 386.0 * ts, 210.0 * hs, ts, 0.0, 1.0, initial.interaction_volume,
        );
        let character_volume_slider = make_slider(
            mtm, &handler, TAG_CHARACTER_VOLUME,
            250.0 * hs, 386.0 * ts, 210.0 * hs, ts, 0.0, 1.0, initial.character_volume,
        );
        let item_font = NSFont::systemFontOfSize((12.0 * audio_scale).max(10.0));
        let item_rows: [SoundItemRow; SoundSample::ALL.len()] = std::array::from_fn(|index| {
            let sample = SoundSample::ALL[index];
            let item = initial.sound(sample);
            let x = match sample.group() {
                SoundGroup::Interaction => 26.0,
                SoundGroup::Character => 256.0,
            };
            let y = 350.0 - (index % 3) as f64 * 54.0;
            let enabled = make_choice(
                mtm, &handler, NSButtonType::Switch, TAG_ITEM_SWITCH_BASE + index as isize,
                &item_title(initial, sample), x * hs, y * ts, 138.0 * hs, ts, item.enabled,
            );
            let volume = make_slider(
                mtm, &handler, TAG_ITEM_VOLUME_BASE + index as isize,
                x * hs, (y - 24.0) * ts, 204.0 * hs, ts, 0.0, 1.0, item.volume,
            );
            let preview = make_push_button(
                mtm, &handler, TAG_SAMPLE_BASE + index as isize, "",
                (x + 142.0) * hs, y * ts, 62.0 * hs, 22.0 * ts,
            );
            let size = compact_control_size(audio_scale);
            enabled.setControlSize(size);
            enabled.setFont(Some(&item_font));
            volume.setControlSize(size);
            preview.setControlSize(size);
            preview.setFont(Some(&item_font));
            preview.setRefusesFirstResponder(false);
            SoundItemRow { enabled, volume, preview }
        });

        // 4. Pause Toggle
        let paused_check = make_choice(mtm, &handler, NSButtonType::Switch, TAG_PAUSED, "Pause Desktop Pet (0 Hz)", 20.0 * hs, 188.0 * ts, 440.0 * hs, ts, initial.paused);

        // 5. Behavior Tuning (followSpeed, followDistance, idleSleepSeconds, showPointerDot)
        let behavior_hdr = make_label(mtm, "Behavior Tuning", 20.0, 158.0, 440.0, 18.0, true, ts, hs);
        let speed_lbl = make_label(mtm, "Follow Speed: 1.00x", 20.0, 134.0, 190.0, 18.0, false, ts, hs);
        let speed_slider = make_slider(mtm, &handler, TAG_FOLLOW_SPEED, 214.0 * hs, 132.0 * ts, 246.0 * hs, ts, 0.35, 2.5, initial.follow_speed);

        let dist_lbl = make_label(mtm, "Follow Distance: 18 px", 20.0, 104.0, 190.0, 18.0, false, ts, hs);
        let dist_slider = make_slider(mtm, &handler, TAG_FOLLOW_DIST, 214.0 * hs, 102.0 * ts, 246.0 * hs, ts, 0.0, 120.0, initial.follow_distance);

        let sleep_lbl = make_label(mtm, "Idle Sleep: 1.6 s", 20.0, 74.0, 190.0, 18.0, false, ts, hs);
        let sleep_slider = make_slider(mtm, &handler, TAG_SLEEP_SEC, 214.0 * hs, 72.0 * ts, 246.0 * hs, ts, 0.5, 60.0, initial.idle_sleep_seconds);

        let dot_check = make_choice(mtm, &handler, NSButtonType::Switch, TAG_POINTER_DOT, "Show Pointer Target Dot", 20.0 * hs, 38.0 * ts, 280.0 * hs, ts, initial.show_pointer_dot);
        let reset_btn = make_push_button(mtm, &handler, TAG_RESET_DEFAULTS, "Reset Defaults", 324.0 * hs, 34.0 * ts, 136.0 * hs, 28.0 * ts);

        for sub in [
            lang_zh.as_ref() as &objc2_app_kit::NSView,
            lang_en.as_ref(),
            preview_view.as_ref(),
            species_picker.as_ref(),
            swatch_lbl.as_ref(),
            size_lbl.as_ref(),
            size_slider.as_ref(),
            sound_check.as_ref(),
            preview_hint.as_ref(),
            volume_lbl.as_ref(),
            volume_slider.as_ref(),
            interaction_sound_check.as_ref(),
            character_sound_check.as_ref(),
            interaction_volume_slider.as_ref(),
            character_volume_slider.as_ref(),
            paused_check.as_ref(),
            behavior_hdr.as_ref(),
            speed_lbl.as_ref(),
            speed_slider.as_ref(),
            dist_lbl.as_ref(),
            dist_slider.as_ref(),
            sleep_lbl.as_ref(),
            sleep_slider.as_ref(),
            dot_check.as_ref(),
            reset_btn.as_ref(),
        ] {
            content.addSubview(sub);
        }

        for row in &item_rows {
            content.addSubview(&row.enabled);
            content.addSubview(&row.preview);
            content.addSubview(&row.volume);
        }

        let mut win = Self {
            window,
            handler,
            state,
            preview_view,
            preview_buf: CpuFrameBuffer::new(PREVIEW_SIZE_LOGICAL, PREVIEW_SIZE_LOGICAL, 2.0),
            swatch_buf: CpuFrameBuffer::new(SWATCH_SIZE_LOGICAL, SWATCH_SIZE_LOGICAL, 2.0),
            renderer: StickerRenderer::new(),
            preview_phase: 0.0,
            rendered_preview: None,
            rendered_swatches: [None; COAT_SWATCHES.len()],
            tooltip_zh: None,
            palette_id: None,
            species_picker,
            swatch_buttons,
            size_slider,
            volume_slider,
            interaction_volume_slider,
            character_volume_slider,
            speed_slider,
            dist_slider,
            sleep_slider,
            sound_check,
            interaction_sound_check,
            character_sound_check,
            paused_check,
            dot_check,
            lang_zh,
            lang_en,
            item_rows: Rc::new(item_rows),
            preview_hint,
            reset_btn,
            swatch_lbl,
            size_lbl,
            volume_lbl,
            behavior_hdr,
            speed_lbl,
            dist_lbl,
            sleep_lbl,
            torn_down: false,
        };

        win.apply_settings_to_controls(initial);
        win.refresh_preview(0.0);
        if activate_app {
            #[allow(deprecated)]
            NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        }
        win.window.makeKeyAndOrderFront(None);
        Ok(win)
    }

    pub(crate) fn is_preferences_window(window: &NSWindow) -> bool {
        window.delegate().is_some_and(|delegate| {
            let object: &AnyObject = (*delegate).as_ref();
            object.downcast_ref::<PawPrefsHandler>().is_some()
        })
    }

    pub(crate) fn bind_sound_menu(&self, menu: &SoundMenu) {
        // Both sides receive actions in nested AppKit tracking loops. The mirror
        // only paints an existing row and never emits a second settings delta.
        let rows = Rc::downgrade(&self.item_rows);
        let state = Rc::downgrade(&self.state);
        menu.set_mirror(move |settings, kind| {
            let (Some(rows), Some(state)) = (rows.upgrade(), state.upgrade()) else { return };
            let snapshot = {
                let mut st = state.borrow_mut();
                if st.closed { return; }
                *st.settings.sound_mut(kind) = *settings.sound(kind);
                st.settings.clone()
            };
            let row = &rows[sample_index(kind)];
            row.sync(&snapshot, kind);
            row.enabled.displayIfNeeded();
            row.volume.displayIfNeeded();
        });
        self.state.borrow_mut().sound_menu = Some(menu.clone());
    }

    pub fn set_sound_preview(&mut self, preview: SoundPreview) {
        self.state.borrow_mut().preview = preview;
    }

    pub fn focus(&self, mtm: MainThreadMarker) {
        #[allow(deprecated)]
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        self.window.makeKeyAndOrderFront(None);
    }

    pub fn is_closed(&self) -> bool {
        self.state.borrow().closed
    }

    pub fn sync_external_settings(&mut self, settings: &PetSettings) {
        {
            let mut st = self.state.borrow_mut();
            if st.closed || (st.settings == *settings && !st.needs_label_refresh) {
                return;
            }
            st.settings = settings.clone();
            st.needs_label_refresh = false;
            st.needs_preview_refresh = true;
        }
        self.apply_settings_to_controls(settings);
        self.refresh_preview(self.preview_phase);
    }

    pub fn poll_events(&mut self, dt_sec: f64, suspended: bool) -> Vec<StampedPrefsEvent> {
        let (events, need_labels, need_preview, snap) = {
            let mut st = self.state.borrow_mut();
            let evs: Vec<StampedPrefsEvent> = st.events.drain(..).collect();
            let nl = st.needs_label_refresh;
            let np = st.needs_preview_refresh;
            st.needs_label_refresh = false;
            st.needs_preview_refresh = false;
            (evs, nl, np, st.settings.clone())
        };
        if need_labels {
            self.apply_settings_to_controls(&snap);
        }
        if !suspended {
            self.preview_phase = (self.preview_phase + dt_sec * 0.25) % 1.0;
            if need_preview || dt_sec > 0.0 {
                self.refresh_preview(self.preview_phase);
            }
        }
        events
    }

    pub(crate) fn exercise_sound_button(&self, sample: SoundSample) {
        // SAFETY: AppKit accepts a nil sender for a programmatic click.
        unsafe { self.item_rows[sample_index(sample)].preview.performClick(None) };
    }

    pub(crate) fn exercise_item_switch(&self, sample: SoundSample, enabled: bool) {
        let checkbox = &self.item_rows[sample_index(sample)].enabled;
        checkbox.setState(if enabled { NSControlStateValueOn } else { NSControlStateValueOff });
        Self::send_control_action(checkbox);
    }

    pub(crate) fn exercise_item_volume(&self, sample: SoundSample, value: f64) {
        let slider = &self.item_rows[sample_index(sample)].volume;
        slider.setDoubleValue(value);
        Self::send_control_action(slider);
    }

    fn send_control_action(control: &NSControl) {
        if let (Some(action), Some(target)) = (control.action(), control.target()) {
            // SAFETY: dispatch the matching action and target installed on this control.
            unsafe { control.sendAction_to(Some(action), Some(&target)) };
        }
    }

    pub(crate) fn exercise_volume_slider(&self, group: Option<SoundGroup>, value: f64) {
        let slider = match group {
            Some(SoundGroup::Interaction) => &self.interaction_volume_slider,
            Some(SoundGroup::Character) => &self.character_volume_slider,
            None => &self.volume_slider,
        };
        slider.setDoubleValue(value);
        Self::send_control_action(slider);
    }

    /// Exercise both sound groups, sliders, swatches and language via the real
    /// AppKit action handler and count the emitted `PrefsEvent::Delta` events.
    pub fn exercise_real_control_actions(&mut self, cycle: usize) -> usize {
        // All six previews are direct actions and must leave the delta count unchanged.
        if cycle == 1 {
            for sample in SoundSample::ALL {
                self.exercise_sound_button(sample);
            }
        }
        // Opposite values exercise each group independently across successive cycles.
        for (button, checked) in [
            (&*self.interaction_sound_check, cycle % 2 == 0),
            (&*self.character_sound_check, cycle % 2 != 0),
        ] {
            button.setState(if checked { NSControlStateValueOn } else { NSControlStateValueOff });
            unsafe {
                let _: () = msg_send![&*self.handler, onControlAction: button];
            }
        }
        let (interaction, character) = match cycle % 3 {
            0 => (0.0, 1.0),
            1 => (0.37, 0.84),
            _ => (1.0, 0.0),
        };
        self.exercise_volume_slider(Some(SoundGroup::Interaction), interaction);
        self.exercise_volume_slider(Some(SoundGroup::Character), character);
        self.exercise_volume_slider(None, 0.25 + ((cycle % 4) as f64) * 0.20);
        // Give every item a different level, exercising both endpoints even
        // while its parent group is off. Check the identities after dispatch.
        let item_edits = SoundSample::ALL.map(|sample| {
            let index = (sample_index(sample) + cycle) % SoundSample::ALL.len();
            let enabled = index % 2 == 0;
            let level = [0.0, 0.17, 0.32, 0.51, 0.76, 1.0][index];
            self.exercise_item_switch(sample, enabled);
            self.exercise_item_volume(sample, level);
            [
                PrefsDelta::SetSoundItemEnabled(sample, enabled),
                PrefsDelta::SetSoundItemVolume(sample, level),
            ]
        });
        self.size_slider
            .setDoubleValue(0.8 + ((cycle % 5) as f64) * 0.25);
        unsafe {
            let _: () = msg_send![&*self.handler, onControlAction: &*self.size_slider];
        }
        let sw_idx = cycle % self.swatch_buttons.len();
        unsafe {
            let _: () = msg_send![&*self.handler, onControlAction: &*self.swatch_buttons[sw_idx]];
        }
        // Reselect the active language first: it must not invert the current choice.
        let was_zh = self.state.borrow().settings.language == "zh";
        let (buttons, languages) = if was_zh {
            ([&*self.lang_zh, &*self.lang_en], ["zh", "en"])
        } else {
            ([&*self.lang_en, &*self.lang_zh], ["en", "zh"])
        };
        for button in buttons {
            unsafe {
                let _: () = msg_send![&*self.handler, onControlAction: button];
            }
        }
        let events = self.poll_events(0.05, false);
        let chosen = events.iter().filter_map(|e| match &e.event {
            PrefsEvent::Delta(PrefsDelta::SetLanguage(lang)) => Some(lang.as_str()),
            _ => None,
        });
        let expected_zh = languages[1] == "zh";
        if !chosen.eq(languages)
            || (self.lang_zh.state() == NSControlStateValueOn) != expected_zh
            || (self.lang_en.state() == NSControlStateValueOn) == expected_zh
        {
            return 0;
        }
        // Check group identities and levels as well as the event count.
        let expected = [
            PrefsDelta::SetInteractionSoundEnabled(cycle % 2 == 0),
            PrefsDelta::SetCharacterSoundEnabled(cycle % 2 != 0),
            PrefsDelta::SetInteractionVolume(interaction),
            PrefsDelta::SetCharacterVolume(character),
        ];
        if !expected.iter().chain(item_edits.iter().flatten()).all(|want| {
            events.iter().any(|e| matches!(&e.event, PrefsEvent::Delta(d) if d == want))
        }) {
            return 0;
        }
        events.iter().filter(|e| matches!(e.event, PrefsEvent::Delta(_))).count()
    }

    /// Triggers the normal user-driven Cocoa `performClose:` -> `windowWillClose:` delegate path!
    pub fn perform_user_close(&self) {
        self.window.performClose(None);
    }

    fn apply_settings_to_controls(&mut self, s: &PetSettings) {
        if self.torn_down || self.is_closed() {
            return;
        }
        let zh = s.language == "zh";
        let species = s.species();
        let update_tooltips = self.tooltip_zh != Some(zh) || self.palette_id != Some(species.id);
        if self.palette_id != Some(species.id) {
            self.rendered_swatches.fill(None);
            self.palette_id = Some(species.id);
        }
        if update_tooltips {
            self.species_picker.setAccessibilityLabel(Some(&NSString::from_str(
                if zh { "选择角色" } else { "Choose a pet" },
            )));
            for (index, profile) in SPECIES.iter().enumerate() {
                self.species_picker.setLabel_forSegment(&NSString::from_str(profile.label(zh)), index as isize);
                if profile.id == species.id {
                    self.species_picker.setSelectedSegment(index as isize);
                }
            }
        }
        self.window.setTitle(&NSString::from_str(crate::prefs_shared::preferences_title(zh)));
        self.lang_zh.setState(if zh { NSControlStateValueOn } else { NSControlStateValueOff });
        self.lang_en.setState(if zh { NSControlStateValueOff } else { NSControlStateValueOn });

        self.swatch_lbl.setStringValue(&NSString::from_str(if zh {
            "① 毛色与眼圈"
        } else {
            "1. Coat & Eye Colors"
        }));
        for (i, preset) in coat_swatches(s).iter().enumerate() {
            let selected = preset.matches(s);
            if self.rendered_swatches[i] != Some(selected) {
                render_swatch_tile(&mut self.swatch_buf, *preset, selected);
                if let Some(img) = cpu_buffer_to_nsimage(&mut self.swatch_buf) {
                    self.swatch_buttons[i].setImage(Some(&img));
                    self.rendered_swatches[i] = Some(selected);
                }
            }
            if update_tooltips {
                let tip = NSString::from_str(if zh { preset.name_zh } else { preset.name_en });
                self.swatch_buttons[i].setToolTip(Some(&tip));
                self.swatch_buttons[i].setAccessibilityLabel(Some(&tip));
            }
        }

        self.size_lbl.setStringValue(&NSString::from_str(&if zh {
            format!("② 体型大小：{:.2}x", s.size)
        } else {
            format!("2. Pet Size: {:.2}x", s.size)
        }));
        self.size_slider.setDoubleValue(s.size);

        let [interaction_title, character_title] = sound_group_titles(s);
        for (button, enabled, title) in [
            (&self.sound_check, s.sound_enabled, if zh { "③ 声音总开关" } else { "3. Enable sounds" }),
            (
                &self.interaction_sound_check,
                s.interaction_sound_enabled,
                interaction_title.as_str(),
            ),
            (
                &self.character_sound_check,
                s.character_sound_enabled,
                character_title.as_str(),
            ),
        ] {
            button.setTitle(&NSString::from_str(title));
            button.setState(if enabled { NSControlStateValueOn } else { NSControlStateValueOff });
        }
        self.interaction_volume_slider.setDoubleValue(s.interaction_volume);
        self.character_volume_slider.setDoubleValue(s.character_volume);
        self.interaction_volume_slider
            .setAccessibilityLabel(Some(&NSString::from_str(&interaction_title)));
        self.character_volume_slider
            .setAccessibilityLabel(Some(&NSString::from_str(&character_title)));
        if update_tooltips {
            self.interaction_sound_check.setToolTip(Some(&NSString::from_str(if zh {
                "点击拍爪、滚轮翻滚和拖拽声"
            } else {
                "Paw taps, scroll rolls, and dragging"
            })));
            self.character_sound_check.setToolTip(Some(&NSString::from_str(if zh {
                "猫叫、呼噜和转晕声"
            } else {
                "Meows, purrs, and dizzy sounds"
            })));
            self.tooltip_zh = Some(zh);
        }
        self.preview_hint.setStringValue(&NSString::from_str(if zh {
            "试听不改变开关"
        } else {
            "Preview keeps your settings"
        }));
        for (row, sample) in self.item_rows.iter().zip(SoundSample::ALL) {
            row.sync(s, sample);
        }
        let master_title = NSString::from_str(&master_volume_title(s));
        self.volume_lbl.setStringValue(&master_title);
        self.volume_slider.setAccessibilityLabel(Some(&master_title));
        self.volume_slider.setDoubleValue(s.volume);

        self.paused_check.setTitle(&NSString::from_str(if zh {
            "④ 暂停桌面宠物（0 Hz 休眠）"
        } else {
            "4. Pause Desktop Pet (0 Hz)"
        }));
        self.paused_check.setState(if s.paused {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });

        self.behavior_hdr.setStringValue(&NSString::from_str(if zh {
            "⑤ 行为微调"
        } else {
            "5. Behavior Tuning"
        }));
        self.speed_lbl.setStringValue(&NSString::from_str(&if zh {
            format!("跟随速度：{:.2}x", s.follow_speed)
        } else {
            format!("Follow Speed: {:.2}x", s.follow_speed)
        }));
        self.speed_slider.setDoubleValue(s.follow_speed);

        self.dist_lbl.setStringValue(&NSString::from_str(&if zh {
            format!("跟随距离：{:.0} px", s.follow_distance)
        } else {
            format!("Follow Distance: {:.0} px", s.follow_distance)
        }));
        self.dist_slider.setDoubleValue(s.follow_distance);

        self.sleep_lbl.setStringValue(&NSString::from_str(&if zh {
            format!("静置入睡：{:.1} 秒", s.idle_sleep_seconds)
        } else {
            format!("Idle Sleep: {:.1} s", s.idle_sleep_seconds)
        }));
        self.sleep_slider.setDoubleValue(s.idle_sleep_seconds);

        self.dot_check.setTitle(&NSString::from_str(if zh {
            "显示指针目标环"
        } else {
            "Show Pointer Target Dot"
        }));
        self.dot_check.setState(if s.show_pointer_dot {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });

        self.reset_btn.setTitle(&NSString::from_str(if zh {
            "恢复默认"
        } else {
            "Reset Defaults"
        }));
    }

    pub fn refresh_preview(&mut self, phase: f64) {
        let frame = {
            let state = self.state.borrow();
            if self.torn_down || state.closed {
                return;
            }
            let settings = &state.settings;
            let frame = PreviewFrame {
                species_id: settings.species().id,
                phase,
                size: settings.size,
                coat: settings.custom_primary_color.clone(),
                eyes: settings.custom_eye_color.clone(),
            };
            if self.rendered_preview.as_ref() == Some(&frame) {
                return;
            }
            render_prefs_pet_preview(&mut self.renderer, &mut self.preview_buf, settings, phase);
            frame
        };
        objc2::rc::autoreleasepool(|_| {
            if let Some(img) = cpu_buffer_to_nsimage(&mut self.preview_buf) {
                // The image already contains final pixels and lasts one frame.
                img.setCacheMode(objc2_app_kit::NSImageCacheMode::Never);
                self.preview_view.setImage(Some(&img));
                self.rendered_preview = Some(frame);
            }
        });
    }

    /// Release the view hierarchy even if AppKit still holds the closed window.
    pub fn close_and_release(&mut self) {
        if self.torn_down {
            return;
        }
        self.torn_down = true;
        if let Some(menu) = self.state.borrow_mut().sound_menu.take() {
            menu.clear_mirror();
        }
        let already_closed = self.is_closed();
        self.window.setDelegate(None);
        if !already_closed {
            self.window.orderOut(None);
        }

        let controls: [&NSControl; 16] = [
            &self.species_picker,
            &self.size_slider,
            &self.volume_slider,
            &self.interaction_volume_slider,
            &self.character_volume_slider,
            &self.speed_slider,
            &self.dist_slider,
            &self.sleep_slider,
            &self.sound_check,
            &self.interaction_sound_check,
            &self.character_sound_check,
            &self.paused_check,
            &self.dot_check,
            &self.lang_zh,
            &self.lang_en,
            &self.reset_btn,
        ];
        for ctrl in controls {
            unsafe {
                ctrl.setTarget(None);
                ctrl.setAction(None);
            }
        }
        for row in self.item_rows.iter() {
            row.disconnect();
        }
        for button in [&self.interaction_sound_check, &self.character_sound_check] {
            button.setToolTip(None);
            button.removeAllToolTips();
        }
        for btn in &self.swatch_buttons {
            unsafe {
                btn.setTarget(None);
                btn.setAction(None);
            }
            btn.setToolTip(None);
            btn.removeAllToolTips();
            btn.setImage(None);
        }
        self.preview_view.setImage(None);
        self.rendered_preview = None;
        self.window.setContentView(None);
        // performClose: already sent windowWillClose: on a user close.
        if !already_closed {
            self.window.close();
        }
    }
}

impl Drop for MacPrefsWindow {
    fn drop(&mut self) {
        self.close_and_release();
    }
}
