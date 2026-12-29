//! Verifies RFC real-time audio safety (P1-01): ZERO heap allocations inside the ACTUAL real-time
//! callback functions (`process_audio_callback_f32`, `process_audio_callback_i16`, `process_audio_callback_u16`),
//! including `rtrb` ring-buffer command consumption, DSP rendering, sample conversion, and atomic publication!

use paw_audio::{
    process_audio_callback_f32, process_audio_callback_i16, process_audio_callback_u16,
    unpack_rt_state, AudioCommand, SynthEngine,
};
use paw_core::controller::SoundEvent;
use paw_core::rig3d::PawSide;
use rtrb::RingBuffer;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

struct RtCountingAlloc;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static GLOBAL: RtCountingAlloc = RtCountingAlloc;

unsafe impl GlobalAlloc for RtCountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if ACTIVE.load(Ordering::Relaxed) {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
            BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if ACTIVE.load(Ordering::Relaxed) {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
            BYTES.fetch_add(new_size, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[test]
fn real_time_callbacks_all_formats_have_zero_heap_allocations() {
    let (mut prod, mut cons) = RingBuffer::<AudioCommand>::new(128);
    let mut synth = SynthEngine::new(48_000, 0x5041_5732);
    let mut f32_buf = vec![0.0f32; 512 * 2];
    let mut i16_buf = vec![0i16; 512 * 2];
    let mut u16_buf = vec![0u16; 512 * 2];
    let mut scratch = vec![0.0f32; 4096 * 2];
    let packed_rt_state = AtomicU64::new(0);

    let events = [
        SoundEvent::Vocal { pitch_factor: 0.92, quiet: false },
        SoundEvent::PawTap { side: PawSide::Both },
        SoundEvent::Purr { duration_sec: 1.2 },
        SoundEvent::Dizzy,
        SoundEvent::Roll,
        SoundEvent::YarnRub,
        SoundEvent::YarnDrop,
    ];

    prod.push(AudioCommand::SetConfig { enabled: true, volume: 0.8 }).unwrap();
    for (i, &ev) in events.iter().enumerate() {
        prod.push(AudioCommand::Trigger { seq: (i as u64) + 1, event: ev, revision: 0 }).unwrap();
    }

    ALLOCS.store(0, Ordering::SeqCst);
    BYTES.store(0, Ordering::SeqCst);
    ACTIVE.store(true, Ordering::SeqCst);

    process_audio_callback_f32(&mut cons, &mut synth, &mut f32_buf, 2, &packed_rt_state);
    for _ in 0..8 {
        process_audio_callback_f32(&mut cons, &mut synth, &mut f32_buf, 2, &packed_rt_state);
        process_audio_callback_i16(&mut cons, &mut synth, &mut i16_buf, 2, &mut scratch, &packed_rt_state);
        process_audio_callback_u16(&mut cons, &mut synth, &mut u16_buf, 2, &mut scratch, &packed_rt_state);
    }
    prod.push(AudioCommand::SetConfig { enabled: false, volume: 0.01 }).unwrap();
    for (i, &event) in events.iter().enumerate() {
        prod.push(AudioCommand::Preview {
            seq: (events.len() + i + 1) as u64,
            event,
            revision: 0,
        }).unwrap();
        process_audio_callback_f32(&mut cons, &mut synth, &mut f32_buf, 2, &packed_rt_state);
    }

    ACTIVE.store(false, Ordering::SeqCst);
    let allocs = ALLOCS.load(Ordering::SeqCst);
    let bytes = BYTES.load(Ordering::SeqCst);
    let (acked32, voices, _) = unpack_rt_state(packed_rt_state.load(Ordering::Acquire));
    assert_eq!(acked32, 2 * events.len() as u32);
    assert_eq!(voices, 1);
    assert_eq!(allocs, 0, "Real-time audio callbacks must allocate 0 times (got {allocs} / {bytes} B)");
    assert_eq!(bytes, 0);
}
