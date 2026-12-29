//! Native sound rows inside the two existing status menu volume submenus.
//! AppKit runs a nested event loop while tracking. Mirror the current row now,
//! then let the normal sequenced controls path own persistence and reconciliation.
use super::{imp::enqueue_menu_action, TrayAction};
use crate::prefs_shared::{SoundLabel, SoundPreview};
use muda::{ContextMenu, Menu, MenuItem, PredefinedMenuItem, Submenu};
use objc2::{
    define_class, msg_send, rc::Retained, runtime::AnyObject, sel, DefinedClass, MainThreadMarker,
    MainThreadOnly,
};
use objc2_app_kit::{
    NSAccessibility, NSButton, NSButtonType, NSControl, NSControlStateValueOff,
    NSControlStateValueOn, NSMenu, NSSlider, NSTextField, NSView,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use paw_core::controller::{SoundGroup, SoundKind};
use paw_core::types::PetSettings;
use std::{cell::RefCell, rc::Rc};

struct Row {
    view: Retained<NSView>,
    check: Retained<NSButton>,
    slider: Retained<NSSlider>,
    percent: Retained<NSTextField>,
}

impl Row {
    fn new(mtm: MainThreadMarker) -> Self {
        let rect = |x, y, w, h| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
        let view = NSView::initWithFrame(mtm.alloc(), rect(0., 0., 298., 34.));
        let check = NSButton::initWithFrame(mtm.alloc(), rect(13., 6., 83., 22.));
        check.setButtonType(NSButtonType::Switch);
        let slider = NSSlider::initWithFrame(mtm.alloc(), rect(98., 6., 133., 22.));
        slider.setMinValue(0.);
        slider.setMaxValue(1.);
        slider.setContinuous(true);
        let percent = NSTextField::labelWithString(&NSString::from_str("100%"), mtm);
        percent.setFrame(rect(240., 8., 48., 18.));
        view.addSubview(&check);
        view.addSubview(&slider);
        view.addSubview(&percent);
        Self {
            view,
            check,
            slider,
            percent,
        }
    }

    fn sync(&self, s: &PetSettings, kind: SoundKind) {
        let label = NSString::from_str(kind.label(s.language == "zh"));
        let item = s.sound(kind);
        self.check.setTitle(&label);
        self.check.setState(if item.enabled {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        self.slider.setAccessibilityLabel(Some(&label));
        // Do not reposition AppKit's thumb while it is tracking a fractional value.
        if (self.slider.doubleValue() * 100.).round() != (item.volume * 100.).round() {
            self.slider.setDoubleValue(item.volume);
        }
        self.percent.setStringValue(&NSString::from_str(&format!(
            "{:.0}%",
            (item.volume * 100.).round()
        )));
    }
}

type Mirror = Rc<dyn Fn(&PetSettings, SoundKind)>;

struct SoundIvars {
    rows: [Row; SoundKind::ALL.len()],
    current: RefCell<PetSettings>,
    mirror: RefCell<Option<Mirror>>,
    preview: RefCell<SoundPreview>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = SoundIvars]
    struct PawSoundTarget;

    unsafe impl NSObjectProtocol for PawSoundTarget {}

    impl PawSoundTarget {
        #[unsafe(method(changeSound:))]
        fn change_sound(&self, sender: &AnyObject) {
            let Some(control) = sender.downcast_ref::<NSControl>() else { return };
            let Some(&kind) = SoundKind::ALL.get(control.tag() as usize) else { return };
            let data = self.ivars();
            let mut next = data.current.borrow().clone();
            let item = next.sound_mut(kind);
            let action = if let Some(check) = sender.downcast_ref::<NSButton>() {
                let enabled = check.state() == NSControlStateValueOn;
                if enabled == item.enabled { return; }
                item.enabled = enabled;
                TrayAction::ToggleSoundItem(kind)
            } else {
                let level = (control.doubleValue() * 100.).round() / 100.;
                if level == item.volume { return; }
                item.volume = level;
                TrayAction::SetSoundItemVolume(kind, level)
            };
            let preview = matches!(action, TrayAction::SetSoundItemVolume(..));
            enqueue_menu_action(action);
            data.current.replace(next.clone());
            data.rows[control.tag() as usize].sync(&next, kind);
            let mirror = data.mirror.borrow().clone();
            if let Some(update) = mirror { update(&next, kind); }
            if preview {
                data.preview.borrow_mut().play_item(&next, kind);
            } else {
                data.preview.borrow_mut().update_switches(&next);
            }
        }
    }
);

#[derive(Clone)]
pub(crate) struct SoundMenu(Retained<PawSoundTarget>);

impl SoundMenu {
    pub(super) fn new(settings: &PetSettings) -> Result<Self, String> {
        let mtm = MainThreadMarker::new().ok_or("Status menu requires the main thread")?;
        let object = mtm.alloc::<PawSoundTarget>().set_ivars(SoundIvars {
            rows: std::array::from_fn(|_| Row::new(mtm)),
            current: RefCell::new(settings.clone()),
            mirror: RefCell::new(None),
            preview: RefCell::new(SoundPreview::default()),
        });
        let target: Retained<PawSoundTarget> = unsafe { msg_send![super(object), init] };
        for (index, row) in target.ivars().rows.iter().enumerate() {
            row.sync(settings, SoundKind::ALL[index]);
            let controls: [&NSControl; 2] = [&row.check, &row.slider];
            for control in controls {
                control.setTag(index as isize);
                // NSControl keeps a weak target. The tray owns it across menu rebuilds.
                unsafe {
                    control.setTarget(Some(&target));
                    control.setAction(Some(sel!(changeSound:)));
                }
            }
        }
        Ok(Self(target))
    }

    pub(crate) fn set_preview(&self, preview: SoundPreview) {
        self.0.ivars().preview.replace(preview);
    }

    pub(crate) fn set_mirror(&self, update: impl Fn(&PetSettings, SoundKind) + 'static) {
        self.0.ivars().mirror.replace(Some(Rc::new(update)));
    }

    pub(crate) fn clear_mirror(&self) {
        self.0.ivars().mirror.take();
    }

    pub(crate) fn sync(&self, settings: &PetSettings) {
        let data = self.0.ivars();
        let before = data.current.replace(settings.clone());
        for (row, kind) in data.rows.iter().zip(SoundKind::ALL) {
            if before.language != settings.language || before.sound(kind) != settings.sound(kind) {
                row.sync(settings, kind);
            }
        }
    }

    pub(super) fn add_slots(
        &self,
        interaction: &Submenu,
        character: &Submenu,
        zh: bool,
    ) -> Result<(), String> {
        for (menu, group) in [
            (interaction, SoundGroup::Interaction),
            (character, SoundGroup::Character),
        ] {
            menu.append(&PredefinedMenuItem::separator())
                .map_err(|e| e.to_string())?;
            for kind in SoundKind::ALL.into_iter().filter(|k| k.group() == group) {
                menu.append(&MenuItem::new(kind.label(zh), true, None))
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    pub(super) fn mount(&self, menu: &Menu, titles: [&str; 2]) -> Result<(), String> {
        // muda creates a separate native submenu for each parent. Resolve the
        // mounted copies from the live root before moving any existing views.
        let root = unsafe { Retained::retain(menu.ns_menu().cast::<NSMenu>()) }
            .ok_or("Missing status menu")?;
        let mut slots = Vec::with_capacity(SoundKind::ALL.len());
        for (title, group) in titles
            .into_iter()
            .zip([SoundGroup::Interaction, SoundGroup::Character])
        {
            let submenu = root
                .itemWithTitle(&NSString::from_str(title))
                .and_then(|item| item.submenu())
                .ok_or("Missing sound submenu")?;
            let members = SoundKind::ALL
                .into_iter()
                .enumerate()
                .filter(|(_, k)| k.group() == group);
            let start = submenu.numberOfItems() - members.clone().count() as isize;
            for (offset, (index, _)) in members.enumerate() {
                let slot = submenu
                    .itemAtIndex(start + offset as isize)
                    .ok_or("Missing sound row")?;
                slots.push((slot, &self.0.ivars().rows[index].view));
            }
        }
        for (slot, view) in slots {
            if let Some(old) = view.enclosingMenuItem() {
                old.setView(None);
            }
            unsafe {
                slot.setAction(None);
                slot.setTarget(None);
            }
            slot.setView(Some(view));
        }
        Ok(())
    }
}
