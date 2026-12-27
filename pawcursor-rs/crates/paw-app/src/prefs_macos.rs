//! macOS Native U2 Preferences Window (RFC v2.1 Clause F4):
//! - Pure AppKit controls (`NSWindow`, `NSPopUpButton`, `NSSlider`, `NSButton`, `NSTextField`, `NSImageView`)
//!   giving native macOS CJK typography, IME, Dark/Light mode, VoiceOver, and Retina HiDPI.
//! - Local `tiny-skia` live pet preview & 6 accessible coat/eye swatch preset buttons.
//! - Strict zero-leak teardown on close: detaches delegate, disconnects every target/action, clears
//!   `NSImageView` images, removes subviews, closes window, and drops `Retained<NSWindow>`.

use crate::prefs_shared::{
    apply_prefs_delta, compute_workarea_window_fit, render_prefs_pet_preview, render_swatch_tile,
    species_index_for, PrefsDelta, PrefsEvent, StampedPrefsEvent, WorkAreaFit, COAT_SWATCHES,
    PREVIEW_SIZE_LOGICAL, SPECIES_UI_LIST, SWATCH_SIZE_LOGICAL,
};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBackingStoreType, NSBezelStyle, NSButton, NSButtonType,
    NSControl, NSControlStateValueOff, NSControlStateValueOn, NSFont, NSImage, NSImageScaling,
    NSImageView, NSPopUpButton, NSScreen, NSSlider, NSTextField, NSWindow,
    NSWindowAnimationBehavior, NSWindowDelegate, NSWindowStyleMask,
};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider,
    CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
};
use objc2_foundation::{
    NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
};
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

const TAG_SPECIES: isize = 100;
const TAG_SIZE: isize = 101;
const TAG_SOUND_ENABLED: isize = 102;
const TAG_VOLUME: isize = 103;
const TAG_PAUSED: isize = 104;
const TAG_FOLLOW_SPEED: isize = 105;
const TAG_FOLLOW_DIST: isize = 106;
const TAG_SLEEP_SEC: isize = 107;
const TAG_POINTER_DOT: isize = 108;
const TAG_LANG_TOGGLE: isize = 109;
const TAG_TEST_MEOW: isize = 110;
const TAG_RESET_DEFAULTS: isize = 111;
const TAG_SWATCH_BASE: isize = 200;

struct PrefsStateInner {
    settings: PetSettings,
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
            let mut st = self.ivars().state.borrow_mut();
            let mut delta: Option<PrefsDelta> = None;

