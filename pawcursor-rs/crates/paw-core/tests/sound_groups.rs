use paw_core::{
    controller::{GrabOptions, PetController, SoundEvent, SoundGroup},
    rig3d::PawSide,
    species::BLACK_CAT,
    types::PetSettings,
};

const MEOW: SoundEvent = SoundEvent::Vocal {
    pitch_factor: BLACK_CAT.vocal_pitch_factor,
    quiet: false,
};

#[test]
fn every_sound_uses_its_own_group_and_the_master_switch() {
    for event in [
        SoundEvent::PawTap {
            side: PawSide::Both,
        },
        SoundEvent::Roll,
        SoundEvent::YarnRub,
        SoundEvent::YarnDrop,
    ] {
        assert_eq!(event.group(), SoundGroup::Interaction);
    }
    for event in [
        MEOW,
        SoundEvent::Purr { duration_sec: 2.0 },
        SoundEvent::Dizzy,
    ] {
        assert_eq!(event.group(), SoundGroup::Character);
    }

    for master in [true, false] {
        for interaction in [true, false] {
            for character in [true, false] {
                let settings = PetSettings {
                    sound_enabled: master,
                    interaction_sound_enabled: interaction,
                    character_sound_enabled: character,
                    ..PetSettings::default()
                };
                assert_eq!(
                    settings.sound_group_enabled(SoundGroup::Interaction),
                    master && interaction
                );
                assert_eq!(
                    settings.sound_group_enabled(SoundGroup::Character),
                    master && character
                );
            }
        }
    }
}

#[test]
fn group_gains_are_bounded_and_preserved_while_muted() {
    for (raw, expected) in [
        (f64::NAN, 1.0),
        (f64::INFINITY, 1.0),
        (f64::NEG_INFINITY, 1.0),
        (1.1, 1.0),
        (-0.1, 0.0),
        (0.0, 0.0),
        (0.001, 0.001),
        (0.45, 0.45),
    ] {
        let mut settings = PetSettings {
            sound_enabled: false,
            volume: 0.35,
            interaction_volume: raw,
            character_volume: raw,
            ..PetSettings::default()
        };
        settings.sanitize();
        assert_eq!(settings.volume, 0.35);
        assert_eq!(settings.interaction_volume, expected);
        assert_eq!(settings.character_volume, expected);
        assert!(settings.interaction_sound_enabled && settings.character_sound_enabled);
        for group in [SoundGroup::Interaction, SoundGroup::Character] {
            assert_eq!(settings.sound_group_volume(group), expected);
            assert!(!settings.sound_group_enabled(group));
        }
        settings.sound_enabled = true;
        settings.character_sound_enabled = false;
        settings.sanitize();
        assert_eq!(
            settings.sound_group_enabled(SoundGroup::Interaction),
            expected > 0.0
        );
        assert!(!settings.sound_group_enabled(SoundGroup::Character));
        assert_eq!(settings.sound_group_volume(SoundGroup::Character), expected);
    }
}

#[test]
fn zero_volume_discards_pending_and_new_events_only_in_that_group() {
    let mut fingerprints = std::collections::HashSet::new();
    for interaction in [0.0, 0.3] {
        for character in [0.0, 0.8] {
            let mut cat = PetController::new(300., 400., 10);
            let settings = PetSettings {
                interaction_volume: interaction,
                character_volume: character,
                ..PetSettings::default()
            };
            assert_eq!(
                settings.sound_group_volume(SoundGroup::Interaction),
                interaction
            );
            assert_eq!(
                settings.sound_group_volume(SoundGroup::Character),
                character
            );
            cat.trigger_meow(true);
            assert!(cat.start_grab((330., 400.), GrabOptions::default()));
            cat.update_settings(settings);
            cat.end_grab(None);
            cat.trigger_meow(true);
            let mut expected = Vec::new();
            if character > 0.0 {
                expected.push(MEOW);
            }
            if interaction > 0.0 {
                expected.extend([SoundEvent::YarnRub, SoundEvent::YarnDrop]);
            }
            if character > 0.0 {
                expected.push(MEOW);
            }
            assert_eq!(cat.drain_sound_events().collect::<Vec<_>>(), expected);
            assert!(fingerprints.insert(cat.determinism_state_bits()));
        }
    }
}

