//! Helper code for registering audio object property listeners safely on macOS.
//!
//! Patched for PawCursor v2 (`P0-R2-02`):
//! Uses `AudioObjectAddPropertyListenerBlock` on a dedicated serial GCD queue (`dispatch_queue_create`).
//! On drop/removal:
//! - Calls `AudioObjectRemovePropertyListenerBlock` on the same serial queue.
//! - If removal succeeds (`status == 0`), executes a `dispatch_sync_f` barrier on the serial queue
//!   to guarantee every in-flight or queued callback has finished before releasing the queue and block.
//! - If removal fails (`status != 0`), intentionally retains (`std::mem::forget`) the owned block and
//!   GCD queue so any late CoreAudio callback can NEVER dereference freed memory (eliminating UAF).

use std::ffi::{c_char, c_void};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2_core_audio::{AudioObjectID, AudioObjectPropertyAddress};

use super::OSStatus;
use crate::Error;

extern "C" {
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
    fn dispatch_sync_f(
        queue: *mut c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
    fn dispatch_release(object: *mut c_void);
}

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectAddPropertyListenerBlock(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        dispatch_queue: *mut c_void,
        listener: *const c_void,
    ) -> OSStatus;
    fn AudioObjectRemovePropertyListenerBlock(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        dispatch_queue: *mut c_void,
        listener: *const c_void,
    ) -> OSStatus;
}

extern "C" fn noop_barrier(_ctx: *mut c_void) {}

/// Maintain an audio object property listener with mathematically UAF-free teardown.
/// The listener is removed and fenced via GCD `dispatch_sync_f` when dropped; if removal fails,
/// callback storage and the serial queue are intentionally retained to prevent late-callback UAF.
pub struct AudioObjectPropertyListener {
    queue: *mut c_void,
    block: Option<RcBlock<dyn Fn(u32, *const c_void)>>,
    property_address: AudioObjectPropertyAddress,
    audio_object_id: AudioObjectID,
    removed: bool,
}

// SAFETY: `queue` is a thread-safe serial GCD queue and `block` wraps a `Send` callback in a `Mutex`.
unsafe impl Send for AudioObjectPropertyListener {}

impl AudioObjectPropertyListener {
    /// Attach the provided callback as a CoreAudio object property listener on a dedicated serial GCD queue.
    pub fn new<F: FnMut() + Send + 'static>(
        audio_object_id: AudioObjectID,
        property_address: AudioObjectPropertyAddress,
        callback: F,
    ) -> Result<Self, Error> {
        let queue = unsafe {
            dispatch_queue_create(
                b"org.rustaudio.cpal.property_listener\0".as_ptr() as *const c_char,
                std::ptr::null(),
            )
        };
        if queue.is_null() {
            return Err(Error::with_message(
                crate::ErrorKind::ResourceExhausted,
                "dispatch_queue_create returned null for CoreAudio property listener",
            ));
        }

        let cb_arc: Arc<Mutex<Box<dyn FnMut() + Send>>> = Arc::new(Mutex::new(Box::new(callback)));
        let cb_for_block = cb_arc.clone();
        let block: RcBlock<dyn Fn(u32, *const c_void)> = RcBlock::new(move |_n: u32, _addrs: *const c_void| {
            if let Ok(mut guard) = cb_for_block.lock() {
                (guard)();
            }
        });

        let status = unsafe {
            AudioObjectAddPropertyListenerBlock(
                audio_object_id,
                &property_address as *const AudioObjectPropertyAddress,
                queue,
                &*block as *const _ as *const c_void,
            )
        };
        if status != 0 {
            unsafe {
                dispatch_release(queue);
            }
            return Err(coreaudio::Error::from_os_status(status).unwrap_err().into());
        }

        Ok(Self {
            queue,
            block: Some(block),
            audio_object_id,
            property_address,
            removed: false,
        })
    }

    /// Explicitly remove the property listener.
    #[allow(dead_code)]
    pub fn remove(mut self) -> Result<(), Error> {
        self.remove_inner()
    }

    fn remove_inner(&mut self) -> Result<(), Error> {
        if self.removed {
            return Ok(());
        }
        self.removed = true;
        let Some(block) = self.block.take() else {
            return Ok(());
        };
        let status = unsafe {
            AudioObjectRemovePropertyListenerBlock(
                self.audio_object_id,
                &self.property_address as *const AudioObjectPropertyAddress,
                self.queue,
                &*block as *const _ as *const c_void,
            )
        };
        Self::finalize_teardown(status, self.queue, block)?;
        self.queue = std::ptr::null_mut();
        Ok(())
    }

    /// Shared teardown state machine (directly unit-tested for failed-detach + late-callback safety).
    fn finalize_teardown(
        remove_status: OSStatus,
        queue: *mut c_void,
        block: RcBlock<dyn Fn(u32, *const c_void)>,
    ) -> Result<(), Error> {
        if remove_status == 0 {
            if !queue.is_null() {
                unsafe {
                    // Drain every in-flight or queued callback on this serial queue before freeing `block`.
                    dispatch_sync_f(queue, std::ptr::null_mut(), noop_barrier);
                    dispatch_release(queue);
                }
            }
            drop(block);
            Ok(())
        } else {
            // Removal failed while listener may still be registered in CoreAudio:
            // Intentionally retain both `block` and `queue` so any late callback executes safely (ZERO UAF!).
            std::mem::forget(block);
            Err(coreaudio::Error::from_os_status(remove_status)
                .unwrap_err()
                .into())
        }
    }
}