            match tag {
                TAG_SPECIES => {
                    let idx: isize = unsafe { msg_send![sender, indexOfSelectedItem] };
                    if let Some((sp, _, _)) = SPECIES_UI_LIST.get(idx.max(0) as usize) {
                        delta = Some(PrefsDelta::SetSpecies(sp.as_str().to_string()));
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
                TAG_VOLUME => {
                    let v: f64 = unsafe { msg_send![sender, doubleValue] };
                    delta = Some(PrefsDelta::SetVolume((v * 100.0).round() / 100.0));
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
                TAG_LANG_TOGGLE => {
                    let next_lang = if st.settings.language == "zh" {
                        "en".to_string()
                    } else {
                        "zh".to_string()
                    };
                    delta = Some(PrefsDelta::SetLanguage(next_lang));
                }
                TAG_TEST_MEOW => {
                    st.events.push_back(StampedPrefsEvent::now(PrefsEvent::TestMeow));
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
                apply_prefs_delta(&mut st.settings, d.clone());
                st.needs_label_refresh = true;
                st.needs_preview_refresh = true;
                // P1-R8-02: Emit field-specific PrefsDelta so unrelated U2 edits never clobber
                // a same-pump Hotkey/Tray Pause state!
                st.events
                    .push_back(StampedPrefsEvent::now(PrefsEvent::Delta(d)));
            }
        }
    }
);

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
    if bold {
        lbl.setFont(Some(&NSFont::boldSystemFontOfSize(13.0 * text_scale)));
    } else {
        lbl.setFont(Some(&NSFont::systemFontOfSize(12.0 * text_scale)));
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
    let h = (22.0 * text_scale).clamp(14.0, 26.0);
    let slider = NSSlider::initWithFrame(
        mtm.alloc::<NSSlider>(),
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)),
    );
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

fn make_checkbox(
    mtm: MainThreadMarker,
    handler: &PawPrefsHandler,
    tag: isize,
    title: &str,
    x: f64,
    y: f64,
    w: f64,
    text_scale: f64,
    checked: bool,
) -> Retained<NSButton> {
    let h = (22.0 * text_scale).clamp(14.0, 26.0);
    let btn = NSButton::initWithFrame(
        mtm.alloc::<NSButton>(),
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)),
    );
    btn.setButtonType(NSButtonType::Switch);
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
    btn.setTitle(&NSString::from_str(title));
    btn.setTag(tag);
    unsafe {
        btn.setTarget(Some(handler));
        btn.setAction(Some(sel!(onControlAction:)));
    }
    btn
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

    // Interactive controls (kept so we can update labels/values & disconnect target/action on Drop!)
    species_popup: Retained<NSPopUpButton>,
    swatch_buttons: Vec<Retained<NSButton>>,
    size_slider: Retained<NSSlider>,
    volume_slider: Retained<NSSlider>,
    speed_slider: Retained<NSSlider>,
    dist_slider: Retained<NSSlider>,
    sleep_slider: Retained<NSSlider>,
    sound_check: Retained<NSButton>,
    paused_check: Retained<NSButton>,
    dot_check: Retained<NSButton>,
    lang_btn: Retained<NSButton>,
    meow_btn: Retained<NSButton>,
    reset_btn: Retained<NSButton>,

    // Labels updated dynamically on ZH/EN switch & slider drag
    title_lbl: Retained<NSTextField>,
    species_lbl: Retained<NSTextField>,
    swatch_lbl: Retained<NSTextField>,
    size_lbl: Retained<NSTextField>,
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

        // Top Header + Live tiny-skia Preview (AppKit y=0 is bottom, scaled by `ts` / `hs`)
        let title_lbl = make_label(mtm, "PawCursor", 168.0, 492.0, 175.0, 22.0, true, ts, hs);
        let lang_btn = make_push_button(mtm, &handler, TAG_LANG_TOGGLE, "中文", 352.0 * hs, 488.0 * ts, 68.0 * hs, 26.0 * ts);
        let prev_sz = ((PREVIEW_SIZE_LOGICAL as f64) * ts.min(hs)).round();
        let preview_view = NSImageView::initWithFrame(
            mtm.alloc::<NSImageView>(),
            NSRect::new(
                NSPoint::new(20.0 * hs, 386.0 * ts),
                NSSize::new(prev_sz, prev_sz),
            ),
        );
        preview_view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);

        // 1. Species selector
        let species_lbl = make_label(mtm, "Pet Species", 168.0, 460.0, 248.0, 18.0, false, ts, hs);
        let species_popup = NSPopUpButton::initWithFrame_pullsDown(
            mtm.alloc::<NSPopUpButton>(),
            NSRect::new(NSPoint::new(168.0 * hs, 430.0 * ts), NSSize::new(252.0 * hs, 26.0 * ts)),
            false,
        );
        for (_, en, _) in SPECIES_UI_LIST {
            species_popup.addItemWithTitle(&NSString::from_str(en));
        }
        species_popup.selectItemAtIndex(species_index_for(&initial.species_id) as isize);
        species_popup.setTag(TAG_SPECIES);
        unsafe {
            species_popup.setTarget(Some(&*handler));
            species_popup.setAction(Some(sel!(onControlAction:)));
        }

        // 2. Coat & Eye Color Swatches (tiny-skia rendered, accessible labels + keyboard focus;
        // button size scales with `hs.min(ts)` so tight work areas like 640x440 never overlap!)
        let swatch_lbl = make_label(mtm, "Coat & Eye Palette", 168.0, 404.0, 248.0, 18.0, false, ts, hs);
        let swatch_btn_sz = (32.0 * hs.min(ts)).floor().clamp(16.0, 32.0);
        let mut swatch_buttons = Vec::with_capacity(COAT_SWATCHES.len());
        for (i, preset) in COAT_SWATCHES.iter().enumerate() {
            let bx = (168.0 + (i as f64) * 38.0) * hs;
            let btn = NSButton::initWithFrame(
                mtm.alloc::<NSButton>(),
                NSRect::new(NSPoint::new(bx, 368.0 * ts), NSSize::new(swatch_btn_sz, swatch_btn_sz)),
            );
            btn.setButtonType(NSButtonType::MomentaryChange);
            btn.setBordered(false);
            btn.setTitle(&NSString::from_str(""));
            btn.setTag(TAG_SWATCH_BASE + i as isize);
            btn.setToolTip(Some(&NSString::from_str(preset.name_en)));
            unsafe {
                btn.setTarget(Some(&*handler));
                btn.setAction(Some(sel!(onControlAction:)));
            }
            content.addSubview(&btn);
            swatch_buttons.push(btn);
        }

        // 3. Pet Size
        let size_lbl = make_label(mtm, "Pet Size: 1.00x", 20.0, 336.0, 396.0, 18.0, false, ts, hs);
        let size_slider = make_slider(mtm, &handler, TAG_SIZE, 20.0 * hs, 310.0 * ts, 400.0 * hs, ts, 0.5, 2.5, initial.size);

        // 4. Sound & Volume + Test Meow
        let sound_check = make_checkbox(mtm, &handler, TAG_SOUND_ENABLED, "Enable Sound", 20.0 * hs, 276.0 * ts, 180.0 * hs, ts, initial.sound_enabled);
        let meow_btn = make_push_button(mtm, &handler, TAG_TEST_MEOW, "Meow!", 320.0 * hs, 274.0 * ts, 100.0 * hs, 26.0 * ts);
        let volume_lbl = make_label(mtm, "Volume: 72%", 20.0, 248.0, 396.0, 18.0, false, ts, hs);
        let volume_slider = make_slider(mtm, &handler, TAG_VOLUME, 20.0 * hs, 222.0 * ts, 400.0 * hs, ts, 0.0, 1.0, initial.volume);

        // 5. Pause Toggle
        let paused_check = make_checkbox(mtm, &handler, TAG_PAUSED, "Pause Desktop Pet (0 Hz)", 20.0 * hs, 188.0 * ts, 260.0 * hs, ts, initial.paused);

        // 6. Behavior Tuning (followSpeed, followDistance, idleSleepSeconds, showPointerDot)
        let behavior_hdr = make_label(mtm, "Behavior Tuning", 20.0, 158.0, 396.0, 18.0, true, ts, hs);
        let speed_lbl = make_label(mtm, "Follow Speed: 1.00x", 20.0, 134.0, 190.0, 18.0, false, ts, hs);
        let speed_slider = make_slider(mtm, &handler, TAG_FOLLOW_SPEED, 214.0 * hs, 132.0 * ts, 206.0 * hs, ts, 0.35, 2.5, initial.follow_speed);

        let dist_lbl = make_label(mtm, "Follow Distance: 18 px", 20.0, 104.0, 190.0, 18.0, false, ts, hs);
        let dist_slider = make_slider(mtm, &handler, TAG_FOLLOW_DIST, 214.0 * hs, 102.0 * ts, 206.0 * hs, ts, 0.0, 120.0, initial.follow_distance);

        let sleep_lbl = make_label(mtm, "Idle Sleep: 1.6 s", 20.0, 74.0, 190.0, 18.0, false, ts, hs);
        let sleep_slider = make_slider(mtm, &handler, TAG_SLEEP_SEC, 214.0 * hs, 72.0 * ts, 206.0 * hs, ts, 0.5, 60.0, initial.idle_sleep_seconds);

        let dot_check = make_checkbox(mtm, &handler, TAG_POINTER_DOT, "Show Pointer Target Dot", 20.0 * hs, 38.0 * ts, 240.0 * hs, ts, initial.show_pointer_dot);
        let reset_btn = make_push_button(mtm, &handler, TAG_RESET_DEFAULTS, "Reset Defaults", 296.0 * hs, 34.0 * ts, 124.0 * hs, 28.0 * ts);

        for sub in [
            title_lbl.as_ref() as &objc2_app_kit::NSView,
            lang_btn.as_ref(),
            preview_view.as_ref(),
            species_lbl.as_ref(),
            species_popup.as_ref(),
            swatch_lbl.as_ref(),
            size_lbl.as_ref(),
            size_slider.as_ref(),
            sound_check.as_ref(),
            meow_btn.as_ref(),
            volume_lbl.as_ref(),
            volume_slider.as_ref(),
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

        let mut win = Self {
            window,
            handler,
            state,
            preview_view,
            preview_buf: CpuFrameBuffer::new(PREVIEW_SIZE_LOGICAL, PREVIEW_SIZE_LOGICAL, 2.0),
            swatch_buf: CpuFrameBuffer::new(SWATCH_SIZE_LOGICAL, SWATCH_SIZE_LOGICAL, 2.0),
            renderer: StickerRenderer::new(),
            preview_phase: 0.0,
            species_popup,
            swatch_buttons,
            size_slider,
            volume_slider,
            speed_slider,
            dist_slider,
            sleep_slider,
            sound_check,
            paused_check,
            dot_check,
            lang_btn,
            meow_btn,
            reset_btn,
            title_lbl,
            species_lbl,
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

    /// Exercises real AppKit control actions (species popup, size slider, swatch click, language
    /// toggle) through the actual `onControlAction:` Objective-C dispatch path and returns the
    /// exact count of emitted `PrefsEvent::SettingsChanged` events (no hardcoded flag!).
    pub fn exercise_real_control_actions(&mut self, cycle: usize) -> usize {
        let sp_idx = (cycle % SPECIES_UI_LIST.len()) as isize;
        self.species_popup.selectItemAtIndex(sp_idx);
        unsafe {
            let _: () = msg_send![&*self.handler, onControlAction: &*self.species_popup];
        }
        self.size_slider
            .setDoubleValue(0.8 + ((cycle % 5) as f64) * 0.25);
        unsafe {
            let _: () = msg_send![&*self.handler, onControlAction: &*self.size_slider];
        }
        let sw_idx = cycle % self.swatch_buttons.len();
        unsafe {
            let _: () = msg_send![&*self.handler, onControlAction: &*self.swatch_buttons[sw_idx]];
        }
        if cycle % 2 == 0 {
            unsafe {
                let _: () = msg_send![&*self.handler, onControlAction: &*self.lang_btn];
            }
        }
        self.poll_events(0.05, false)
            .into_iter()
            .filter(|e| matches!(e.event, PrefsEvent::Delta(_)))
            .count()
    }

    /// Triggers the normal user-driven Cocoa `performClose:` -> `windowWillClose:` delegate path!
    pub fn perform_user_close(&self) {
        self.window.performClose(None);
    }

    fn apply_settings_to_controls(&mut self, s: &PetSettings) {
        let zh = s.language == "zh";
        self.window.setTitle(&NSString::from_str(if zh {
            "PawCursor 偏好设置"
        } else {
            "PawCursor Preferences"
        }));
        self.title_lbl.setStringValue(&NSString::from_str(if zh {
            "PawCursor 桌面宠物"
        } else {
            "PawCursor Desktop Pet"
        }));
        self.lang_btn.setTitle(&NSString::from_str(if zh { "EN" } else { "中文" }));
        self.species_lbl.setStringValue(&NSString::from_str(if zh {
            "① 选择宠物物种"
        } else {
            "1. Pet Species"
        }));
        self.species_popup.removeAllItems();
        for (_, en, z) in SPECIES_UI_LIST {
            self.species_popup
                .addItemWithTitle(&NSString::from_str(if zh { z } else { en }));
        }
        self.species_popup
            .selectItemAtIndex(species_index_for(&s.species_id) as isize);

        self.swatch_lbl.setStringValue(&NSString::from_str(if zh {
            "② 毛色与眼色色板"
        } else {
            "2. Coat & Eye Swatches"
        }));
        for (i, preset) in COAT_SWATCHES.iter().enumerate() {
            let selected = s.custom_primary_color.as_deref() == preset.primary
                && s.custom_secondary_color.as_deref() == preset.secondary
                && s.custom_eye_color.as_deref() == preset.eye;
            render_swatch_tile(&mut self.swatch_buf, *preset, selected);
            if let Some(img) = cpu_buffer_to_nsimage(&mut self.swatch_buf) {
                self.swatch_buttons[i].setImage(Some(&img));
            }
            let tip = if zh { preset.name_zh } else { preset.name_en };
            let ns_tip = NSString::from_str(tip);
            self.swatch_buttons[i].setToolTip(Some(&ns_tip));
            self.swatch_buttons[i].setAccessibilityLabel(Some(&ns_tip));
            self.swatch_buttons[i].setRefusesFirstResponder(false);
        }

        self.size_lbl.setStringValue(&NSString::from_str(&if zh {
            format!("③ 体型大小：{:.2}x", s.size)
        } else {
            format!("3. Pet Size: {:.2}x", s.size)
        }));
        self.size_slider.setDoubleValue(s.size);

        self.sound_check.setTitle(&NSString::from_str(if zh {
            "④ 开启离线音效"
        } else {
            "4. Enable Offline Sound"
        }));
        self.sound_check.setState(if s.sound_enabled {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        self.meow_btn.setTitle(&NSString::from_str(if zh {
            "试听叫声"
        } else {
            "Test Meow"
        }));
        self.volume_lbl.setStringValue(&NSString::from_str(&if zh {
            format!("音量：{}%", (s.volume * 100.0).round() as u32)
        } else {
            format!("Volume: {}%", (s.volume * 100.0).round() as u32)
        }));
        self.volume_slider.setDoubleValue(s.volume);

        self.paused_check.setTitle(&NSString::from_str(if zh {
            "⑤ 暂停桌面宠物（0 Hz 休眠）"
        } else {
            "5. Pause Desktop Pet (0 Hz)"
        }));
        self.paused_check.setState(if s.paused {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });

        self.behavior_hdr.setStringValue(&NSString::from_str(if zh {
            "⑥ 行为微调"
        } else {
            "6. Behavior Tuning"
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
        let snap = self.state.borrow().settings.clone();
        render_prefs_pet_preview(&mut self.renderer, &mut self.preview_buf, &snap, phase);
        if let Some(img) = cpu_buffer_to_nsimage(&mut self.preview_buf) {
            self.preview_view.setImage(Some(&img));
        }
    }

    /// Explicitly disconnects all Objective-C delegates, targets, actions, images, and subviews
    /// before closing the `NSWindow` so zero Cocoa retain cycles or backing stores leak!
    pub fn close_and_release(&mut self) {
        if self.torn_down {
            return;
        }
        self.torn_down = true;
        self.window.setDelegate(None);

        let controls: [&NSControl; 12] = [
            &self.species_popup,
            &self.size_slider,
            &self.volume_slider,
            &self.speed_slider,
            &self.dist_slider,
            &self.sleep_slider,
            &self.sound_check,
            &self.paused_check,
            &self.dot_check,
            &self.lang_btn,
            &self.meow_btn,
            &self.reset_btn,
        ];
        for ctrl in controls {
            unsafe {
                ctrl.setTarget(None);
                ctrl.setAction(None);
            }
        }
        for btn in &self.swatch_buttons {
            unsafe {
                btn.setTarget(None);
                btn.setAction(None);
            }
            btn.removeAllToolTips();
            btn.setImage(None);
        }
        self.preview_view.setImage(None);
        self.window.orderOut(None);
        self.window.close();
        if let Some(content) = self.window.contentView() {
            let subviews = content.subviews();
            for i in (0..subviews.count()).rev() {
                subviews.objectAtIndex(i).removeFromSuperview();
            }
        }
        let _ = &self.handler;
    }
}

impl Drop for MacPrefsWindow {
    fn drop(&mut self) {
        self.close_and_release();
    }
}