#[test]
fn changing_settings_cancels_only_matching_pending_events_even_after_unmute() {
    for (master, interaction, character, expected) in [
        (true, false, true, vec![MEOW]),
        (
            true,
            true,
            false,
            vec![SoundEvent::YarnRub, SoundEvent::YarnDrop],
        ),
        (true, false, false, vec![]),
        (false, true, true, vec![]),
    ] {
        let mut cat = PetController::new(300., 400., 10);
        assert!(cat.start_grab((330., 400.), GrabOptions::default()));
        cat.trigger_meow(true);
        cat.end_grab(None);
        cat.update_settings(PetSettings {
            sound_enabled: master,
            interaction_sound_enabled: interaction,
            character_sound_enabled: character,
            ..PetSettings::default()
        });
        cat.update_settings(PetSettings::default());
        assert_eq!(cat.drain_sound_events().collect::<Vec<_>>(), expected);
    }
}

#[test]
fn sound_switches_filter_taps_and_meows_without_changing_poses_or_ripples() {
    let mut fingerprints = std::collections::HashSet::new();
    for (interaction, character) in [(true, true), (false, true), (true, false), (false, false)] {
        let mut reference = PetController::new(300., 400., 10);
        let mut cat = PetController::new(300., 400., 10);
        cat.update_settings(PetSettings {
            interaction_sound_enabled: interaction,
            character_sound_enabled: character,
            ..PetSettings::default()
        });
        assert!(fingerprints.insert(cat.determinism_state_bits()));
        for controller in [&mut reference, &mut cat] {
            controller.on_mouse_down(0, 340., 400., 1000.);
            controller.trigger_meow(true);
        }
        let mut saw_bubble = false;
        let mut saw_impact = false;
        for frame in 1..=20 {
            let dt = 1. / 60.;
            let now = 1000. + f64::from(frame) * dt * 1000.;
            let pose = cat.step(dt, now, None);
            assert_eq!(pose, reference.step(dt, now, None));
            assert_eq!(cat.click_ripples, reference.click_ripples);
            saw_bubble |= pose.vfx.speech_bubble.is_some();
            saw_impact |= pose.vfx.paw_impact.is_some();
        }
        assert!(saw_bubble && saw_impact);
        assert_eq!(cat.click_ripples.len(), 1);
        let mut expected = Vec::new();
        if character {
            expected.push(MEOW);
        }
        if interaction {
            expected.push(SoundEvent::PawTap {
                side: PawSide::Left,
            });
        }
        assert_eq!(cat.drain_sound_events().collect::<Vec<_>>(), expected);
    }
}

#[test]
fn item_gates_keep_independent_levels_across_every_switch_combination() {
    use paw_core::controller::SoundKind;
    let mut s = PetSettings {
        volume: 0.4,
        interaction_volume: 0.5,
        character_volume: 0.25,
        ..Default::default()
    };
    for (idx, kind) in SoundKind::ALL.into_iter().enumerate() {
        assert_eq!(kind.event().kind(), kind);
        s.sound_mut(kind).volume = (idx + 1) as f64 / 10.;
    }
    assert_eq!(SoundEvent::YarnDrop.kind(), SoundKind::Drag);
    for mask in 0..512 {
        s.sound_enabled = mask & 64 != 0;
        s.interaction_sound_enabled = mask & 128 != 0;
        s.character_sound_enabled = mask & 256 != 0;
        for (i, kind) in SoundKind::ALL.into_iter().enumerate() {
            s.sound_mut(kind).enabled = mask & (1 << i) != 0;
        }
        for (i, kind) in SoundKind::ALL.into_iter().enumerate() {
            let parent = if i < 3 { 128 } else { 256 };
            assert_eq!(s.sound_is_enabled(kind), mask & 64 != 0 && mask & parent != 0 && mask & (1 << i) != 0);
            let group_volume = if i < 3 { 0.5 } else { 0.25 };
            assert_eq!(s.sound_volume(kind), group_volume * ((i + 1) as f64 / 10.));
        }
    }
}

#[test]
fn disabling_drag_cancels_both_edges_without_canceling_taps_or_meows() {
    use paw_core::controller::SoundKind;
    let mut cat = PetController::new(300., 400., 10);
    assert!(cat.start_grab((330., 400.), GrabOptions::default()));
    cat.end_grab(None);
    cat.on_mouse_down(0, 340., 400., 1000.);
    // The tap is emitted at paw contact, several frames after mouse down.
    for frame in 1..=20 {
        cat.step(1. / 60., 1000. + f64::from(frame) * 1000. / 60., None);
    }
    cat.trigger_meow(true);
    let mut settings = PetSettings::default();
    settings.sound_mut(SoundKind::Drag).enabled = false;
    cat.update_settings(settings);
    cat.update_settings(PetSettings::default());
    let played: Vec<_> = cat.drain_sound_events().map(SoundEvent::kind).collect();
    assert_eq!(played, [SoundKind::Click, SoundKind::Meow]);
}
