//! Moving a file to the Windows Recycle Bin, and never deleting it in any other way.
//!
//! Windows deletes for good what it cannot recycle, without a question when questions are
//! turned off. Before it deletes, it tells a progress sink whether the file will be
//! recycled, and the sink stops it if not.

use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering},
        Arc,
    },
};

use windows::{
    core::{IUnknown, IUnknown_Vtbl, Interface, GUID, HRESULT, HSTRING, PCWSTR},
    Win32::{
        Foundation::{E_ABORT, E_NOINTERFACE, E_POINTER, S_OK},
        System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
        UI::Shell::{
            FileOperation, IFileOperation, IFileOperationProgressSink,
            IFileOperationProgressSink_Vtbl, IShellItem, SHCreateItemFromParsingName,
            FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
            FOF_NOERRORUI, FOF_NO_CONNECTED_ELEMENTS, FOF_SILENT, TSF_DELETE_RECYCLE_IF_POSSIBLE,
        },
    },
};

const WAITING: u8 = 0;
const GOING: u8 = 1;
const CANCELLED: u8 = 2;

/// How far one deletion has come. Windows can keep it waiting before it starts, as for a
/// program that holds the file, and until then it can be cancelled.
#[derive(Default)]
pub struct Progress(AtomicU8);

impl Progress {
    /// True if the file will now not be deleted by this deletion. False if it is too late.
    pub fn cancel(&self) -> bool {
        self.change(CANCELLED)
    }

    /// True if the file may be deleted now, after which it cannot be cancelled.
    fn start(&self) -> bool {
        self.change(GOING)
    }

    fn change(&self, to: u8) -> bool {
        match self
            .0
            .compare_exchange(WAITING, to, Ordering::SeqCst, Ordering::SeqCst)
        {
            Ok(_) => true,
            Err(now) => now == to,
        }
    }

    fn cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst) == CANCELLED
    }
}

/// What the sink saw.
#[derive(Default)]
struct Seen {
    progress: Arc<Progress>,
    /// Windows would have deleted the file for good, and was stopped.
    refused: AtomicBool,
    /// Windows named the item it made in the Recycle Bin.
    recycled: AtomicBool,
}

/// A COM object of its own, as the `implement` macro would need another crate.
#[repr(C)]
struct Sink {
    vtable: *const IFileOperationProgressSink_Vtbl,
    references: AtomicU32,
    seen: Arc<Seen>,
}

unsafe extern "system" fn query_interface(
    this: *mut c_void,
    iid: *const GUID,
    interface: *mut *mut c_void,
) -> HRESULT {
    if iid.is_null() || interface.is_null() {
        return E_POINTER;
    }
    if *iid == IUnknown::IID || *iid == IFileOperationProgressSink::IID {
        add_ref(this);
        *interface = this;
        S_OK
    } else {
        *interface = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    let sink = &*this.cast::<Sink>();
    sink.references.fetch_add(1, Ordering::SeqCst) + 1
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    let sink = &*this.cast::<Sink>();
    let left = sink.references.fetch_sub(1, Ordering::SeqCst) - 1;
    if left == 0 {
        drop(Box::from_raw(this.cast::<Sink>()));
    }
    left
}

unsafe extern "system" fn pre_delete(this: *mut c_void, flags: u32, _: *mut c_void) -> HRESULT {
    let sink = &*this.cast::<Sink>();
    if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 != 0 {
        return if sink.seen.progress.start() {
            S_OK
        } else {
            E_ABORT
        };
    }
    sink.seen.refused.store(true, Ordering::SeqCst);
    E_ABORT
}

unsafe extern "system" fn post_delete(
    this: *mut c_void,
    _: u32,
    _: *mut c_void,
    result: HRESULT,
    created: *mut c_void,
) -> HRESULT {
    if result.is_ok() && !created.is_null() {
        let sink = &*this.cast::<Sink>();
        sink.seen.recycled.store(true, Ordering::SeqCst);
    }
    S_OK
}

// The rest of the interface, which a deletion does not need.
unsafe extern "system" fn nothing(_: *mut c_void) -> HRESULT {
    S_OK
}
unsafe extern "system" fn finish(_: *mut c_void, _: HRESULT) -> HRESULT {
    S_OK
}
unsafe extern "system" fn pre_rename(_: *mut c_void, _: u32, _: *mut c_void, _: PCWSTR) -> HRESULT {
    S_OK
}
unsafe extern "system" fn post_rename(
    _: *mut c_void,
    _: u32,
    _: *mut c_void,
    _: PCWSTR,
    _: HRESULT,
    _: *mut c_void,
) -> HRESULT {
    S_OK
}
unsafe extern "system" fn pre_move(
    _: *mut c_void,
    _: u32,
    _: *mut c_void,
    _: *mut c_void,
    _: PCWSTR,
) -> HRESULT {
    S_OK
}
unsafe extern "system" fn post_move(
    _: *mut c_void,
    _: u32,
    _: *mut c_void,
    _: *mut c_void,
    _: PCWSTR,
    _: HRESULT,
    _: *mut c_void,
) -> HRESULT {
    S_OK
}
unsafe extern "system" fn pre_new(_: *mut c_void, _: u32, _: *mut c_void, _: PCWSTR) -> HRESULT {
    S_OK
}
unsafe extern "system" fn post_new(
    _: *mut c_void,
    _: u32,
    _: *mut c_void,
    _: PCWSTR,
    _: PCWSTR,
    _: u32,
    _: HRESULT,
    _: *mut c_void,
) -> HRESULT {
    S_OK
}
unsafe extern "system" fn progress(_: *mut c_void, _: u32, _: u32) -> HRESULT {
    S_OK
}

static VTABLE: IFileOperationProgressSink_Vtbl = IFileOperationProgressSink_Vtbl {
    base__: IUnknown_Vtbl {
        QueryInterface: query_interface,
        AddRef: add_ref,
        Release: release,
    },
    StartOperations: nothing,
    FinishOperations: finish,
    PreRenameItem: pre_rename,
    PostRenameItem: post_rename,
    PreMoveItem: pre_move,
    PostMoveItem: post_move,
    PreCopyItem: pre_move,
    PostCopyItem: post_move,
    PreDeleteItem: pre_delete,
    PostDeleteItem: post_delete,
    PreNewItem: pre_new,
    PostNewItem: post_new,
    UpdateProgress: progress,
    ResetTimer: nothing,
    PauseTimer: nothing,
    ResumeTimer: nothing,
};

/// Moves the file to the Recycle Bin, or leaves it and says why. Call with COM set up.
pub fn recycle(path: &Path, progress: Arc<Progress>) -> Result<(), String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    // With backslashes, which the shell needs, and every other part of the name as it is.
    let path: PathBuf = path.components().collect();
    let path = path.as_path();
    if path.symlink_metadata().is_err() {
        return Err(format!("{name} is no longer there."));
    }
    let seen = Arc::new(Seen {
        progress,
        ..Default::default()
    });
    let performed = delete(path, seen.clone());
    let kept = path.symlink_metadata().is_ok();
    if kept && seen.progress.cancelled() {
        return Err(format!(
            "{name} was not deleted: you cancelled the deletion."
        ));
    }
    if seen.refused.load(Ordering::SeqCst) {
        return Err(format!(
            "{name} was not deleted: Windows cannot move it to the Recycle Bin, as on some \
             network and removable drives, or with the Recycle Bin turned off or too small. \
             Delete it in Explorer if it must go."
        ));
    }
    match performed {
        Err(error) if kept => Err(format!(
            "{name} was not deleted. It may be open in another program, or you may not have \
             the right to delete it. ({error})"
        )),
        _ if kept => Err(format!(
            "{name} was not deleted. It may be open in another program."
        )),
        _ if !seen.recycled.load(Ordering::SeqCst) => Err(format!(
            "{name} is gone, but Windows did not say that it is in the Recycle Bin."
        )),
        _ => Ok(()),
    }
}