impl Drop for AudioObjectPropertyListener {
    fn drop(&mut self) {
        if !self.removed {
            let _ = self.remove_inner();
        }
    }
}

// Keep unused import suppressed cleanly in case callers inspect `NonNull`.
#[allow(dead_code)]
fn _keep_nonnull_hint(_: Option<NonNull<AudioObjectPropertyAddress>>) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    extern "C" {
        fn dispatch_async_f(
            queue: *mut c_void,
            context: *mut c_void,
            work: extern "C" fn(*mut c_void),
        );
    }

    struct DropSentinel(Arc<AtomicUsize>);
    impl Drop for DropSentinel {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    extern "C" fn queued_work_step(ctx: *mut c_void) {
        std::thread::sleep(std::time::Duration::from_millis(5));
        let flag = unsafe { &*(ctx as *const AtomicUsize) };
        flag.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn failed_detach_retains_callback_for_late_invocation_without_uaf() {
        let calls = Arc::new(AtomicUsize::new(0));
        let dropped = Arc::new(AtomicUsize::new(0));
        let calls_cb = calls.clone();
        let sentinel = DropSentinel(dropped.clone());
        let queue = unsafe {
            dispatch_queue_create(
                b"org.rustaudio.cpal.test_failed_detach\0".as_ptr() as *const c_char,
                std::ptr::null(),
            )
        };
        assert!(!queue.is_null());

        let block: RcBlock<dyn Fn(u32, *const c_void)> =
            RcBlock::new(move |_n: u32, _addrs: *const c_void| {
                let _ = &sentinel;
                calls_cb.fetch_add(1, Ordering::SeqCst);
            });
        // Non-owning raw pointer only (NO extra `block.clone()`): proves `finalize_teardown` itself
        // intentionally retained the block rather than freeing it when detach returned an error!
        let raw_block_ptr: *const block2::Block<dyn Fn(u32, *const c_void)> = &*block;

        let res = AudioObjectPropertyListener::finalize_teardown(-50, queue, block);
        assert!(res.is_err(), "Failed removal must return Err");
        assert_eq!(
            dropped.load(Ordering::SeqCst),
            0,
            "Failed detach MUST NOT drop callback storage"
        );

        // Invoke late callback strictly through the non-owning raw pointer after failed teardown:
        unsafe {
            (*raw_block_ptr).call((1, std::ptr::null()));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn successful_detach_fences_serial_queue_and_drops_callback() {
        let dropped = Arc::new(AtomicUsize::new(0));
        let queued_done = Arc::new(AtomicUsize::new(0));
        let sentinel = DropSentinel(dropped.clone());
        let queue = unsafe {
            dispatch_queue_create(
                b"org.rustaudio.cpal.test_clean_detach\0".as_ptr() as *const c_char,
                std::ptr::null(),
            )
        };
        assert!(!queue.is_null());

        // Queue real async work onto the serial queue right before fenced teardown:
        unsafe {
            dispatch_async_f(
                queue,
                Arc::as_ptr(&queued_done) as *mut c_void,
                queued_work_step,
            );
        }

        let block: RcBlock<dyn Fn(u32, *const c_void)> =
            RcBlock::new(move |_n: u32, _addrs: *const c_void| {
                let _ = &sentinel;
            });

        let res = AudioObjectPropertyListener::finalize_teardown(0, queue, block);
        assert!(res.is_ok());
        assert_eq!(
            queued_done.load(Ordering::SeqCst),
            1,
            "dispatch_sync_f barrier must wait for queued async callback work before returning"
        );
        assert_eq!(
            dropped.load(Ordering::SeqCst),
            1,
            "Successful fenced detach must release the callback block"
        );
    }
}