fn delete(path: &Path, seen: Arc<Seen>) -> windows::core::Result<()> {
    let sink = Box::into_raw(Box::new(Sink {
        vtable: &VTABLE,
        references: AtomicU32::new(1),
        seen,
    }));
    // SAFETY: `sink` is a complete COM object with one reference, which `IFileOperation
    // ProgressSink` now owns and releases when dropped. COM is set up on this thread.
    unsafe {
        let sink = IFileOperationProgressSink::from_raw(sink.cast());
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        operation.SetOperationFlags(
            FOF_ALLOWUNDO
                | FOFX_RECYCLEONDELETE
                | FOF_NOCONFIRMATION
                | FOF_NOERRORUI
                | FOF_SILENT
                | FOF_NO_CONNECTED_ELEMENTS
                | FOFX_EARLYFAILURE,
        )?;
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)?;
        operation.DeleteItem(&item, &sink)?;
        operation.PerformOperations()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Windows says for a file too large for the Recycle Bin or on a drive without one
    /// is a deletion without the flag, which must be stopped.
    #[test]
    fn a_deletion_that_would_not_recycle_is_stopped() {
        let seen = Arc::new(Seen::default());
        let mut sink = Sink {
            vtable: &VTABLE,
            references: AtomicU32::new(1),
            seen: seen.clone(),
        };
        let this = (&mut sink as *mut Sink).cast::<c_void>();
        let recycling = TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32;
        // SAFETY: `this` is a sink, and the item is not looked at.
        unsafe {
            assert_eq!(pre_delete(this, recycling, std::ptr::null_mut()), S_OK);
            assert!(!seen.refused.load(Ordering::SeqCst));
            assert_eq!(pre_delete(this, 0, std::ptr::null_mut()), E_ABORT);
            assert!(seen.refused.load(Ordering::SeqCst));
        }
    }

    #[test]
    fn a_deletion_is_cancelled_only_before_it_starts_and_then_never_happens() {
        let recycling = TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32;
        for cancel_first in [true, false] {
            let seen = Arc::new(Seen::default());
            let mut sink = Sink {
                vtable: &VTABLE,
                references: AtomicU32::new(1),
                seen: seen.clone(),
            };
            let this = (&mut sink as *mut Sink).cast::<c_void>();
            if cancel_first {
                assert!(seen.progress.cancel());
            }
            // SAFETY: `this` is a sink, and the item is not looked at.
            let answer = unsafe { pre_delete(this, recycling, std::ptr::null_mut()) };
            assert_eq!(answer, if cancel_first { E_ABORT } else { S_OK });
            assert_eq!(seen.progress.cancel(), cancel_first);
            assert!(!seen.refused.load(Ordering::SeqCst));
        }
    }
}
